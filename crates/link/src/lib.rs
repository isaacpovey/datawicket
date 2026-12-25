mod code;
mod error;
mod identity;
mod places;
mod platform {
    pub mod macos;
}
mod script;
mod server;
mod socket;
mod stream;

pub use error::{IdentityError, LinkError};
#[cfg(debug_assertions)]
pub use identity::TrustedBridge;
pub use identity::{BRIDGE_NAME, friendly_name};
#[cfg(debug_assertions)]
pub use server::DevelopmentLink;
pub use server::{AgentConnection, LinkServer, NewConnection};
pub use socket::connect_to_app;
pub use stream::AgentStream;
