//! `appa-demo`: the chat-playground service behind openappa.com.

// See the same limit in `appa-runtime/src/lib.rs`: a turn here spawns the gating path.
#![recursion_limit = "256"]

pub mod api;
pub mod approvals;
pub mod catalogue;
pub mod derive;
pub mod events;
pub mod lint;
pub mod params;
pub mod session;
pub mod shim;
pub mod systems;
pub mod world;
