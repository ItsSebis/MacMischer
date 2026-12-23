//! `xair-knob.toml`: which mixer, which level, step size and limits, and (for the Pi) which pins.

use serde::{Deserialize, Deserializer};
use std::net::SocketAddr;
use xair_proto::{Param, SendTo, StripId, MIXER_PORT};

/// What the knob controls.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Target {
    /// A strip's own fader: `"5"`, `"B3"`, `"LR"` (the console's short names).
    Fader(StripId),
    /// An input's send to a bus or FX send: `"5 > B1"`, `"AUX > S2"`.
    Send(StripId, SendTo),
}

impl Target {
    pub fn parse(s: &str) -> Result<Target, String> {
        let strip = |t: &str| StripId::from_short(t).ok_or_else(|| format!("unknown strip \"{}\"", t.trim()));
        match s.split_once('>') {
            None => Ok(Target::Fader(strip(s)?)),
            Some((from, to)) => {
                let from = strip(from)?;
                let to = match strip(to)? {
                    StripId::Bus(n) => SendTo::Bus(n),
                    StripId::FxSend(n) => SendTo::Fx(n),
                    other => return Err(format!("{} is not a send destination (use B1–B6 or S1–S4)", other.short())),
                };
                if !from.has_sends() {
                    return Err(format!("{} has no sends", from.short()));
                }
                Ok(Target::Send(from, to))
            }
        }
    }

    pub fn level_param(self) -> Param {
        match self {
            Target::Fader(s) => Param::Fader(s),
            Target::Send(s, t) => Param::SendLevel(s, t),
        }
    }

    /// Parameters to keep fresh by querying (mute only for a fader target).
    pub fn watched(self) -> Vec<Param> {
        match self {
            Target::Fader(s) => vec![Param::Fader(s), Param::On(s)],
            Target::Send(..) => vec![self.level_param()],
        }
    }
}

impl std::fmt::Display for Target {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Target::Fader(s) => write!(f, "{s}"),
            Target::Send(s, t) => write!(f, "{s} → {}", t.strip()),
        }
    }
}

fn target<'de, D: Deserializer<'de>>(d: D) -> Result<Target, D::Error> {
    Target::parse(&String::deserialize(d)?).map_err(serde::de::Error::custom)
}

/// BCM GPIO numbers (used by the Pi build).
#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Pins {
    pub a: u8,
    pub b: u8,
    pub push: u8,
    pub led: Option<u8>,
}

impl Default for Pins {
    fn default() -> Pins {
        Pins { a: 17, b: 27, push: 22, led: Some(23) }
    }
}

#[derive(Debug, Clone, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Config {
    /// Mixer name to discover (e.g. "SEBIS-XR18"); ignored when `ip` is set.
    #[serde(default)]
    pub mixer: Option<String>,
    /// Fixed address ("10.5.5.48" or "10.5.5.48:10024").
    #[serde(default)]
    pub ip: Option<String>,
    #[serde(deserialize_with = "target")]
    pub target: Target,
    #[serde(default = "d_step")]
    pub step_db: f32,
    /// One click below this is off.
    #[serde(default = "d_floor")]
    pub floor_db: f32,
    /// Cap: turning never goes above this.
    #[serde(default = "d_max")]
    pub max_db: f32,
    /// Long press goes here (never above the cap).
    #[serde(default = "d_home")]
    pub home_db: f32,
    #[serde(default = "d_tpd")]
    pub transitions_per_detent: u8,
    #[serde(default)]
    pub reverse: bool,
    #[serde(default)]
    pub pins: Pins,
}

fn d_step() -> f32 {
    1.0
}
fn d_floor() -> f32 {
    -40.0
}
fn d_max() -> f32 {
    0.0
}
fn d_home() -> f32 {
    -15.0
}
fn d_tpd() -> u8 {
    4
}

impl Config {
    pub fn parse(text: &str) -> Result<Config, String> {
        let c: Config = toml::from_str(text).map_err(|e| e.to_string())?;
        c.check()?;
        Ok(c)
    }

