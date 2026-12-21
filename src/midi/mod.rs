//! MIDI: messages, CC links, the input router, the clock in and the output device.

pub mod clock;
pub mod device;
pub mod links;
pub mod message;
pub mod output;
pub mod route;

pub use links::CcLink;
pub use message::MidiMsg;
pub use route::{Learn, Out, Router};

#[cfg(test)]
mod tests;
