//! Turns successive snapshots into protocol events.

use crate::source::Snapshot;
use mosaic_proto::{Message, Window};
use std::collections::HashMap;

#[derive(Debug, Default)]
pub struct Tracker {
    windows: HashMap<u64, Window>,
    /// Ids in the order they were first seen, for a stable snapshot order.
    order: Vec<u64>,
    focus: Option<u64>,
}

impl Tracker {
    pub fn new() -> Self {
        Self::default()
    }

    /// Diff `snap` against the last state and return the events, in this order:
    /// opened → updated → closed → focus. Focus comes last so a client never sees
    /// focus move to a window it doesn't know yet.
    pub fn update(&mut self, snap: Snapshot) -> Vec<Message> {
        let mut opened = Vec::new();
        let mut updated = Vec::new();
        let mut seen = HashMap::with_capacity(snap.windows.len());

        for w in snap.windows {
            match self.windows.get(&w.id) {
                None => {
                    self.order.push(w.id);
                    opened.push(Message::WindowOpened { window: w.clone() });
                }
                Some(old) if *old != w => {
                    updated.push(Message::WindowUpdated { window: w.clone() })
                }
                Some(_) => {}
            }
            seen.insert(w.id, w);
        }

        let closed: Vec<Message> = self
            .order
            .iter()
            .filter(|id| !seen.contains_key(id))
            .map(|id| Message::WindowClosed { id: *id })
            .collect();
        self.order.retain(|id| seen.contains_key(id));
        self.windows = seen;

        // Focus on a window we don't track (desktop, taskbar, a filtered window) = no focus.
        let focus = snap.focus.filter(|id| self.windows.contains_key(id));
        let mut events = opened;
        events.extend(updated);
        events.extend(closed);
        if focus != self.focus {
            self.focus = focus;
            events.push(Message::FocusChanged { id: focus });
        }
        events
    }

    /// Full state for a newly connected client, ending with `snapshot_complete`.
    pub fn snapshot_messages(&self) -> Vec<Message> {
        let mut out: Vec<Message> = self
            .order
            .iter()
            .map(|id| Message::WindowOpened {
                window: self.windows[id].clone(),
            })
            .collect();
        out.push(Message::FocusChanged { id: self.focus });
        out.push(Message::SnapshotComplete);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use mosaic_proto::{Rect, WindowKind};

    fn win(id: u64, title: &str) -> Window {
        Window {
            id,
            pid: 1,
            process: "app.exe".into(),
            title: title.into(),
            rect: Rect {
                x: 0,
                y: 0,
                width: 100,
                height: 100,
            },
            kind: WindowKind::Normal,
            owner: None,
        }
    }

    fn snap(windows: Vec<Window>, focus: Option<u64>) -> Snapshot {
        Snapshot { windows, focus }
    }

    #[test]
    fn first_snapshot_opens_everything_then_focus() {
        let mut t = Tracker::new();
        let ev = t.update(snap(vec![win(1, "a"), win(2, "b")], Some(2)));
        assert_eq!(ev.len(), 3);
        assert!(matches!(ev[0], Message::WindowOpened { ref window } if window.id == 1));
        assert!(matches!(ev[1], Message::WindowOpened { ref window } if window.id == 2));
        assert_eq!(ev[2], Message::FocusChanged { id: Some(2) });
    }

    #[test]
    fn unchanged_snapshot_emits_nothing() {
        let mut t = Tracker::new();
        t.update(snap(vec![win(1, "a")], Some(1)));
        assert!(t.update(snap(vec![win(1, "a")], Some(1))).is_empty());
    }

    #[test]
    fn title_change_is_an_update_with_full_state() {
        let mut t = Tracker::new();
        t.update(snap(vec![win(1, "a")], None));
        let ev = t.update(snap(vec![win(1, "b")], None));
        assert_eq!(
            ev,
            vec![Message::WindowUpdated {
                window: win(1, "b")
            }]
        );
    }

    #[test]
    fn closing_the_focused_window_clears_focus_after_close() {
        let mut t = Tracker::new();
        t.update(snap(vec![win(1, "a"), win(2, "b")], Some(1)));
        let ev = t.update(snap(vec![win(2, "b")], Some(1))); // stale focus id from the OS
        assert_eq!(
            ev,
            vec![
                Message::WindowClosed { id: 1 },
                Message::FocusChanged { id: None }
            ]
        );
    }

    #[test]
    fn focus_on_untracked_window_is_none() {
        let mut t = Tracker::new();
        let ev = t.update(snap(vec![win(1, "a")], Some(999)));
        assert_eq!(ev.len(), 1, "no focus event: None -> None");
    }

    #[test]
    fn snapshot_messages_replays_state_in_first_seen_order() {
        let mut t = Tracker::new();
        t.update(snap(vec![win(5, "x")], None));
        t.update(snap(vec![win(3, "y"), win(5, "x")], Some(3)));
        let m = t.snapshot_messages();
        assert!(matches!(m[0], Message::WindowOpened { ref window } if window.id == 5));
        assert!(matches!(m[1], Message::WindowOpened { ref window } if window.id == 3));
        assert_eq!(m[2], Message::FocusChanged { id: Some(3) });
        assert_eq!(m[3], Message::SnapshotComplete);
    }
}
