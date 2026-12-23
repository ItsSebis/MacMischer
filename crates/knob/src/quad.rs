//! Quadrature decoder: turns the encoder's A/B levels into whole detents.
//!
//! Each new (A, B) reading is looked up in a Gray-code transition table: a valid step counts ±1,
//! anything else (no change, or both lines flipping at once, as contact bounce does) counts 0.
//! Bounce that goes back and forth cancels itself, so no time-based debounce is needed.

/// Transition table indexed by `prev << 2 | cur`, where a state is `A << 1 | B`.
const STEP: [i8; 16] = [0, -1, 1, 0, 1, 0, 0, -1, -1, 0, 0, 1, 0, 1, -1, 0];

#[derive(Debug, Clone)]
pub struct Decoder {
    prev: u8,
    acc: i8,
    per_detent: i8,
    reverse: bool,
}

impl Decoder {
    /// `per_detent`: valid transitions per click (4 on most EC11 parts, 2 on some; clamped to 1..=4).
    /// `start`: the (A, B) levels when decoding starts.
    pub fn new(per_detent: u8, reverse: bool, start: (bool, bool)) -> Decoder {
        Decoder { prev: state(start), acc: 0, per_detent: per_detent.clamp(1, 4) as i8, reverse }
    }

    /// Feed the current levels; returns +1 / -1 when a whole detent completed.
    pub fn feed(&mut self, a: bool, b: bool) -> Option<i32> {
        let cur = state((a, b));
        self.acc += STEP[usize::from(self.prev << 2 | cur)];
        self.prev = cur;
        let dir = if self.acc >= self.per_detent {
            1
        } else if self.acc <= -self.per_detent {
            -1
        } else {
            return None;
        };
        self.acc = 0;
        Some(if self.reverse { -dir } else { dir })
    }
}

fn state((a, b): (bool, bool)) -> u8 {
    (u8::from(a) << 1) | u8::from(b)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// One clockwise detent from rest (both high with pull-ups): 11 → 01 → 00 → 10 → 11.
    const CW: [(bool, bool); 4] = [(false, true), (false, false), (true, false), (true, true)];

    fn run(d: &mut Decoder, seq: &[(bool, bool)]) -> Vec<i32> {
        seq.iter().filter_map(|&(a, b)| d.feed(a, b)).collect()
    }

    fn ccw() -> Vec<(bool, bool)> {
        // The same states walked backwards from rest.
        let mut v: Vec<_> = CW[..3].iter().rev().copied().collect();
        v.push((true, true));
        v
    }

    #[test]
    fn one_detent_each_way() {
        let mut d = Decoder::new(4, false, (true, true));
        assert_eq!(run(&mut d, &CW), [1]);
        assert_eq!(run(&mut d, &ccw()), [-1]);
    }

    #[test]
    fn several_detents_in_a_row() {
        let mut d = Decoder::new(4, false, (true, true));
        let seq: Vec<_> = CW.iter().cycle().take(12).copied().collect();
        assert_eq!(run(&mut d, &seq), [1, 1, 1]);
    }

    #[test]
    fn bounce_does_not_count() {
        let mut d = Decoder::new(4, false, (true, true));
        // Chatter on the first edge, then a clean detent.
        let seq = [(false, true), (true, true), (false, true), (true, true), (false, true), (false, false), (true, false), (true, true)];
        assert_eq!(run(&mut d, &seq), [1]);
        // Both lines flipping at once is invalid and ignored.
        let mut d = Decoder::new(4, false, (true, true));
        assert_eq!(run(&mut d, &[(false, false), (true, true), (false, false), (true, true)]), Vec::<i32>::new());
    }

    #[test]
    fn half_turn_and_back_is_nothing() {
        let mut d = Decoder::new(4, false, (true, true));
        assert_eq!(run(&mut d, &[(false, true), (false, false), (false, true), (true, true)]), Vec::<i32>::new());
    }

    #[test]
    fn two_transitions_per_detent_and_reverse() {
        let mut d = Decoder::new(2, true, (true, true));
        assert_eq!(run(&mut d, &CW), [-1, -1]);
    }
}
