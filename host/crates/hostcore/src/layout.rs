//! Canvas layout: where top-level windows should sit so none overlap (ADR-0005). Pure geometry.

use mosaic_proto::{Rect, Size, Window, WindowKind};
use std::collections::{HashMap, HashSet};

/// New rects for the windows that must move, in the order of `windows`.
///
/// Top-level windows (no owner, not popups) in `pinned` never move and are placed first. The rest
/// are placed in slice order: one that lies inside the canvas without overlapping an already-placed
/// window stays put; any other goes to the first free spot (topmost, then leftmost; y grows
/// down). A window with no free spot stays where it is.
/// Owned windows move by the same offset as their root owner, clamped to the canvas.
/// Unowned popups (tooltips, toasts) are left alone and are not obstacles.
pub fn layout(canvas: Size, windows: &[Window], pinned: &HashSet<u64>) -> Vec<(u64, Rect)> {
    let (fixed, free): (Vec<&Window>, Vec<&Window>) = windows
        .iter()
        .filter(|w| packs(w))
        .partition(|w| pinned.contains(&w.id));
    let mut placed: Vec<Rect> = fixed.iter().map(|w| w.rect).collect();
    let mut offset: HashMap<u64, (i32, i32)> = fixed.iter().map(|w| (w.id, (0, 0))).collect();

    for w in free {
        let r = w.rect;
        let target = if inside(canvas, r) && !placed.iter().any(|p| overlaps(*p, r)) {
            r
        } else {
            free_spot(canvas, &placed, r.width, r.height).unwrap_or(r)
        };
        placed.push(target);
        offset.insert(w.id, (target.x - r.x, target.y - r.y));
    }

    let by_id: HashMap<u64, &Window> = windows.iter().map(|w| (w.id, w)).collect();
    windows
        .iter()
        .filter_map(|w| {
            let (dx, dy) = if packs(w) {
                offset[&w.id]
            } else {
                *offset.get(&root_owner(w, &by_id)?)?
            };
            if (dx, dy) == (0, 0) {
                return None;
            }
            let mut r = w.rect;
            r.x = clamp(r.x + dx, canvas.width, r.width);
            r.y = clamp(r.y + dy, canvas.height, r.height);
            (r != w.rect).then_some((w.id, r))
        })
        .collect()
}

/// Windows the packer places; everything else rides along with its owner or is left alone.
pub fn packs(w: &Window) -> bool {
    w.owner.is_none() && w.kind != WindowKind::Popup
}

fn root_owner(w: &Window, by_id: &HashMap<u64, &Window>) -> Option<u64> {
    let mut id = w.owner?;
    // Owner chains are short (popup → dialog → app); the bound guards against cycles.
    for _ in 0..16 {
        match by_id.get(&id).and_then(|o| o.owner) {
            Some(next) => id = next,
            None => return Some(id),
        }
    }
    None
}

fn free_spot(canvas: Size, placed: &[Rect], width: u32, height: u32) -> Option<Rect> {
    let mut candidates = vec![(0, 0)];
    for p in placed {
        let (right, bottom) = (p.x + p.width as i32, p.y + p.height as i32);
        candidates.extend([(right, p.y), (p.x, bottom), (0, bottom), (right, 0)]);
    }
    candidates.sort_by_key(|&(x, y)| (y, x));
    candidates
        .into_iter()
        .map(|(x, y)| Rect {
            x,
            y,
            width,
            height,
        })
        .find(|r| inside(canvas, *r) && !placed.iter().any(|p| overlaps(*p, *r)))
}

fn inside(canvas: Size, r: Rect) -> bool {
    r.x >= 0
        && r.y >= 0
        && r.x as i64 + r.width as i64 <= canvas.width as i64
        && r.y as i64 + r.height as i64 <= canvas.height as i64
}

/// Touching edges don't count as overlap.
pub fn overlaps(a: Rect, b: Rect) -> bool {
    a.x < b.x + b.width as i32
        && b.x < a.x + a.width as i32
        && a.y < b.y + b.height as i32
        && b.y < a.y + a.height as i32
}

