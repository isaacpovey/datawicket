//! Everything that runs in the background, for the UI and for agents. Knows nothing about GPUI.

mod connections;

pub use connections::{
    Clock, ConnectionError, ConnectionSetup, ConnectionState, ConnectionTest, Connections,
    ConsoleGate, EngineRegistry, OpenEdit, Owner, PassedStep, SessionKey, Step, SystemClock,
};
