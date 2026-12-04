//! Timeline model: contiguous segments covering the whole clip, each kept or dropped.
pub const MIN_LEN: f64 = 0.1;

#[derive(Clone, Debug, PartialEq)]
pub struct Segment {
    pub start: f64,
    pub end: f64,
    pub enabled: bool,
}

pub struct Timeline {
    pub segments: Vec<Segment>,
    undo: Vec<Vec<Segment>>,
    redo: Vec<Vec<Segment>>,
}

impl Timeline {
    pub fn new(duration: f64) -> Self {
        Self {
            segments: vec![Segment { start: 0., end: duration, enabled: true }],
            undo: vec![],
            redo: vec![],
        }
    }

    pub fn index_at(&self, t: f64) -> Option<usize> {
        let last = self.segments.len().checked_sub(1)?;
        self.segments
            .iter()
            .enumerate()
            .position(|(i, s)| t >= s.start && (t < s.end || (i == last && t <= s.end)))
    }

    fn enabled_count(&self) -> usize {
        self.segments.iter().filter(|s| s.enabled).count()
    }

    /// Call before a change (or when a drag starts) so it can be undone.
    pub fn checkpoint(&mut self) {
        self.undo.push(self.segments.clone());
        self.redo.clear();
    }

    /// Forget a checkpoint whose drag changed nothing.
    pub fn discard_noop_checkpoint(&mut self) {
        if self.undo.last() == Some(&self.segments) {
            self.undo.pop();
        }
    }

    pub fn undo(&mut self) -> bool {
        let Some(prev) = self.undo.pop() else { return false };
        self.redo.push(std::mem::replace(&mut self.segments, prev));
        true
    }

    pub fn redo(&mut self) -> bool {
        let Some(next) = self.redo.pop() else { return false };
        self.undo.push(std::mem::replace(&mut self.segments, next));
        true
    }

    /// How many changes can be undone.
    pub fn depth(&self) -> usize {
        self.undo.len()
    }

    pub fn can_undo(&self) -> bool {
        !self.undo.is_empty()
    }

    pub fn can_redo(&self) -> bool {
        !self.redo.is_empty()
    }

    /// Make the start (or end) of what is kept draggable: the border to drag. Splits at `t` when
    /// nothing is dropped there yet. Leaves no checkpoint of its own.
    pub fn trim(&mut self, head: bool, t: f64) -> Option<usize> {
        let n = self.segments.len();
        let k = match head {
            true => self.segments.iter().position(|s| s.enabled)?,
            false => self.segments.iter().rposition(|s| s.enabled)?,
        };
        match head {
            true if k > 0 => return Some(k - 1),
            false if k + 1 < n => return Some(k),
            _ => {}
        }
        let s = self.segments[k].clone();
        if t - s.start < MIN_LEN || s.end - t < MIN_LEN {
            return None;
        }
        self.segments[k].end = t;
        self.segments.insert(k + 1, Segment { start: t, ..s });
        self.segments[if head { k } else { k + 1 }].enabled = false;
        Some(k)
    }

    /// A dropped end pushed back as far as it goes is not dropped any more.
    pub fn close_ends(&mut self) {
        let gone = |s: &Segment| !s.enabled && s.end - s.start <= MIN_LEN + 1e-6;
        if self.segments.len() > 1 && gone(&self.segments[0]) {
            let s = self.segments.remove(0);
            self.segments[0].start = s.start;
        }
        if self.segments.len() > 1 && self.segments.last().is_some_and(gone) {
            let s = self.segments.pop().unwrap();
            self.segments.last_mut().unwrap().end = s.end;
        }
    }

    pub fn cut(&mut self, t: f64) -> bool {
        let before = self.segments.clone();
        let done = self.split(t);
        if done {
            self.undo.push(before);
            self.redo.clear();
        }
        done
    }

    /// `cut` without an undo step of its own.
    fn split(&mut self, t: f64) -> bool {
        let Some(i) = self.index_at(t) else { return false };
        let s = self.segments[i].clone();
        if t - s.start < MIN_LEN || s.end - t < MIN_LEN {
            return false;
        }
        self.segments[i].end = t;
        self.segments.insert(i + 1, Segment { start: t, ..s });
        true
    }

    /// Cuts at all these times, undone in one step. How many cuts were made.
    pub fn cut_all(&mut self, times: &[f64]) -> usize {
        let before = self.segments.clone();
        let n = times.iter().filter(|t| self.split(**t)).count();
        if n > 0 {
            self.undo.push(before);
            self.redo.clear();
        }
        n
    }

