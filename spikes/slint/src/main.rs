//! Slint prototype of the simple app: live conversation, model download
//! screen, text in many scripts, close guard. Fake data from spike-common.
#![cfg_attr(not(debug_assertions), windows_subsystem = "windows")]

slint::include_modules!();

use slint::{CloseRequestResponse, Model, ModelRc, Timer, TimerMode, VecModel};
use spike_common::{default_file_name, fake_progress, font_for, human_size, is_rtl, models, save_png, script_samples, Feed, Line};
use std::cell::RefCell;
use std::rc::Rc;
use std::time::{Duration, Instant};

fn item(l: &Line) -> LineItem {
    LineItem {
        me: l.me,
        time: l.time.clone().into(),
        mine: l.mine.clone().into(),
        theirs: l.theirs.clone().into(),
        partial: l.partial,
        spoken: l.spoken,
    }
}

fn main() -> Result<(), slint::PlatformError> {
    let started = Instant::now();
    let ui = AppWindow::new()?;
    let feed = Rc::new(RefCell::new(Feed::new()));

    let lines = Rc::new(VecModel::<LineItem>::default());
    ui.set_lines(ModelRc::from(lines.clone()));

    let rows = models();
    let total: u64 = rows.iter().map(|m| m.bytes).sum();
    let model_items = Rc::new(VecModel::from(
        rows.iter()
            .map(|m| ModelItem {
                role: m.role.into(),
                name: m.name.into(),
                languages: m.languages.into(),
                size: human_size(m.bytes).into(),
                license: m.license.into(),
                license_url: m.license_url.into(),
                source: m.source.into(),
                source_url: m.source_url.into(),
                progress: 0.0,
            })
            .collect::<Vec<_>>(),
    ));
    ui.set_models(ModelRc::from(model_items.clone()));
    ui.set_total(human_size(total).into());
    ui.set_samples(ModelRc::new(VecModel::from(
        script_samples()
            .into_iter()
            .map(|(language, text)| Sample { language: language.into(), text: text.into(), font: font_for(language).into(), rtl: is_rtl(text) })
            .collect::<Vec<_>>(),
    )));

    // Copies what changed in the feed into the list model.
    let apply = {
        let feed = feed.clone();
        let lines = lines.clone();
        move || {
            let Some(c) = feed.borrow_mut().take_changes() else { return };
            if c.reset {
                lines.set_vec(c.lines.iter().map(item).collect::<Vec<_>>());
                return;
            }
            let have = lines.row_count();
            let mut new = Vec::new();
            for (k, l) in c.lines.iter().enumerate() {
                let i = c.from + k;
                if i < have {
                    lines.set_row_data(i, item(l));
                } else {
                    new.push(item(l));
                }
            }
            lines.extend(new);
        }
    };
    apply();

    let ticker = Timer::default();
    {
        let ui = ui.as_weak();
        let feed = feed.clone();
        let apply = apply.clone();
        ticker.start(TimerMode::Repeated, Duration::from_millis(100), move || {
            let Some(ui) = ui.upgrade() else { return };
            if ui.get_translating() {
                feed.borrow_mut().tick(Instant::now());
            }
            apply();
        });
    }

    {
        let w = ui.as_weak();
        let feed = feed.clone();
        ui.on_toggle_translation(move || {
            let ui = w.unwrap();
            let on = !ui.get_translating();
            ui.set_translating(on);
            ui.set_status(if on { "Translating · Russian ⇄ English" } else { "Stopped" }.into());
            if !on {
                feed.borrow_mut().stop();
            }
        });
    }
    {
        let w = ui.as_weak();
        let feed = feed.clone();
        ui.on_copy_all(move || {
            let ui = w.unwrap();
            let text = feed.borrow().to_text(ui.get_show_theirs(), ui.get_save_both());
            let note = match arboard::Clipboard::new().and_then(|mut c| c.set_text(text)) {
                Ok(()) => "Copied".to_string(),
                Err(e) => format!("Copy failed: {e}"),
            };
            ui.set_note(note.into());
        });
    }
    {
        let w = ui.as_weak();
        let feed = feed.clone();
        ui.on_save(move || {
            let ui = w.unwrap();
            let Some(path) = rfd::FileDialog::new()
                .set_file_name(default_file_name())
                .add_filter("Text", &["txt"])
                .save_file()
            else {
                return;
            };
            let text = feed.borrow().to_text(ui.get_show_theirs(), ui.get_save_both());
            let note = match std::fs::write(&path, text) {
                Ok(()) => format!("Saved {}", path.display()),
                Err(e) => format!("Not saved: {e}"),
            };
            ui.set_note(note.into());
        });
    }
    {
        let feed = feed.clone();
        ui.on_clear(move || feed.borrow_mut().clear());
    }
    {
        let w = ui.as_weak();
        let feed = feed.clone();
        let apply = apply.clone();
        ui.on_bulk(move || {
            let t0 = Instant::now();
            feed.borrow_mut().add_bulk(5000);
            apply();
            let n = feed.borrow().lines().len();
            w.unwrap().set_note(format!("{n} lines; model updated in {} ms", t0.elapsed().as_millis()).into());
        });
    }
    ui.on_open_url(|url| {
        let _ = open::that(url.as_str());
    });

    let download_timer = Rc::new(Timer::default());
    {
        let w = ui.as_weak();
        let timer = download_timer.clone();
        let model_items = model_items.clone();
        ui.on_download(move || {
            let ui = w.unwrap();
            ui.set_downloading(true);
            let begun = Instant::now();
            let w = w.clone();
            let model_items = model_items.clone();
            timer.start(TimerMode::Repeated, Duration::from_millis(100), move || {
                let ui = w.unwrap();
                let (current, frac, overall) = fake_progress(begun.elapsed(), 6.0);
                for i in 0..model_items.row_count() {
                    let mut m = model_items.row_data(i).unwrap();
                    m.progress = if i < current { 1.0 } else if i == current { frac as f32 } else { 0.0 };
                    model_items.set_row_data(i, m);
                }
                ui.set_overall(overall as f32);
                if overall >= 1.0 {
                    ui.set_downloading(false);
                    ui.set_note("All models downloaded (pretend)".into());
                }
            });
        });
    }

    {
        let w = ui.as_weak();
        ui.window().on_close_requested(move || {
            let ui = w.unwrap();
            if ui.get_translating() {
                ui.set_ask_close(true);
                CloseRequestResponse::KeepWindowShown
            } else {
                CloseRequestResponse::HideWindow
            }
        });
    }
    {
        let w = ui.as_weak();
        ui.on_close_choice(move |choice| {
            let ui = w.unwrap();
            match choice {
                // Stop translation and close; in the real app "Keep running"
                // would leave the daemon running. Both just quit here.
                0 | 1 => {
                    let _ = slint::quit_event_loop();
                }
                _ => ui.set_ask_close(false),
            }
        });
    }

    {
        let w = ui.as_weak();
        let _ = slint::invoke_from_event_loop(move || {
            if let Some(ui) = w.upgrade() {
                ui.set_note(format!("ready in {} ms", started.elapsed().as_millis()).into());
            }
        });
    }
    if std::env::var_os("SPIKE_BENCH").is_some() {
        bench(&ui, started, feed.clone(), apply.clone());
    }
    // For CPU sampling: SPIKE_BULK=<n> starts with n more lines,
    // SPIKE_LIVE=1 starts translating at once.
    if let Some(n) = std::env::var("SPIKE_BULK").ok().and_then(|v| v.parse().ok()) {
        feed.borrow_mut().add_bulk(n);
        apply();
    }
    if std::env::var_os("SPIKE_LIVE").is_some() {
        ui.invoke_toggle_translation();
    }
    let _shots = std::env::var_os("SPIKE_SHOT").map(|dir| shots(&ui, dir.into()));
    ui.run()
}

