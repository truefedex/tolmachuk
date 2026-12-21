//! The tray icon (Windows) / menu bar icon (macOS): a visible place for a
//! translation that keeps running with the window closed. Its menu: show
//! the window, stop the translation, quit.
//!
//! Linux has none (no tray every desktop shows): there the window's close
//! button quits, as before.

use crate::strings as s;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TrayAction {
    Show,
    Stop,
    Quit,
}

pub const ICON_SIZE: u32 = 32;

/// The icon, RGBA: a disc with two speech marks; a green dot while
/// translating.
pub fn icon_rgba(translating: bool) -> Vec<u8> {
    let n = ICON_SIZE as i32;
    let mut px = vec![0u8; (n * n * 4) as usize];
    let mut put = |x: i32, y: i32, c: [u8; 4]| {
        let i = ((y * n + x) * 4) as usize;
        px[i..i + 4].copy_from_slice(&c);
    };
    let c = (n as f32 - 1.0) / 2.0;
    for y in 0..n {
        for x in 0..n {
            let (dx, dy) = (x as f32 - c, y as f32 - c);
            let d = (dx * dx + dy * dy).sqrt();
            if d <= c {
                put(x, y, [0x2a, 0x6f, 0xdb, 0xff]);
            }
            // two short bars, like the lines of a speech bubble
            let bar = |y0: i32, x0: i32, x1: i32| y >= y0 && y < y0 + 3 && x >= x0 && x <= x1;
            if bar(10, 8, 23) || bar(15, 8, 19) || bar(20, 8, 15) {
                put(x, y, [0xff, 0xff, 0xff, 0xff]);
            }
            if translating {
                let (gx, gy) = (x as f32 - 25.0, y as f32 - 25.0);
                let g = (gx * gx + gy * gy).sqrt();
                if g <= 6.5 {
                    put(x, y, if g <= 5.0 { [0x22, 0xc5, 0x5e, 0xff] } else { [0xff, 0xff, 0xff, 0xff] });
                }
            }
        }
    }
    px
}

#[cfg(any(windows, target_os = "macos"))]
mod imp {
    use super::*;
    use tray_icon::menu::{Menu, MenuEvent, MenuItem, PredefinedMenuItem};
    use tray_icon::{Icon, MouseButton, MouseButtonState, TrayIcon, TrayIconBuilder, TrayIconEvent};

    pub struct Tray {
        icon: TrayIcon,
        show: MenuItem,
        stop: MenuItem,
        quit: MenuItem,
        translating: Option<bool>,
    }

    fn icon(translating: bool) -> anyhow::Result<Icon> {
        Ok(Icon::from_rgba(icon_rgba(translating), ICON_SIZE, ICON_SIZE)?)
    }

    impl Tray {
        /// Must run on the main thread with the event loop running (macOS).
        pub fn new() -> anyhow::Result<Tray> {
            let show = MenuItem::new(s::TRAY_SHOW(), true, None);
            let stop = MenuItem::new(s::TRAY_STOP(), false, None);
            let quit = MenuItem::new(s::TRAY_QUIT(), true, None);
            let menu = Menu::new();
            menu.append_items(&[&show, &stop, &PredefinedMenuItem::separator(), &quit])?;
            let icon = TrayIconBuilder::new()
                .with_menu(Box::new(menu))
                .with_tooltip(s::TRAY_IDLE())
                .with_icon(icon(false)?)
                // a left click shows the window; the menu is on the right button
                .with_menu_on_left_click(cfg!(target_os = "macos"))
                .build()?;
            Ok(Tray { icon, show, stop, quit, translating: None })
        }

        /// The menu and tooltip in the app's current language.
        pub fn retext(&mut self) {
            self.show.set_text(s::TRAY_SHOW());
            self.stop.set_text(s::TRAY_STOP());
            self.quit.set_text(s::TRAY_QUIT());
            // the tooltip follows at the next state check
            self.translating = None;
        }

        pub fn set_translating(&mut self, on: bool) {
            if self.translating == Some(on) {
                return;
            }
            self.translating = Some(on);
            self.stop.set_enabled(on);
            let _ = self.icon.set_tooltip(Some(if on { s::TRAY_TRANSLATING() } else { s::TRAY_IDLE() }));
            if let Ok(i) = icon(on) {
                let _ = self.icon.set_icon(Some(i));
            }
        }

        /// What was clicked since the last call.
        pub fn poll(&self) -> Vec<TrayAction> {
            let mut v = Vec::new();
            while let Ok(e) = MenuEvent::receiver().try_recv() {
                if e.id == *self.show.id() {
                    v.push(TrayAction::Show);
                } else if e.id == *self.stop.id() {
                    v.push(TrayAction::Stop);
                } else if e.id == *self.quit.id() {
                    v.push(TrayAction::Quit);
                }
            }
            while let Ok(e) = TrayIconEvent::receiver().try_recv() {
                if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = e {
                    if !cfg!(target_os = "macos") {
                        v.push(TrayAction::Show);
                    }
                }
            }
            v
        }
    }
}

#[cfg(not(any(windows, target_os = "macos")))]
mod imp {
    use super::*;

    pub struct Tray;

    impl Tray {
        pub fn new() -> anyhow::Result<Tray> {
            anyhow::bail!("no tray icon on this system")
        }
        pub fn set_translating(&mut self, _on: bool) {}
        pub fn retext(&mut self) {}
        pub fn poll(&self) -> Vec<TrayAction> {
            Vec::new()
        }
    }
}

pub use imp::Tray;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_icon_shows_translation() {
        let idle = icon_rgba(false);
        let on = icon_rgba(true);
        assert_eq!(idle.len(), (ICON_SIZE * ICON_SIZE * 4) as usize);
        assert_ne!(idle, on);
        // the corners stay clear; the green dot is in the lower right
        assert_eq!(idle[3], 0);
        let at = |x: u32, y: u32| ((y * ICON_SIZE + x) * 4) as usize;
        assert_eq!(&on[at(25, 25)..at(25, 25) + 4], &[0x22, 0xc5, 0x5e, 0xff]);
    }
}
