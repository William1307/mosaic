//! Where window state comes from. The Windows agent implements [`WindowSource`] with
//! Win32 calls; tests and the fake host use [`MemorySource`].

use mosaic_proto::{Message, Rect, Size, Window};
use std::collections::BTreeMap;

/// Everything the host knows at one instant.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Snapshot {
    /// Top-level windows to mirror. Order is preserved in `window_opened` events.
    pub windows: Vec<Window>,
    /// The foreground window, if it is one we track.
    pub focus: Option<u64>,
}

pub trait WindowSource: Send {
    /// Current state. Called every poll interval, so keep it cheap.
    fn snapshot(&mut self) -> Snapshot;
    /// Client asked to focus `id`. Errors are sent back to the client as `error`.
    fn focus(&mut self, id: u64) -> Result<(), String>;
    /// Client asked to close `id` politely.
    fn close(&mut self, id: u64) -> Result<(), String>;
    /// Layout wants `id` at `rect` (same coordinates as `Window::rect`). Size is not changed.
    fn move_window(&mut self, id: u64, rect: Rect) -> Result<(), String>;
    /// Canvas size as of the last `snapshot`, if the source knows it (the agent's desktop changes
    /// when Apollo adds its virtual display). `None`: `ServerConfig::canvas` is used.
    fn canvas(&self) -> Option<Size> {
        None
    }
    /// The display switch may have minimized `id` (see `display_switch`): show it again without
    /// activating it, if it is minimized. `Ok(true)` if it was.
    fn restore(&mut self, _id: u64) -> Result<bool, String> {
        Ok(false)
    }
}

/// In-memory source driven by protocol messages. Used by the fake host (scenario replay)
/// and by tests. It behaves like a cooperative Windows: focus and close always work.
#[derive(Debug, Default)]
pub struct MemorySource {
    windows: BTreeMap<u64, Window>,
    order: Vec<u64>,
    focus: Option<u64>,
    canvas: Option<Size>,
}

impl MemorySource {
    pub fn new() -> Self {
        Self::default()
    }

    /// Apply a host→client message as if it had happened on the host.
    /// Client→host and handshake messages are ignored.
    pub fn apply(&mut self, msg: &Message) {
        match msg {
            Message::WindowOpened { window } | Message::WindowUpdated { window } => {
                if !self.windows.contains_key(&window.id) {
                    self.order.push(window.id);
                }
                self.windows.insert(window.id, window.clone());
            }
            Message::WindowClosed { id } => self.remove(*id),
            Message::FocusChanged { id } => self.focus = *id,
            _ => {}
        }
    }

    /// Pretend the host's desktop changed size (e.g. Apollo's virtual display appeared).
    pub fn set_canvas(&mut self, canvas: Size) {
        self.canvas = Some(canvas);
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }

    fn remove(&mut self, id: u64) {
        self.windows.remove(&id);
        self.order.retain(|w| *w != id);
        if self.focus == Some(id) {
            self.focus = None;
        }
    }
}

impl WindowSource for MemorySource {
    fn snapshot(&mut self) -> Snapshot {
        Snapshot {
            windows: self
                .order
                .iter()
                .map(|id| self.windows[id].clone())
                .collect(),
            focus: self.focus,
        }
    }

    fn focus(&mut self, id: u64) -> Result<(), String> {
        if self.windows.contains_key(&id) {
            self.focus = Some(id);
            Ok(())
        } else {
            Err(format!("no window {id}"))
        }
    }

    fn close(&mut self, id: u64) -> Result<(), String> {
        if self.windows.contains_key(&id) {
            self.remove(id);
            Ok(())
        } else {
            Err(format!("no window {id}"))
        }
    }

    fn move_window(&mut self, id: u64, rect: Rect) -> Result<(), String> {
        let w = self.windows.get_mut(&id).ok_or(format!("no window {id}"))?;
        (w.rect.x, w.rect.y) = (rect.x, rect.y);
        Ok(())
    }

    fn canvas(&self) -> Option<Size> {
        self.canvas
    }
}
