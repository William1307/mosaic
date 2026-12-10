//! When the agent may move windows to the layout without fighting users or apps (ADR-0005).
//! Pure: time is passed in, so every rule is unit-tested.

use crate::hlog;
use crate::layout::{layout, packs};
use mosaic_proto::{Rect, Size, Window};
use std::collections::{HashMap, HashSet};
use std::time::{Duration, Instant};

#[derive(Debug, Clone, Copy)]
pub struct ArrangePolicy {
    /// Make no moves while any window's rect changed this recently (user drag, animation).
    pub settle: Duration,
    /// At most one move per window this often; until then it counts as still moving.
    pub min_interval: Duration,
    /// This many moves of one window within `fight_window` means the app is moving itself back…
    pub max_moves: usize,
    pub fight_window: Duration,
    /// …so leave it where it wants to be for this long.
    pub pause: Duration,
    /// A window in continuous motion for longer than this (animation, an app positioning itself)
    /// stops holding everyone else up and is left where it is until it settles.
    pub max_motion: Duration,
    /// Make no moves for this long after the canvas changes size: an Apollo session switches
    /// displays in steps (both, then the virtual one alone), and the in-between canvas is wrong.
    pub canvas_settle: Duration,
}

impl Default for ArrangePolicy {
    fn default() -> Self {
        Self {
            settle: Duration::from_millis(500),
            min_interval: Duration::from_secs(2),
            max_moves: 3,
            fight_window: Duration::from_secs(30),
            pause: Duration::from_secs(60),
            max_motion: Duration::from_secs(10),
            canvas_settle: Duration::from_secs(3),
        }
    }
}

#[derive(Debug)]
struct Track {
    rect: Rect,
    changed: Instant,
    /// When the current run of changes began (each change less than `settle` after the last).
    motion_since: Instant,
    moves: Vec<Instant>,
    paused_until: Option<Instant>,
}

#[derive(Debug, Default)]
pub struct Arranger {
    policy: ArrangePolicy,
    tracks: HashMap<u64, Track>,
    /// Last canvas seen, and when it changed (`None`: the first one, settled from the start).
    canvas: Option<(Size, Option<Instant>)>,
}

impl Arranger {
    pub fn new(policy: ArrangePolicy) -> Self {
        Self {
            policy,
            tracks: HashMap::new(),
            canvas: None,
        }
    }

