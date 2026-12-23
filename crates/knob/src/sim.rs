//! Development input from the terminal, one line at a time: `+`/`k` = one detent up,
//! `-`/`j` = one down (`+++` = three at once), `p` = press, `h` = long press (hold).

use crate::knob::Input;
use std::io::BufRead;
use std::sync::mpsc::Sender;

/// Inputs on one line; runs of the same direction become one multi-detent turn.
pub fn parse_line(line: &str) -> Vec<Input> {
    let mut out = Vec::new();
    for c in line.chars() {
        let input = match c {
            '+' | 'k' => Input::Turn(1),
            '-' | 'j' => Input::Turn(-1),
            'p' => Input::Press,
            'h' => Input::LongPress,
            _ => continue,
        };
        match (out.last_mut(), input) {
            (Some(Input::Turn(n)), Input::Turn(d)) if n.signum() == d => *n += d,
            _ => out.push(input),
        }
    }
    out
}

/// Read stdin until EOF, sending inputs (the receiver sees a disconnect at EOF).
pub fn spawn(tx: Sender<Input>) {
    std::thread::spawn(move || {
        for line in std::io::stdin().lock().lines() {
            let Ok(line) = line else { break };
            for i in parse_line(&line) {
                if tx.send(i).is_err() {
                    return;
                }
            }
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines() {
        assert_eq!(parse_line("+++"), [Input::Turn(3)]);
        assert_eq!(parse_line("kk-j p h"), [Input::Turn(2), Input::Turn(-2), Input::Press, Input::LongPress]);
        assert_eq!(parse_line("+-+"), [Input::Turn(1), Input::Turn(-1), Input::Turn(1)]);
        assert!(parse_line("hello?").len() == 1, "only the h counts");
    }
}