    /// Drops these stretches (cut out at their ends), undone in one step. How many parts were dropped;
    /// nothing changes when that would drop everything.
    pub fn drop_all(&mut self, ranges: &[(f64, f64)]) -> usize {
        let before = self.segments.clone();
        for (a, b) in ranges {
            self.split(*a);
            self.split(*b);
        }
        let mut n = 0;
        for s in &mut self.segments {
            let mid = (s.start + s.end) / 2.;
            if s.enabled && ranges.iter().any(|(a, b)| mid > *a && mid < *b) {
                s.enabled = false;
                n += 1;
            }
        }
        if n == 0 || self.enabled_count() == 0 {
            self.segments = before;
            return 0;
        }
        self.undo.push(before);
        self.redo.clear();
        n
    }

    /// Remove a segment; a neighbour absorbs its range.
    pub fn delete(&mut self, i: usize) -> bool {
        if self.segments.len() < 2 || i >= self.segments.len() {
            return false;
        }
        if self.segments[i].enabled && self.enabled_count() == 1 {
            return false;
        }
        self.checkpoint();
        let seg = self.segments.remove(i);
        // `i` is now the right neighbour, `i - 1` the left one.
        let left_ok = i > 0;
        let right_ok = i < self.segments.len();
        let prefer_right = !seg.enabled
            && left_ok
            && right_ok
            && !self.segments[i - 1].enabled
            && self.segments[i].enabled;
        if left_ok && !prefer_right {
            self.segments[i - 1].end = seg.end;
        } else {
            self.segments[i].start = seg.start;
        }
        true
    }

    pub fn toggle(&mut self, i: usize) -> bool {
        if self.segments.len() < 2 || i >= self.segments.len() {
            return false;
        }
        if self.segments[i].enabled && self.enabled_count() == 1 {
            return false;
        }
        self.checkpoint();
        self.segments[i].enabled = !self.segments[i].enabled;
        true
    }

    /// Drag the border between `i` and `i + 1`.
    pub fn move_border(&mut self, i: usize, t: f64) {
        if i + 1 >= self.segments.len() {
            return;
        }
        let min = self.segments[i].start + MIN_LEN;
        let max = self.segments[i + 1].end - MIN_LEN;
        if min > max {
            return;
        }
        let t = t.clamp(min, max);
        self.segments[i].end = t;
        self.segments[i + 1].start = t;
    }

    /// Slide an inner segment, keeping its length; the neighbours stretch.
    pub fn move_segment(&mut self, i: usize, new_start: f64) {
        if i == 0 || i + 1 >= self.segments.len() {
            return;
        }
        let len = self.segments[i].end - self.segments[i].start;
        let min = self.segments[i - 1].start + MIN_LEN;
        let max = self.segments[i + 1].end - MIN_LEN - len;
        if min > max {
            return;
        }
        let start = new_start.clamp(min, max);
        self.segments[i].start = start;
        self.segments[i].end = start + len;
        self.segments[i - 1].end = start;
        self.segments[i + 1].start = start + len;
    }

    /// Kept ranges, with touching neighbours merged.
    pub fn kept(&self) -> Vec<(f64, f64)> {
        let mut out: Vec<(f64, f64)> = vec![];
        for s in self.segments.iter().filter(|s| s.enabled) {
            match out.last_mut() {
                Some(last) if (last.1 - s.start).abs() < 1e-6 => last.1 = s.end,
                _ => out.push((s.start, s.end)),
            }
        }
        out
    }
}

/// What is left to play of the kept ranges from `t` on.
pub fn ahead(keep: &[(f64, f64)], t: f64) -> Vec<(f64, f64)> {
    keep.iter().filter(|k| k.1 - t > 0.02).map(|&(a, b)| (a.max(t), b)).collect()
}

/// The same without its first `d` seconds.
pub fn skip(pieces: &[(f64, f64)], mut d: f64) -> Vec<(f64, f64)> {
    let mut out = vec![];
    for &(a, b) in pieces {
        let from = (a + d).min(b);
        d -= from - a;
        if b - from > 0.02 {
            out.push((from, b));
        }
    }
    out
}