/// `SPIKE_SHOT=<dir>`: saves PNGs of the screens there, then quits.
fn shots(ui: &AppWindow, dir: std::path::PathBuf) -> Timer {
    let step = std::cell::Cell::new(0);
    let w = ui.as_weak();
    let t = Timer::default();
    t.start(TimerMode::Repeated, Duration::from_millis(400), move || {
        let ui = w.unwrap();
        let snap = |name: &str| {
            let img = ui.window().take_snapshot().expect("snapshot");
            save_png(&dir.join(name), img.width(), img.height(), img.as_bytes());
        };
        match step.get() {
            1 => snap("slint-conversation.png"),
            2 => {
                ui.set_fix_text(false);
                ui.set_tab(2);
            }
            3 => snap("slint-text-default.png"),
            4 => ui.set_fix_text(true),
            5 => snap("slint-text-fixed.png"),
            6 => ui.set_tab(1),
            7 => snap("slint-models.png"),
            8 => {
                let _ = slint::quit_event_loop();
            }
            _ => {}
        }
        step.set(step.get() + 1);
    });
    t
}

/// `SPIKE_BENCH=1`: time to the first frame, then add 5,000 lines and switch
/// the language, each time until the next frame is drawn; writes
/// spike-bench-slint.txt.
fn bench(ui: &AppWindow, started: Instant, feed: Rc<RefCell<Feed>>, apply: impl Fn() + 'static) {
    use slint::RenderingState;
    use std::cell::Cell;
    let first_frame: Rc<Cell<Option<u128>>> = Rc::default();
    let pending: Rc<Cell<Option<(&'static str, Instant)>>> = Rc::default();
    let report: Rc<RefCell<String>> = Rc::default();
    {
        let (first_frame, pending, report) = (first_frame.clone(), pending.clone(), report.clone());
        ui.window()
            .set_rendering_notifier(move |state, _| {
                if !matches!(state, RenderingState::AfterRendering) {
                    return;
                }
                if first_frame.get().is_none() {
                    first_frame.set(Some(started.elapsed().as_millis()));
                    report.borrow_mut().push_str(&format!("first_frame_ms={}\n", started.elapsed().as_millis()));
                }
                if let Some((what, t0)) = pending.take() {
                    report.borrow_mut().push_str(&format!("{what}={}\n", t0.elapsed().as_millis()));
                    let _ = std::fs::write("spike-bench-slint.txt", report.borrow().as_str());
                }
            })
            .expect("rendering notifier");
    }
    {
        let (w, pending, report) = (ui.as_weak(), pending.clone(), report.clone());
        Timer::single_shot(Duration::from_millis(1500), move || {
            let t0 = Instant::now();
            feed.borrow_mut().add_bulk(5000);
            apply();
            let n = feed.borrow().lines().len();
            report.borrow_mut().push_str(&format!("lines={n}\nmodel_update_ms={}\n", t0.elapsed().as_millis()));
            pending.set(Some(("add_5000_to_frame_ms", t0)));
            w.unwrap().window().request_redraw();
        });
    }
    {
        let w = ui.as_weak();
        Timer::single_shot(Duration::from_millis(3000), move || {
            let t0 = Instant::now();
            let ui = w.unwrap();
            ui.set_show_theirs(true);
            pending.set(Some(("toggle_language_to_frame_ms", t0)));
            ui.window().request_redraw();
        });
    }
}