    /// Moves to make now. The caller applies them; the resulting rect changes come back through
    /// later calls like any other change.
    pub fn plan(&mut self, canvas: Size, windows: &[Window], now: Instant) -> Vec<(u64, Rect)> {
        let p = self.policy;
        for w in windows {
            let t = self.tracks.entry(w.id).or_insert(Track {
                rect: w.rect,
                changed: now,
                motion_since: now,
                moves: Vec::new(),
                paused_until: None,
            });
            if t.rect != w.rect {
                if now.duration_since(t.changed) >= p.settle {
                    t.motion_since = now;
                }
                t.rect = w.rect;
                t.changed = now;
            }
            t.moves.retain(|m| now.duration_since(*m) < p.fight_window);
            if t.paused_until.is_some_and(|u| now >= u) {
                t.paused_until = None;
            }
        }
        let ids: HashSet<u64> = windows.iter().map(|w| w.id).collect();
        self.tracks.retain(|id, _| ids.contains(id));

        match self.canvas {
            Some((c, _)) if c != canvas => self.canvas = Some((canvas, Some(now))),
            None => self.canvas = Some((canvas, None)),
            _ => {}
        }
        if let Some((_, Some(since))) = self.canvas {
            if now.duration_since(since) < p.canvas_settle {
                return Vec::new();
            }
        }

        let in_motion = |t: &Track| now.duration_since(t.changed) < p.settle;
        let restless =
            |t: &Track| in_motion(t) && now.duration_since(t.motion_since) > p.max_motion;
        // Fought us, or never stops moving: keeps its spot, the others avoid it.
        let fixed = |t: &Track| t.paused_until.is_some() || restless(t);

        // Something still in motion (user drag, our own move not settled or ignored): moving its
        // neighbours now would chase it, so wait.
        let moving = windows.iter().filter(|w| packs(w)).any(|w| {
            let t = &self.tracks[&w.id];
            !fixed(t)
                && (in_motion(t)
                    || t.moves
                        .last()
                        .is_some_and(|m| now.duration_since(*m) < p.min_interval))
        });
        if moving {
            return Vec::new();
        }
        let mut pinned: HashSet<u64> = windows
            .iter()
            .filter(|w| fixed(&self.tracks[&w.id]))
            .map(|w| w.id)
            .collect();
        // Windows that have been stable longest keep their spot; newcomers and movers yield.
        let mut ordered = windows.to_vec();
        ordered.sort_by_key(|w| self.tracks[&w.id].changed);

        // Pin windows that used up their moves and re-plan until none does, so owned windows of a
        // fighter stay put and the moves we count are the ones we actually make.
        let moves = loop {
            let moves = layout(canvas, &ordered, &pinned);
            let mut stopped = false;
            for w in windows.iter().filter(|w| packs(w)) {
                let t = self.tracks.get_mut(&w.id).expect("tracked above");
                if t.moves.len() >= p.max_moves && moves.iter().any(|m| m.0 == w.id) {
                    t.paused_until = Some(now + p.pause);
                    pinned.insert(w.id);
                    stopped = true;
                    hlog!(
                        "layout: {} {:?} keeps moving back; leaving it alone for {:?}",
                        w.process,
                        w.title,
                        p.pause
                    );
                }
            }
            if !stopped {
                break moves;
            }
        };
        // Owned windows only ride along with their owner, so only packed windows are counted.
        for w in windows.iter().filter(|w| packs(w)) {
            if moves.iter().any(|m| m.0 == w.id) {
                self.tracks
                    .get_mut(&w.id)
                    .expect("tracked above")
                    .moves
                    .push(now);
            }
        }
        moves
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::layout::overlaps;
    use mosaic_proto::WindowKind;

    const CANVAS: Size = Size {
        width: 1000,
        height: 800,
    };
    const MS: Duration = Duration::from_millis(1);

    fn win(id: u64, x: i32, y: i32) -> Window {
        Window {
            id,
            pid: 1,
            process: "app.exe".into(),
            title: format!("w{id}"),
            rect: Rect {
                x,
                y,
                width: 300,
                height: 300,
            },
            kind: WindowKind::Normal,
            owner: None,
        }
    }

    fn apply(ws: &mut [Window], moves: &[(u64, Rect)]) {
        for (id, r) in moves {
            ws.iter_mut().find(|w| w.id == *id).unwrap().rect = *r;
        }
    }

    #[test]
    fn waits_for_the_settle_time_then_separates_overlapping_windows() {
        let mut a = Arranger::new(ArrangePolicy::default());
        let t0 = Instant::now();
        let mut ws = vec![win(1, 0, 0), win(2, 100, 100)];
        assert!(
            a.plan(CANVAS, &ws, t0).is_empty(),
            "just seen = still settling"
        );
        let moves = a.plan(CANVAS, &ws, t0 + MS * 600);
        assert_eq!(moves.len(), 1);
        apply(&mut ws, &moves);
        assert!(!overlaps(ws[0].rect, ws[1].rect));
    }

    #[test]
    fn no_moves_until_a_changed_canvas_settles() {
        let p = ArrangePolicy::default();
        let mut a = Arranger::new(p);
        let t0 = Instant::now();
        let ws = vec![win(1, 0, 0), win(2, 100, 100)];
        a.plan(CANVAS, &ws, t0);
        let wide = Size {
            width: 3000,
            height: 800,
        };
        let t1 = t0 + MS * 600;
        assert!(a.plan(wide, &ws, t1).is_empty(), "canvas just changed");
        assert!(
            a.plan(CANVAS, &ws, t1 + MS * 500).is_empty(),
            "changed again"
        );
        let t2 = t1 + MS * 500 + p.canvas_settle;
        assert_eq!(a.plan(CANVAS, &ws, t2).len(), 1, "settled: layout resumes");
    }

    #[test]
    fn no_moves_while_any_window_is_being_dragged() {
        let mut a = Arranger::new(ArrangePolicy::default());
        let t0 = Instant::now();
        let mut ws = vec![win(1, 0, 0), win(2, 400, 0), win(3, 0, 400)];
        a.plan(CANVAS, &ws, t0);
        assert!(
            a.plan(CANVAS, &ws, t0 + MS * 600).is_empty(),
            "nothing overlaps"
        );
        // Window 2 is dragged onto window 1, in steps.
        for (i, x) in [300, 200, 100].into_iter().enumerate() {
            ws[1].rect.x = x;
            let t = t0 + MS * (700 + 100 * i as u64) as u32;
            assert!(
                a.plan(CANVAS, &ws, t).is_empty(),
                "moved during drag at x={x}"
            );
        }
        // Once it settles, the dragged (newest) window yields, not the one it landed on.
        let moves = a.plan(CANVAS, &ws, t0 + MS * 1500);
        assert_eq!(moves.iter().map(|m| m.0).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn new_window_yields_even_if_listed_first() {
        let mut a = Arranger::new(ArrangePolicy::default());
        let t0 = Instant::now();
        a.plan(CANVAS, &[win(1, 0, 0)], t0);
        let ws = [win(2, 50, 50), win(1, 0, 0)];
        a.plan(CANVAS, &ws, t0 + MS * 600);
        let moves = a.plan(CANVAS, &ws, t0 + MS * 1200);
        assert_eq!(moves.iter().map(|m| m.0).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn a_window_is_moved_at_most_once_per_min_interval() {
        let mut a = Arranger::new(ArrangePolicy::default());
        let t0 = Instant::now();
        let ws = [win(1, 0, 0), win(2, 100, 100)];
        a.plan(CANVAS, &ws, t0);
        assert_eq!(a.plan(CANVAS, &ws, t0 + MS * 600).len(), 1);
        // The app ignored the move (rect unchanged): don't hammer it.
        assert!(a.plan(CANVAS, &ws, t0 + MS * 1000).is_empty());
        assert_eq!(a.plan(CANVAS, &ws, t0 + MS * 2700).len(), 1);
    }

    #[test]
    fn an_app_that_keeps_moving_back_is_left_alone_for_a_while() {
        let p = ArrangePolicy::default();
        let mut a = Arranger::new(p);
        let t0 = Instant::now();
        // Window 2 (newest) overlaps window 1; its app always jumps back to where it wants to be.
        let home = win(2, 100, 100).rect;
        let mut ws = vec![win(1, 0, 0), win(2, 100, 100)];
        let mut t = t0;
        a.plan(CANVAS, &ws, t);
        let mut moved_2 = 0;
        for _ in 0..10 {
            t += p.min_interval + p.settle;
            let moves = a.plan(CANVAS, &ws, t);
            moved_2 += moves.iter().filter(|m| m.0 == 2).count();
            apply(&mut ws, &moves);
            a.plan(CANVAS, &ws, t + MS * 50); // our move lands…
            ws[1].rect = home; // …then the app moves itself back
        }
        assert_eq!(moved_2, p.max_moves);
        // Window 1 made room for the app that insisted, and they no longer overlap.
        assert_eq!(ws[1].rect, home);
        assert!(!overlaps(ws[0].rect, ws[1].rect));
        // Only moves actually made are counted: the refused 4th one isn't, window 1's is.
        assert_eq!(a.tracks[&2].moves.len(), p.max_moves);
        assert_eq!(a.tracks[&1].moves.len(), 1);
    }

    #[test]
    fn a_window_that_never_stops_moving_does_not_block_the_others() {
        let p = ArrangePolicy::default();
        let mut a = Arranger::new(p);
        let t0 = Instant::now();
        // 1 and 2 overlap; 3 (far away) animates every 100 ms, forever.
        let mut ws = vec![win(1, 0, 0), win(2, 100, 100), win(3, 600, 400)];
        let mut moves = Vec::new();
        let mut t = t0;
        while moves.is_empty() && t < t0 + 3 * p.max_motion {
            t += MS * 100;
            ws[2].rect.y = if ws[2].rect.y == 400 { 401 } else { 400 };
            moves = a.plan(CANVAS, &ws, t);
        }
        assert!(
            t > t0 + p.max_motion,
            "moved while the animation was still young"
        );
        assert!(
            t < t0 + p.max_motion + p.settle,
            "waited too long: {:?}",
            t - t0
        );
        assert_eq!(moves.iter().map(|m| m.0).collect::<Vec<_>>(), [2]);
    }

    #[test]
    fn owned_dialog_moves_with_its_owner() {
        let mut a = Arranger::new(ArrangePolicy::default());
        let t0 = Instant::now();
        let mut dialog = win(3, 150, 150);
        dialog.kind = WindowKind::Dialog;
        dialog.owner = Some(2);
        let ws = [win(1, 0, 0), win(2, 100, 100), dialog];
        a.plan(CANVAS, &ws, t0);
        let moves: HashMap<u64, Rect> = a.plan(CANVAS, &ws, t0 + MS * 600).into_iter().collect();
        let (dx, dy) = (moves[&2].x - 100, moves[&2].y - 100);
        assert_eq!((moves[&3].x, moves[&3].y), (150 + dx, 150 + dy));
    }
}
