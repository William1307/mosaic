//! Windows the OS minimized during a display switch. Windows 11 minimizes the windows of a monitor
//! that goes away ("Minimize windows when a monitor is disconnected", on by default), and an Apollo
//! session switches the physical monitors off; minimized windows leave the list, so they would
//! vanish from the Mac. The agent restores them, and while Windows shows them again they stay in the
//! list at their last rect, so the Mac doesn't close and reopen them. Pure: time is passed in.

use mosaic_proto::{Size, Window};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

/// How long after the last canvas change a vanished window still counts as the switch's doing.
pub const SWITCH_WINDOW: Duration = Duration::from_secs(5);
/// How long a restored window stays listed at its last rect while it isn't shown again.
pub const GRACE: Duration = Duration::from_secs(2);

#[derive(Debug, Default)]
pub struct DisplaySwitch {
    canvas: Option<Size>,
    /// The last snapshot's windows.
    last: HashMap<u64, Window>,
    /// During a switch: when the canvas last changed, and the windows listed before it began.
    switch: Option<(Instant, HashSet<u64>)>,
    /// Already returned during this switch.
    handled: HashSet<u64>,
    /// Restored windows kept in the list until they show up again (or `GRACE` passes).
    held: HashMap<u64, (Window, Instant)>,
}

impl DisplaySwitch {
    pub fn new() -> Self {
        Self::default()
    }

    /// One poll, with the source's own snapshot. Returns, as last seen, the windows that were listed
    /// before the current switch began and have vanished since: restore them if the OS minimized
    /// them (a window that really closed won't be). Windows already minimized before the switch are
    /// never returned.
    pub fn update(&mut self, canvas: Size, windows: &[Window], now: Instant) -> Vec<Window> {
        let previous = std::mem::replace(
            &mut self.last,
            windows.iter().map(|w| (w.id, w.clone())).collect(),
        );
        if self.canvas.is_some_and(|c| c != canvas) {
            // A switch comes in steps (both displays, then the virtual one): keep the first "before".
            let before = match self.switch.take() {
                Some((at, before)) if now.duration_since(at) < SWITCH_WINDOW => before,
                _ => {
                    self.handled.clear();
                    previous.keys().copied().collect()
                }
            };
            self.switch = Some((now, before));
        }
        self.canvas = Some(canvas);

        let Some((at, before)) = &self.switch else {
            return Vec::new();
        };
        if now.duration_since(*at) >= SWITCH_WINDOW {
            self.switch = None;
            return Vec::new();
        }
        let mut gone: Vec<Window> = before
            .iter()
            .filter(|id| !self.last.contains_key(id) && !self.handled.contains(id))
            .filter_map(|id| previous.get(id).cloned())
            .collect();
        gone.sort_unstable_by_key(|w| w.id);
        self.handled.extend(gone.iter().map(|w| w.id));
        gone
    }

    /// `window` was restored: keep it listed until it shows up again.
    pub fn hold(&mut self, window: Window, now: Instant) {
        self.held.insert(window.id, (window, now));
    }