    fn check(&self) -> Result<(), String> {
        if self.mixer.is_none() && self.ip.is_none() {
            return Err("set either mixer = \"<name>\" or ip = \"<address>\"".into());
        }
        if let Some(ip) = &self.ip {
            parse_addr(ip).ok_or_else(|| format!("ip \"{ip}\" is not an address"))?;
        }
        if !(0.1..=6.0).contains(&self.step_db) {
            return Err("step_db must be between 0.1 and 6".into());
        }
        if !(-90.0..=10.0).contains(&self.max_db) || !(-90.0..=10.0).contains(&self.floor_db) {
            return Err("floor_db and max_db must be between -90 and +10".into());
        }
        if self.floor_db >= self.max_db {
            return Err("floor_db must be below max_db".into());
        }
        if !(1..=4).contains(&self.transitions_per_detent) {
            return Err("transitions_per_detent must be 1 to 4".into());
        }
        Ok(())
    }

    /// The fixed mixer address, if configured.
    pub fn addr(&self) -> Option<SocketAddr> {
        self.ip.as_deref().and_then(parse_addr)
    }

    /// A valid config for tests and `--mock` runs.
    pub fn example() -> Config {
        Config::parse(EXAMPLE).expect("example config parses")
    }
}

/// "10.5.5.48" or "10.5.5.48:10024".
pub fn parse_addr(s: &str) -> Option<SocketAddr> {
    let s = s.trim();
    s.parse::<SocketAddr>().ok().or_else(|| s.parse().ok().map(|ip| SocketAddr::new(ip, MIXER_PORT)))
}

/// Shipped as the starting point for `/etc/xair-knob.toml`.
pub const EXAMPLE: &str = r#"# xair-knob: one rotary encoder controls one level on an X Air mixer.
mixer = "MOCK-XR18"       # name to discover; or ip = "10.5.5.48"
target = "B3"             # console names: "5", "B3", "LR"; a send: "5 > B1"
step_db = 1.0
floor_db = -40.0          # one click below this = off
max_db = 0.0              # cap
home_db = -15.0           # long press
transitions_per_detent = 4
reverse = false

[pins]                    # BCM numbers (Raspberry Pi build)
a = 17
b = 27
push = 22
led = 23
"#;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn targets() {
        assert_eq!(Target::parse("B3"), Ok(Target::Fader(StripId::Bus(3))));
        assert_eq!(Target::parse("lr"), Ok(Target::Fader(StripId::Main)));
        assert_eq!(Target::parse(" 5 > b1 "), Ok(Target::Send(StripId::Ch(5), SendTo::Bus(1))));
        assert_eq!(Target::parse("AUX > S2"), Ok(Target::Send(StripId::AuxIn, SendTo::Fx(2))));
        assert!(Target::parse("B7").unwrap_err().contains("unknown strip"));
        assert!(Target::parse("5 > LR").unwrap_err().contains("not a send destination"));
        assert!(Target::parse("B1 > B2").unwrap_err().contains("no sends"));
    }

    #[test]
    fn example_parses_with_defaults_and_pins() {
        let c = Config::example();
        assert_eq!(c.target, Target::Fader(StripId::Bus(3)));
        assert_eq!(c.pins, Pins::default());
        let minimal = Config::parse("ip = \"10.5.5.48\"\ntarget = \"7\"\n").unwrap();
        assert_eq!((minimal.step_db, minimal.floor_db, minimal.max_db, minimal.home_db), (1.0, -40.0, 0.0, -15.0));
        assert_eq!(minimal.addr(), Some("10.5.5.48:10024".parse().unwrap()));
    }

    #[test]
    fn rejects_bad_configs() {
        assert!(Config::parse("target = \"1\"\n").unwrap_err().contains("mixer"));
        assert!(Config::parse("ip = \"x\"\ntarget = \"1\"\n").unwrap_err().contains("not an address"));
        assert!(Config::parse("ip = \"1.2.3.4\"\ntarget = \"1\"\nfloor_db = 0.0\nmax_db = -10.0\n").is_err());
        assert!(Config::parse("ip = \"1.2.3.4\"\ntarget = \"1\"\nstep = 2.0\n").unwrap_err().contains("unknown field"));
    }
}
