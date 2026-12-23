//! Push switch: a debounced press/release pair becomes a press or a long press (on release).

use crate::knob::{Input, LONG_PRESS};
use std::time::Instant;

#[derive(Debug, Default)]
pub struct Button {
    down_at: Option<Instant>,
}

impl Button {
    /// Feed a debounced level change (`true` = pressed); returns the input on release.
    pub fn edge(&mut self, pressed: bool, now: Instant) -> Option<Input> {
        if pressed {
            self.down_at.get_or_insert(now);
            return None;
        }
        let held = now.saturating_duration_since(self.down_at.take()?);
        Some(if held >= LONG_PRESS { Input::LongPress } else { Input::Press })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::time::Duration;

    #[test]
    fn short_and_long() {
        let mut b = Button::default();
        let t = Instant::now();
        assert_eq!(b.edge(true, t), None);
        assert_eq!(b.edge(false, t + Duration::from_millis(200)), Some(Input::Press));
        b.edge(true, t + Duration::from_secs(2));
        b.edge(true, t + Duration::from_millis(2500)); // repeated "pressed" keeps the first time
        assert_eq!(b.edge(false, t + Duration::from_millis(3100)), Some(Input::LongPress));
    }

    #[test]
    fn release_without_press_is_ignored() {
        assert_eq!(Button::default().edge(false, Instant::now()), None);
    }
}
