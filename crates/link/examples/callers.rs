//! Prints who connects through the bridge. In a debug build, link the bridge to where the app
//! would have it (`ln -s ../datawicket-mcp target/debug/examples/`) and set
//! `DATAWICKET_DEV_LINK_FOLDER` to a private folder, both here and for the agent that starts the
//! bridge. A release build must be signed, and so must the bridge.

use std::{
    io::{self, Write},
    time::Instant,
};

use datawicket_core::agent::{AgentIdentity, Caller};
use datawicket_link::LinkServer;

#[derive(Debug, thiserror::Error)]
enum ExampleError {
    #[error(transparent)]
    Link(#[from] datawicket_link::LinkError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    let server = LinkServer::bind()?;
    loop {
        let connection = server.accept().await?;
        let started = Instant::now();
        let identified = connection.identify().await;
        let took = started.elapsed();
        match identified {
            Ok(agent) => writeln!(io::stdout(), "{} in {took:?}", summary(&agent.caller))?,
            Err(error) => writeln!(io::stdout(), "refused: {error} in {took:?}")?,
        }
    }
}

/// Leaves out paths, which hold the user's name.
fn summary(caller: &Caller) -> String {
    let Caller {
        name,
        signer,
        started_by,
        ..
    } = caller;
    let proof = match &caller.identity {
        AgentIdentity::Verified { team, identifier } => {
            format!("Verified team={team} identifier={identifier}")
        }
        AgentIdentity::Unverified { script, .. } => {
            format!("Unverified script={}", script.is_some())
        }
    };
    format!("{name}: {proof} signer={signer:?} started_by={started_by:?}")
}
