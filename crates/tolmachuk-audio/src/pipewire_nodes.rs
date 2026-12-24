//! The audio devices as PipeWire sees them: sinks and sources by the names
//! the desktop shows, and which ones are the default.
//!
//! cpal opens the devices, but its own list does not fit a user: every sink
//! is also an input there (its monitor) with the same name as the microphone
//! of the same card, streams of other programs are devices, and nothing says
//! which device is the default one.

use anyhow::Context;
use pipewire as pw;
use pw::types::ObjectType;
use std::cell::{Cell, RefCell};
use std::rc::Rc;

#[derive(Debug, Clone, PartialEq)]
pub struct Node {
    /// `node.name`, which is also cpal's device id.
    pub id: String,
    /// What the desktop's sound settings show.
    pub label: String,
    pub is_input: bool,
    pub is_output: bool,
    pub default_input: bool,
    pub default_output: bool,
}

/// Which way sound goes for a `media.class`: (input, output). `None` for
/// everything that is not a device, e.g. a stream of another program.
fn direction(media_class: &str) -> Option<(bool, bool)> {
    match media_class {
        "Audio/Source" | "Audio/Source/Virtual" => Some((true, false)),
        "Audio/Sink" => Some((false, true)),
        "Audio/Duplex" => Some((true, true)),
        _ => None,
    }
}

/// The node name in a value of the `default` metadata: `{"name":"alsa_…"}`.
fn default_name(value: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(value).ok()?;
    Some(v.get("name")?.as_str()?.to_string())
}

pub fn list() -> tolmachuk_core::Result<Vec<Node>> {
    pw::init();
    let mainloop = pw::main_loop::MainLoopRc::new(None).context("creating main loop")?;
    let context = pw::context::ContextRc::new(&mainloop, None).context("creating context")?;
    let core = context.connect_rc(None).context("connecting to the PipeWire daemon (is it running?)")?;
    let registry = core.get_registry_rc().context("reading the PipeWire registry")?;

    let nodes = Rc::new(RefCell::new(Vec::<Node>::new()));
    let defaults = Rc::new(RefCell::new((None::<String>, None::<String>))); // (source, sink)
    let metadata = Rc::new(RefCell::new(Vec::new())); // keeps the proxies and listeners alive

    let _registry_listener = registry
        .add_listener_local()
        .global({
            let (nodes, defaults, metadata, registry) =
                (nodes.clone(), defaults.clone(), metadata.clone(), registry.clone());
            move |global| {
                let Some(props) = global.props else { return };
                match global.type_ {
                    ObjectType::Node => {
                        let Some((is_input, is_output)) = props.get("media.class").and_then(direction) else { return };
                        let Some(id) = props.get("node.name") else { return };
                        let label = props.get("node.description").or(props.get("node.nick")).unwrap_or(id);
                        nodes.borrow_mut().push(Node {
                            id: id.to_string(),
                            label: label.to_string(),
                            is_input,
                            is_output,
                            default_input: false,
                            default_output: false,
                        });
                    }
                    ObjectType::Metadata if props.get("metadata.name") == Some("default") => {
                        let Ok(m) = registry.bind::<pw::metadata::Metadata, _>(global) else { return };
                        let defaults = defaults.clone();
                        let listener = m
                            .add_listener_local()
                            .property(move |_, key, _, value| {
                                let name = value.and_then(default_name);
                                match key {
                                    Some("default.audio.source") => defaults.borrow_mut().0 = name,
                                    Some("default.audio.sink") => defaults.borrow_mut().1 = name,
                                    _ => {}
                                }
                                0
                            })
                            .register();
                        metadata.borrow_mut().push((listener, m));
                    }
                    _ => {}
                }
            }
        })
        .register();

    // The first round trip brings the objects, the second the properties of
    // the metadata bound during the first.
    for _ in 0..2 {
        let done = Rc::new(Cell::new(false));
        let pending = core.sync(0).context("waiting for PipeWire")?;
        let _core_listener = core
            .add_listener_local()
            .done({
                let (done, ml) = (done.clone(), mainloop.clone());
                move |id, seq| {
                    if id == pw::core::PW_ID_CORE && seq == pending {
                        done.set(true);
                        ml.quit();
                    }
                }
            })
            .error({
                let ml = mainloop.clone();
                // e.g. the daemon went away
                move |id, _, _, _| {
                    if id == pw::core::PW_ID_CORE {
                        ml.quit();
                    }
                }
            })
            .register();
        mainloop.run();
        anyhow::ensure!(done.get(), "PipeWire closed the connection");
    }

    let (source, sink) = defaults.borrow().clone();
    let mut nodes = nodes.take();
    for n in &mut nodes {
        n.default_input = n.is_input && source.as_ref() == Some(&n.id);
        n.default_output = n.is_output && sink.as_ref() == Some(&n.id);
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_devices_have_a_direction() {
        assert_eq!(direction("Audio/Source"), Some((true, false)));
        // a sink is not offered as an input: its monitor has the name of the microphone
        assert_eq!(direction("Audio/Sink"), Some((false, true)));
        assert_eq!(direction("Audio/Duplex"), Some((true, true)));
        assert_eq!(direction("Stream/Output/Audio"), None);
        assert_eq!(direction("Video/Source"), None);
    }

    #[test]
    fn the_default_is_read_from_the_metadata() {
        assert_eq!(default_name(r#"{"name":"alsa_input.usb"}"#).as_deref(), Some("alsa_input.usb"));
        assert_eq!(default_name("{}"), None);
        assert_eq!(default_name("alsa_input.usb"), None);
    }
}
