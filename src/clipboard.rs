//! Copy and paste on X11 and XWayland.
//!
//! The interface library calls `xclip` or `xsel` there. Few desktops have them,
//! and without them nothing can be pasted, so NuxApps talks to the X server itself.

use std::io;
use std::sync::Arc;
use std::time::{Duration, Instant};

use iron_engine_ui::services::{ClipboardService, install_widget_clipboard};
use iron_platform::{Clipboard, PlatformError, PlatformResult};
use x11rb::connection::Connection;
use x11rb::protocol::Event;
use x11rb::protocol::xproto::*;
use x11rb::rust_connection::RustConnection;
use x11rb::wrapper::ConnectionExt as _;

type Result<T> = std::result::Result<T, Box<dyn std::error::Error>>;

x11rb::atom_manager! {
    Atoms: AtomsCookie {
        CLIPBOARD,
        TARGETS,
        UTF8_STRING,
        INCR,
        NUXAPPS_PASTE,
        PLAIN: b"text/plain;charset=utf-8",
    }
}

struct Session { x: RustConnection, window: Window, atoms: Atoms }

impl Session {
    fn open() -> Result<Self> {
        let (x, screen) = x11rb::connect(None)?;
        let (window, root) = (x.generate_id()?, x.setup().roots[screen].root);
        let events = CreateWindowAux::new().event_mask(EventMask::PROPERTY_CHANGE);
        x.create_window(0, window, root, 0, 0, 1, 1, 0, WindowClass::INPUT_ONLY, 0, &events)?;
        let atoms = Atoms::new(&x)?.reply()?;
        Ok(Self { x, window, atoms })
    }

    /// The next event, or an error when the other program stays silent.
    fn wait(&self, until: Instant) -> Result<Event> {
        loop {
            if let Some(event) = self.x.poll_for_event()? { return Ok(event) }
            if Instant::now() > until { return Err(io::Error::from(io::ErrorKind::TimedOut).into()) }
            std::thread::sleep(Duration::from_millis(2));
        }
    }

    fn take(&self) -> Result<GetPropertyReply> {
        Ok(self.x.get_property(true, self.window, self.atoms.NUXAPPS_PASTE, AtomEnum::ANY, 0, u32::MAX / 4)?.reply()?)
    }

    fn paste(&self) -> Result<String> {
        let a = &self.atoms;
        if self.x.get_selection_owner(a.CLIPBOARD)?.reply()?.owner == x11rb::NONE { return Ok(String::new()) }
        self.x.convert_selection(self.window, a.CLIPBOARD, a.UTF8_STRING, a.NUXAPPS_PASTE, x11rb::CURRENT_TIME)?;
        self.x.flush()?;
        let soon = || Instant::now() + Duration::from_secs(1);
        let until = soon();
        loop {
            match self.wait(until)? {
                // A picture or a file is there, not text.
                Event::SelectionNotify(e) if e.property == x11rb::NONE => return Ok(String::new()),
                Event::SelectionNotify(_) => break,
                _ => {}
            }
        }
        let first = self.take()?;
        let mut text = first.value;
        if first.type_ == a.INCR {
            // A long text comes in parts; an empty one is the end.
            text.clear();
            self.x.flush()?;
            loop {
                let Event::PropertyNotify(e) = self.wait(soon())? else { continue };
                if e.atom != a.NUXAPPS_PASTE || e.state != Property::NEW_VALUE { continue }
                let part = self.take()?.value;
                self.x.flush()?;
                if part.is_empty() { break }
                text.extend(part);
            }
        }
        Ok(String::from_utf8_lossy(&text).into_owned())
    }

    fn own(&self) -> Result<()> {
        self.x.set_selection_owner(self.window, self.atoms.CLIPBOARD, x11rb::CURRENT_TIME)?;
        if self.x.get_selection_owner(self.atoms.CLIPBOARD)?.reply()?.owner == self.window { Ok(()) }
        else { Err(io::Error::other("another program keeps the clipboard").into()) }
    }

    /// Hands out the text until another program copies something.
    fn serve(&self, text: &str) -> Result<()> {
        let a = &self.atoms;
        loop {
            match self.x.wait_for_event()? {
                Event::SelectionClear(_) => return Ok(()),
                Event::SelectionRequest(e) => {
                    let property = if e.property == x11rb::NONE { e.target } else { e.property };
                    let done = if e.target == a.TARGETS {
                        self.x.change_property32(PropMode::REPLACE, e.requestor, property, AtomEnum::ATOM, &[a.TARGETS, a.UTF8_STRING, a.PLAIN])?;
                        true
                    } else if e.target == a.UTF8_STRING || e.target == a.PLAIN {
                        self.x.change_property8(PropMode::REPLACE, e.requestor, property, e.target, text.as_bytes())?;
                        true
                    } else { false };
                    let answer = SelectionNotifyEvent { response_type: SELECTION_NOTIFY_EVENT, sequence: 0, time: e.time, requestor: e.requestor,
                        selection: e.selection, target: e.target, property: if done { property } else { x11rb::NONE } };
                    self.x.send_event(false, e.requestor, EventMask::NO_EVENT, answer)?;
                    self.x.flush()?;
                }
                _ => {}
            }
        }
    }
}

struct X11;

impl Clipboard for X11 {
    fn clipboard_platform(&self) -> &'static str { "x11" }

    fn get_text(&self) -> PlatformResult<String> {
        Session::open().and_then(|s| s.paste()).map_err(|e| PlatformError::Failed(e.to_string()))
    }

    fn set_text(&self, text: &str) -> PlatformResult<()> {
        let session = Session::open().and_then(|s| s.own().map(|()| s)).map_err(|e| PlatformError::Failed(e.to_string()))?;
        let text = text.to_owned();
        std::thread::spawn(move || { let _ = session.serve(&text); });
        Ok(())
    }
}

/// Call on the interface thread, before the window opens.
pub fn install() { install_widget_clipboard(ClipboardService::with_backend(Arc::new(X11))); }

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    #[ignore = "replaces the clipboard of the running desktop; run it on a separate X server"]
    fn copied_text_comes_back() {
        for text in ["https://www.dafont.com/lemon-milk.font", "İğne 🧵", &"long ".repeat(200_000)] {
            X11.set_text(text).unwrap();
            assert_eq!(X11.get_text().unwrap(), text);
        }
    }
}
