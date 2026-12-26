use std::time::Duration;

use mongodb::{
    Client,
    action::Action,
    bson::{Bson, Document, doc},
    options::{ReadPreference, SelectionCriteria},
};
use tokio::{
    select,
    time::{sleep, timeout},
};

use super::run::Run;

const TIME_TO_END: Duration = Duration::from_secs(5);
pub(super) const TIME_TO_ANSWER: Duration = Duration::from_secs(2);
const PAUSE: Duration = Duration::from_millis(100);

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum OnServer {
    /// The server answered every command, or never got it.
    Ended,
    MayGoOn,
}

impl Run {
    /// Ends whatever the server still does for this run, and waits for it. A command can still
    /// be on its way, so this looks more than once.
    pub(super) async fn end_on_server(&self) -> OnServer {
        self.operations.close();
        self.sent.close();
        let killing = async {
            loop {
                self.kill().await;
                sleep(PAUSE).await;
            }
        };
        select! {
            biased;
            () = self.sent.wait() => {}
            _too_late = timeout(TIME_TO_END, killing) => {
                // Drops the connections, which the server notices for most commands
                self.given_up.cancel();
                self.sent.wait().await;
            }
        }
        match self.given_up.is_cancelled() {
            true => OnServer::MayGoOn,
            false => OnServer::Ended,
        }
    }

    /// Where commands of this run go: reads where the connection says, and writes to the primary.
    pub(super) fn servers(&self) -> impl Iterator<Item = SelectionCriteria> {
        let primary = SelectionCriteria::ReadPreference(ReadPreference::Primary);
        let reads = self.client.selection_criteria().cloned();
        let reads = reads.filter(|reads| *reads != primary);
        reads.into_iter().chain([primary])
    }

    async fn kill(&self) {
        for servers in self.servers() {
            let killed = kill_by_comment(&self.client, &self.id, servers);
            // Some servers do not let everyone do this. The next look, or dropping the
            // connection, has to do then.
            drop(timeout(TIME_TO_ANSWER, killed).await);
        }
    }
}

/// Fixed commands. The comment goes in as a value.
async fn kill_by_comment(
    client: &Client,
    comment: &str,
    servers: SelectionCriteria,
) -> Result<(), mongodb::error::Error> {
    let admin = client.database("admin");
    let find = doc! {
        "aggregate": 1,
        "pipeline": [
            { "$currentOp": { "allUsers": false } },
            { "$match": { "$or": [
                { "command.comment": comment },
                { "cursor.originatingCommand.comment": comment },
            ] } },
            { "$project": { "opid": 1 } },
        ],
        "cursor": {},
    };
    let mut found = admin
        .run_cursor_command(find)
        .optional(Some(servers.clone()), |run, servers| {
            run.selection_criteria(servers)
        })
        .await?;
    while found.advance().await? {
        let operation: Document = found.current().try_into()?;
        let Some(id) = operation.get("opid") else {
            continue;
        };
        let kill = doc! { "killOp": 1, "op": Bson::clone(id) };
        admin
            .run_command(kill)
            .selection_criteria(servers.clone())
            .await?;
    }
    Ok(())
}