pub fn inside(keep: &[(f64, f64)], t: f64) -> bool {
    keep.iter().any(|&(a, b)| t >= a - 1e-6 && t <= b + 1e-6)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trimming() {
        let mut t = Timeline::new(10.);
        assert_eq!(t.trim(true, 0.02), None);
        t.checkpoint();
        assert_eq!(t.trim(true, 2.), Some(0));
        t.move_border(0, 3.);
        assert_eq!(t.kept(), [(3., 10.)]);
        assert_eq!(t.trim(false, 8.), Some(1));
        assert_eq!(t.kept(), [(3., 8.)]);
        contiguous(&t, 10.);
        // Again: the border that is there.
        assert_eq!((t.trim(true, 5.), t.trim(false, 5.)), (Some(0), Some(1)));
        // Back to the edges.
        t.move_border(0, 0.);
        t.move_border(1, 10.);
        t.close_ends();
        assert_eq!(t.segments, Timeline::new(10.).segments);
        assert!(t.can_undo() && t.undo() && t.can_redo() && !t.can_undo());
    }

    fn contiguous(t: &Timeline, d: f64) {
        assert_eq!(t.segments[0].start, 0.);
        assert_eq!(t.segments.last().unwrap().end, d);
        for w in t.segments.windows(2) {
            assert!((w[0].end - w[1].start).abs() < 1e-9);
        }
    }

    #[test]
    fn what_is_left_to_play() {
        let keep = [(1., 2.), (4., 5.), (8., 9.)];
        assert_eq!(ahead(&keep, 0.), keep);
        assert_eq!(ahead(&keep, 1.5), [(1.5, 2.), (4., 5.), (8., 9.)]);
        assert_eq!(ahead(&keep, 3.), [(4., 5.), (8., 9.)]);
        assert!(ahead(&keep, 9.).is_empty());
        assert_eq!(skip(&ahead(&keep, 1.5), 1.), [(4.5, 5.), (8., 9.)]);
        assert!(skip(&keep, 3.).is_empty());
        assert!(inside(&keep, 4.5) && !inside(&keep, 3.));
    }

    #[test]
    fn cut_toggle_keep() {
        let mut t = Timeline::new(10.);
        assert!(t.cut(3.) && t.cut(6.));
        assert_eq!(t.kept(), vec![(0., 10.)]);
        assert!(t.toggle(1));
        assert_eq!(t.kept(), vec![(0., 3.), (6., 10.)]);
        contiguous(&t, 10.);
    }

    #[test]
    fn never_drops_the_last_kept_segment() {
        let mut t = Timeline::new(10.);
        assert!(!t.toggle(0) && !t.delete(0));
        t.cut(5.);
        assert!(t.toggle(0));
        assert!(!t.toggle(1) && !t.delete(1));
    }

    #[test]
    fn cuts_too_close_are_refused() {
        let mut t = Timeline::new(10.);
        assert!(!t.cut(0.05) && !t.cut(9.95));
        assert_eq!(t.segments.len(), 1);
    }

    #[test]
    fn delete_keeps_coverage() {
        for i in 0..3 {
            let mut t = Timeline::new(9.);
            t.cut(3.);
            t.cut(6.);
            assert!(t.delete(i));
            assert_eq!(t.segments.len(), 2);
            contiguous(&t, 9.);
        }
    }

    #[test]
    fn undo_redo() {
        let mut t = Timeline::new(10.);
        t.cut(5.);
        t.toggle(0);
        assert!(t.undo() && t.segments[0].enabled);
        assert!(t.redo() && !t.segments[0].enabled);
        assert!(t.undo() && t.undo() && !t.undo());
        assert_eq!(t.segments.len(), 1);
    }

    #[test]
    fn drags_are_clamped() {
        let mut t = Timeline::new(10.);
        t.cut(3.);
        t.cut(6.);
        t.move_border(0, 99.);
        assert!((t.segments[0].end - 5.9).abs() < 1e-9);
        t.move_segment(1, -5.);
        assert!((t.segments[1].start - MIN_LEN).abs() < 1e-9);
        contiguous(&t, 10.);
    }

    #[test]
    fn many_at_once() {
        let mut t = Timeline::new(10.);
        assert_eq!(t.cut_all(&[2., 2.05, 5., 11.]), 2);
        assert_eq!(t.segments.len(), 3);
        assert!(t.undo() && t.segments.len() == 1);
        let mut t = Timeline::new(10.);
        assert_eq!(t.drop_all(&[(0., 1.), (4., 6.), (9.5, 10.)]), 3);
        assert_eq!(t.kept(), [(1., 4.), (6., 9.5)]);
        assert!(t.undo() && t.kept() == [(0., 10.)]);
        // Never everything.
        assert_eq!(t.drop_all(&[(0., 10.)]), 0);
        assert_eq!(t.kept(), [(0., 10.)]);
    }
}
