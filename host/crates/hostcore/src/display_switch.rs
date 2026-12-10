//! Windows the OS minimized during a display switch. Windows 11 minimizes the windows of a monitor
//! that goes away ("Minimize windows when a monitor is disconnected", on by default), and an Apollo
//! session switches the physical monitors off; minimized windows leave the list, so they would
//! vanish from the Mac. Pure: time is passed in.

use mosaic_proto::Size;
use std::collections::HashSet;
use std::time::{Duration, Instant};

/// How long after the last canvas change a vanished window still counts as the switch's doing.
pub const SWITCH_WINDOW: Duration = Duration::from_secs(5);

#[derive(Debug, Default)]
pub struct DisplaySwitch {
    canvas: Option<Size>,
    /// Ids in the last snapshot.
    listed: HashSet<u64>,
    /// During a switch: when the canvas last changed, and the windows listed before it began.
    switch: Option<(Instant, HashSet<u64>)>,
    /// Already returned during this switch.
    handled: HashSet<u64>,
}

impl DisplaySwitch {
    pub fn new() -> Self {
        Self::default()
    }

    /// One poll. Returns windows that were listed before the current switch began and have
    /// vanished since: restore them if the OS minimized them (a window that really closed won't be).
    /// Windows that were already minimized before the switch are never returned.
    pub fn update(&mut self, canvas: Size, listed: &HashSet<u64>, now: Instant) -> Vec<u64> {
        if self.canvas.is_some_and(|c| c != canvas) {
            // A switch comes in steps (both displays, then the virtual one): keep the first "before".
            let before = match self.switch.take() {
                Some((at, before)) if now.duration_since(at) < SWITCH_WINDOW => before,
                _ => {
                    self.handled.clear();
                    self.listed.clone()
                }
            };
            self.switch = Some((now, before));
        }
        self.canvas = Some(canvas);
        self.listed = listed.clone();

        let Some((at, before)) = &self.switch else {
            return Vec::new();
        };
        if now.duration_since(*at) >= SWITCH_WINDOW {
            self.switch = None;
            return Vec::new();
        }
        let mut gone: Vec<u64> = before
            .iter()
            .filter(|id| !listed.contains(id) && !self.handled.contains(id))
            .copied()
            .collect();
        gone.sort_unstable();
        self.handled.extend(&gone);
        gone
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

    fn ids(v: &[u64]) -> HashSet<u64> {
        v.iter().copied().collect()
    }

    #[test]
    fn windows_that_vanish_right_after_a_switch_are_returned_once() {
        let mut d = DisplaySwitch::new();
        let t0 = Instant::now();
        let ms = Duration::from_millis(1);
        assert!(d.update(PHYSICAL, &ids(&[1, 2]), t0).is_empty());
        // Steps of one switch; the minimized-before window 3 shows up briefly, then vanishes.
        assert!(d.update(BOTH, &ids(&[1, 2, 3]), t0 + ms * 100).is_empty());
        assert!(d
            .update(VIRTUAL, &ids(&[1, 2, 3]), t0 + ms * 2000)
            .is_empty());
        assert_eq!(d.update(VIRTUAL, &ids(&[1]), t0 + ms * 3000), vec![2]);
        assert!(
            d.update(VIRTUAL, &ids(&[1]), t0 + ms * 3100).is_empty(),
            "returned once"
        );
    }

    #[test]
    fn nothing_without_a_switch_or_after_it_settles() {
        let mut d = DisplaySwitch::new();
        let t0 = Instant::now();
        d.update(PHYSICAL, &ids(&[1, 2]), t0);
        assert!(
            d.update(PHYSICAL, &ids(&[1]), t0 + SWITCH_WINDOW)
                .is_empty(),
            "user minimized or closed it: no switch"
        );
        d.update(VIRTUAL, &ids(&[1]), t0 + SWITCH_WINDOW * 2);
        assert!(
            d.update(VIRTUAL, &ids(&[]), t0 + SWITCH_WINDOW * 4)
                .is_empty(),
            "long after the switch"
        );
    }

    #[test]
    fn switching_back_returns_windows_again() {
        let mut d = DisplaySwitch::new();
        let t0 = Instant::now();
        d.update(PHYSICAL, &ids(&[1]), t0);
        d.update(VIRTUAL, &ids(&[]), t0 + Duration::from_secs(1));
        let t1 = t0 + Duration::from_secs(60);
        d.update(VIRTUAL, &ids(&[1]), t1);
        assert_eq!(
            d.update(PHYSICAL, &ids(&[]), t1 + Duration::from_secs(1)),
            vec![1]
        );
    }
}