    /// Add held windows that the snapshot doesn't list (yet) to it.
    pub fn fill(&mut self, windows: &mut Vec<Window>, now: Instant) {
        let listed: HashSet<u64> = windows.iter().map(|w| w.id).collect();
        self.held
            .retain(|id, (_, since)| !listed.contains(id) && now.duration_since(*since) < GRACE);
        windows.extend(self.held.values().map(|(w, _)| w.clone()));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const PHYSICAL: Size = Size {
        width: 4480,
        height: 1440,
    };
    const BOTH: Size = Size {
        width: 7936,
        height: 2234,
    };
    const VIRTUAL: Size = Size {
        width: 3456,
        height: 2234,
    };

    fn ws(v: &[u64]) -> Vec<Window> {
        v.iter()
            .map(|&id| Window {
                id,
                pid: 1,
                process: "app.exe".into(),
                title: format!("w{id}"),
                rect: mosaic_proto::Rect {
                    x: 0,
                    y: 0,
                    width: 10,
                    height: 10,
                },
                kind: mosaic_proto::WindowKind::Normal,
                owner: None,
            })
            .collect()
    }

    fn ids(v: Vec<Window>) -> Vec<u64> {
        v.iter().map(|w| w.id).collect()
    }

    #[test]
    fn windows_that_vanish_right_after_a_switch_are_returned_once() {
        let mut d = DisplaySwitch::new();
        let t0 = Instant::now();
        let ms = Duration::from_millis(1);
        assert!(d.update(PHYSICAL, &ws(&[1, 2]), t0).is_empty());
        // Steps of one switch; the minimized-before window 3 shows up briefly, then vanishes.
        assert!(d.update(BOTH, &ws(&[1, 2, 3]), t0 + ms * 100).is_empty());
        assert!(d
            .update(VIRTUAL, &ws(&[1, 2, 3]), t0 + ms * 2000)
            .is_empty());
        assert_eq!(ids(d.update(VIRTUAL, &ws(&[1]), t0 + ms * 3000)), vec![2]);
        assert!(
            d.update(VIRTUAL, &ws(&[1]), t0 + ms * 3100).is_empty(),
            "returned once"
        );
    }

    #[test]
    fn nothing_without_a_switch_or_after_it_settles() {
        let mut d = DisplaySwitch::new();
        let t0 = Instant::now();
        d.update(PHYSICAL, &ws(&[1, 2]), t0);
        assert!(
            d.update(PHYSICAL, &ws(&[1]), t0 + SWITCH_WINDOW).is_empty(),
            "user minimized or closed it: no switch"
        );
        d.update(VIRTUAL, &ws(&[1]), t0 + SWITCH_WINDOW * 2);
        assert!(
            d.update(VIRTUAL, &ws(&[]), t0 + SWITCH_WINDOW * 4)
                .is_empty(),
            "long after the switch"
        );
    }

    #[test]
    fn switching_back_returns_windows_again() {
        let mut d = DisplaySwitch::new();
        let t0 = Instant::now();
        d.update(PHYSICAL, &ws(&[1]), t0);
        d.update(VIRTUAL, &ws(&[]), t0 + Duration::from_secs(1));
        let t1 = t0 + Duration::from_secs(60);
        d.update(VIRTUAL, &ws(&[1]), t1);
        assert_eq!(
            ids(d.update(PHYSICAL, &ws(&[]), t1 + Duration::from_secs(1))),
            vec![1]
        );
    }

    #[test]
    fn a_restored_window_stays_listed_until_it_shows_up_or_the_grace_ends() {
        let mut d = DisplaySwitch::new();
        let t0 = Instant::now();
        let ms = Duration::from_millis(1);
        d.update(PHYSICAL, &ws(&[1, 2]), t0);
        let gone = d.update(VIRTUAL, &ws(&[1]), t0 + ms * 100);
        assert_eq!(ids(gone.clone()), vec![2]);
        d.hold(gone[0].clone(), t0 + ms * 100);

        let mut snap = ws(&[1]);
        d.fill(&mut snap, t0 + ms * 200);
        assert_eq!(ids(snap), vec![1, 2], "kept while Windows restores it");

        let mut snap = ws(&[1, 2]);
        d.fill(&mut snap, t0 + ms * 300);
        assert_eq!(ids(snap.clone()), vec![1, 2], "shown again: not doubled");
        let mut later = ws(&[1]);
        d.fill(&mut later, t0 + ms * 400);
        assert_eq!(ids(later), vec![1], "released once it showed up");

        let mut d = DisplaySwitch::new();
        d.update(PHYSICAL, &ws(&[1, 2]), t0);
        let gone = d.update(VIRTUAL, &ws(&[1]), t0 + ms * 100);
        d.hold(gone[0].clone(), t0 + ms * 100);
        let mut snap = ws(&[1]);
        d.fill(&mut snap, t0 + ms * 100 + GRACE);
        assert_eq!(
            ids(snap),
            vec![1],
            "never came back: dropped after the grace"
        );
    }
}
