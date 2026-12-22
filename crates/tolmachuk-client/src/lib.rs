//! Code the Tolmachuk apps share, free of any GUI toolkit: the simple app
//! (Slint) and `tolmachuk-gui` (egui) each keep their own UI helpers.
//!
//! * [`audio_plugin`] – macOS: install, update or remove Tolmachuk's audio
//!   plug-in from the app.
//! * [`autostart`]    – start the app at sign-in, hidden in the tray.
//! * [`daemon`]       – link to the daemon over the control socket; launch
//!   and restart `tolmachukd`.
//! * [`devices`]      – the audio device list, from `tolmachukd devices --json`.
//! * [`conversation`] – conversation lines from the daemon's line store and
//!   live events.
//! * [`runner`]       – `tolmachukd … --json` commands run in the background
//!   (model downloads), with progress and cancel.
//! * [`settings`]     – `app.toml`, the simple app's settings.
//! * [`single`]       – one app per user: a second start shows the first.
//! * [`text`]         – fonts and writing direction per language.
//!
//! Like the GUIs, it holds no audio or model code: that runs in `tolmachukd`.

pub mod audio_plugin;
pub mod autostart;
pub mod conversation;
pub mod daemon;
pub mod devices;
pub mod runner;
pub mod settings;
pub mod single;
pub mod text;
