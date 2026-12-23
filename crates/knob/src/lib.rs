//! Headless hardware volume knob for X Air mixers: a rotary encoder (with push switch) controls
//! one fader or send. Design: docs/KNOB.md.
//!
//! The logic is hardware-free and tested on any OS: [`quad`] decodes the encoder, [`button`]
//! tells presses from long presses, [`knob`] turns inputs into mixer writes, and [`engine`] runs
//! them against a live [`xair_core::Mixer`]. [`sim`] feeds inputs from the terminal for development.

pub mod button;
pub mod config;
pub mod engine;
pub mod knob;
pub mod quad;
pub mod sim;
