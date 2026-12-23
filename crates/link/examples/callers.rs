//! Prints who connects through the bridge at the path given as the argument. Start the bridge
//! from an agent with `DATAWICKET_DEV_LINK_FOLDER` set to the same folder as here.

use std::{
    env,
    io::{self, Write},
    path::PathBuf,
    time::Instant,
};

use datawicket_core::agent::{AgentIdentity, Caller};
use datawicket_link::{DevelopmentLink, LinkServer, TrustedBridge};

#[derive(Debug, thiserror::Error)]
enum ExampleError {
    #[error("usage: callers <path to datawicket-mcp> <folder for the socket>")]
    Usage,
    #[error(transparent)]
    Link(#[from] datawicket_link::LinkError),
    #[error(transparent)]
    Io(#[from] io::Error),
}

#[tokio::main(flavor = "current_thread")]
async fn main() -> Result<(), ExampleError> {
    let mut arguments = env::args_os().skip(1).map(PathBuf::from);
    let (Some(bridge), Some(folder)) = (arguments.next(), arguments.next()) else {
        return Err(ExampleError::Usage);
    };
    let server = LinkServer::bind_for_development(DevelopmentLink {
        folder: &folder,
        trusted: TrustedBridge::AtPath(bridge),
    })?;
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