fn clamp(pos: i32, canvas: u32, len: u32) -> i32 {
    pos.min(canvas as i32 - len as i32).max(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CANVAS: Size = Size {
        width: 1000,
        height: 800,
    };

    fn win(id: u64, x: i32, y: i32, w: u32, h: u32) -> Window {
        Window {
            id,
            pid: 1,
            process: "app.exe".into(),
            title: String::new(),
            rect: Rect {
                x,
                y,
                width: w,
                height: h,
            },
            kind: WindowKind::Normal,
            owner: None,
        }
    }

    fn owned(id: u64, owner: u64, kind: WindowKind, x: i32, y: i32) -> Window {
        Window {
            kind,
            owner: Some(owner),
            ..win(id, x, y, 100, 100)
        }
    }

    /// Final rects after applying `layout`.
    fn apply(windows: &[Window]) -> Vec<Window> {
        let moves: HashMap<u64, Rect> = layout(CANVAS, windows, &HashSet::new())
            .into_iter()
            .collect();
        windows
            .iter()
            .map(|w| Window {
                rect: moves.get(&w.id).copied().unwrap_or(w.rect),
                ..w.clone()
            })
            .collect()
    }

    fn assert_no_overlap(windows: &[Window]) {
        let top: Vec<&Window> = windows.iter().filter(|w| packs(w)).collect();
        for (i, a) in top.iter().enumerate() {
            assert!(
                inside(CANVAS, a.rect),
                "{} outside canvas: {:?}",
                a.id,
                a.rect
            );
            for b in &top[i + 1..] {
                assert!(!overlaps(a.rect, b.rect), "{} overlaps {}", a.id, b.id);
            }
        }
    }

    #[test]
    fn non_overlapping_windows_stay_put() {
        let ws = [win(1, 0, 0, 300, 300), win(2, 400, 0, 300, 300)];
        assert!(layout(CANVAS, &ws, &HashSet::new()).is_empty());
    }

    #[test]
    fn overlapping_window_moves_to_a_free_spot_and_the_first_one_stays() {
        let ws = [win(1, 0, 0, 300, 300), win(2, 100, 100, 300, 300)];
        let moves = layout(CANVAS, &ws, &HashSet::new());
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].0, 2);
        assert_eq!((moves[0].1.x, moves[0].1.y), (300, 0));
        assert_no_overlap(&apply(&ws));
    }

    #[test]
    fn many_stacked_windows_end_up_disjoint() {
        let ws: Vec<Window> = (1..=8).map(|i| win(i, 50, 50, 240, 180)).collect();
        assert_no_overlap(&apply(&ws));
    }

    #[test]
    fn window_partly_off_canvas_is_brought_inside() {
        let ws = [win(1, -50, 700, 200, 200)];
        assert_no_overlap(&apply(&ws));
    }

    #[test]
    fn window_with_no_free_spot_stays_where_it_is() {
        let ws = [win(1, 0, 0, 1000, 800), win(2, 10, 10, 200, 200)];
        assert!(layout(CANVAS, &ws, &HashSet::new()).is_empty());
        let huge = [win(3, 0, 0, 2000, 2000)];
        assert!(layout(CANVAS, &huge, &HashSet::new()).is_empty());
    }

    #[test]
    fn owned_windows_follow_their_root_owner() {
        let ws = [
            win(1, 0, 0, 400, 400),
            win(2, 50, 50, 400, 400),
            owned(3, 2, WindowKind::Dialog, 100, 100),
            owned(4, 3, WindowKind::Popup, 150, 150),
        ];
        let after = apply(&ws);
        let (dx, dy) = (after[1].rect.x - 50, after[1].rect.y - 50);
        assert_ne!((dx, dy), (0, 0));
        assert_eq!((after[2].rect.x, after[2].rect.y), (100 + dx, 100 + dy));
        assert_eq!((after[3].rect.x, after[3].rect.y), (150 + dx, 150 + dy));
    }

    #[test]
    fn owned_window_is_clamped_to_the_canvas() {
        let ws = [
            win(1, 0, 0, 900, 400),
            win(2, 0, 100, 900, 300),
            owned(3, 2, WindowKind::Dialog, 850, 150),
        ];
        let after = apply(&ws);
        assert!(inside(CANVAS, after[2].rect), "{:?}", after[2].rect);
    }

    #[test]
    fn unowned_popups_are_ignored() {
        let mut tip = win(2, 10, 10, 100, 30);
        tip.kind = WindowKind::Popup;
        assert!(layout(CANVAS, &[win(1, 0, 0, 300, 300), tip], &HashSet::new()).is_empty());
    }

    #[test]
    fn pinned_window_keeps_its_spot_and_others_avoid_it() {
        let ws = [win(1, 0, 0, 300, 300), win(2, 100, 100, 300, 300)];
        let moves = layout(CANVAS, &ws, &HashSet::from([2]));
        assert_eq!(moves.len(), 1);
        assert_eq!(moves[0].0, 1);
        assert!(!overlaps(moves[0].1, ws[1].rect));
    }

    #[test]
    fn owner_cycle_does_not_hang() {
        let ws = [
            owned(1, 2, WindowKind::Dialog, 0, 0),
            owned(2, 1, WindowKind::Dialog, 0, 0),
        ];
        assert!(layout(CANVAS, &ws, &HashSet::new()).is_empty());
    }
}
