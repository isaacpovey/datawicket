use std::{
    io,
    path::{Path, PathBuf},
};

use datawicket_core::engine::{EngineError, RunEvent};
use tokio::{
    fs::{self, File, OpenOptions},
    sync::{mpsc, watch},
};
use tokio_util::sync::CancellationToken;

use super::{
    AskError,
    file_text::{FileText, MIB_FOR_COLUMNS},
};
use crate::{grid::RowFormat, playground::Name};

/// The mode of a file that nobody else can open.
const OWNER_ONLY: u32 = 0o600;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Run(#[from] AskError),
    #[error("the file could not be written: {0}")]
    File(#[from] io::Error),
    #[error("the statement returned no rows")]
    NoRows,
    /// The first line of the file names the columns, and is written by then.
    #[error(
        "a later document has a field that the first {MIB_FOR_COLUMNS} MiB do not have. Export as \
         JSON, or name the fields in a projection"
    )]
    NoColumn,
    /// A row has one place for each name.
    #[error("a document has two fields of the same name. Export as JSON to keep both")]
    RepeatedField,
    #[error("the statement returned rows more than once. Export each part on its own")]
    SeveralResults,
    /// Without a last event nobody knows whether every row came.
    #[error("the database stopped before the last row")]
    Incomplete,
}

/// What to write of everything a run gives back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Subject {
    EveryRow,
    /// One value of a script, with each document as a whole.
    Documents(Name),
    /// One value of a script, with a column for each top-level field.
    Fields(Name),
}

pub struct Target {
    pub path: PathBuf,
    pub format: &'static dyn RowFormat,
    pub subject: Subject,
}

type Source<'a> = (&'a mut mpsc::Receiver<RunEvent>, &'a watch::Sender<u64>);

/// On the same disk, because only there one file can take the place of another at once. Never
/// opens a file or follows a link that is already there.
async fn create_beside(path: &Path) -> io::Result<(PathBuf, File)> {
    let mut options = OpenOptions::new();
    options.write(true).create_new(true).mode(OWNER_ONLY);
    let mut number = 0_u32;
    loop {
        let partial = path.with_file_name(format!(".datawicket-{number}.partial"));
        match options.open(&partial).await {
            Err(error) if error.kind() == io::ErrorKind::AlreadyExists => number += 1,
            opened => return Ok((partial, opened?)),
        }
    }
}

/// Whoever could read the file before can read the new one.
async fn take_place((partial, path): (&Path, &Path), file: &File) -> io::Result<()> {
    let replaced = fs::metadata(path).await;
    fs::rename(partial, path).await?;
    // Not before the rename, because a file that stays behind is for nobody else.
    if let Ok(replaced) = replaced
        && replaced.is_file()
    {
        // Some disks have no permissions to set, and the rows matter more.
        file.set_permissions(replaced.permissions())
            .await
            .unwrap_or(());
    }
    Ok(())
}

impl Target {
    /// The file appears under its own name only once it is complete, and replaces what was there.
    pub async fn write(
        &self,
        source: Source<'_>,
        cancel: &CancellationToken,
    ) -> Result<u64, ExportError> {
        let (partial, file) = create_beside(&self.path).await?;
        let written = cancel
            .run_until_cancelled(self.write_rows(file, source))
            .await
            .unwrap_or_else(|| Err(AskError::from(EngineError::Cancelled).into()));
        let placed = match written {
            Ok((rows, file)) => take_place((&partial, &self.path), &file)
                .await
                .map(|()| rows)
                .map_err(ExportError::from),
            Err(error) => Err(error),
        };
        if placed.is_err() {
            // What went wrong before says more.
            fs::remove_file(&partial).await.unwrap_or(());
        }
        placed
    }

    async fn write_rows(
        &self,
        file: File,
        (events, progress): Source<'_>,
    ) -> Result<(u64, File), ExportError> {
        let mut file = FileText::new(file, (self.format, self.subject.clone()));
        while let Some(event) = events.recv().await {
            if let Some(summary) = file.take(event).await? {
                return file.finish(summary).await;
            }
            progress.send_replace(file.row_count());
        }
        Err(ExportError::Incomplete)
    }
}

#[cfg(test)]
mod tests {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt, time::Duration};

    use datawicket_core::{
        engine::{Column, RunSummary},
        value::Value,
    };
    use tempfile::TempDir;
    use tokio::runtime::Runtime;

    use super::*;
    use crate::{grid::Csv, playground::ExtendedJson};

    fn columns() -> RunEvent {
        RunEvent::Columns(vec![Column {
            name: "id".to_owned(),
            type_name: "int8".to_owned(),
        }])
    }

    fn rows(ids: std::ops::Range<i64>) -> RunEvent {
        RunEvent::Rows(ids.map(|id| vec![Value::Int64(id)]).collect())
    }

    fn finished() -> RunEvent {
        RunEvent::Finished(Ok(RunSummary {
            returned: 0,
            truncated: false,
            took: Duration::ZERO,
        }))
    }

    /// Exports over a file that already holds "before".
    fn exported(events: Vec<RunEvent>) -> (Result<u64, ExportError>, String, usize) {
        Runtime::new().unwrap().block_on(async {
            let folder = TempDir::new().unwrap();
            let path = folder.path().join("orders.csv");
            fs::write(&path, "before").await.unwrap();
            let written = write(&target(path.clone()), &mut said(events)).await;
            let files = folder.path().read_dir().unwrap().count();
            (written, fs::read_to_string(&path).await.unwrap(), files)
        })
    }

    fn target(path: PathBuf) -> Target {
        Target {
            path,
            format: &Csv,
            subject: Subject::EveryRow,
        }
    }

    /// Everything the database will say, and nothing after that.
    fn said(events: Vec<RunEvent>) -> mpsc::Receiver<RunEvent> {
        let (sender, receiver) = mpsc::channel(events.len().max(1));
        for event in events {
            sender.try_send(event).unwrap();
        }
        receiver
    }

    async fn write(
        target: &Target,
        events: &mut mpsc::Receiver<RunEvent>,
    ) -> Result<u64, ExportError> {
        let source = (events, &watch::Sender::new(0));
        target.write(source, &CancellationToken::new()).await
    }

    async fn send(sender: &mpsc::Sender<RunEvent>, events: Vec<RunEvent>) {
        for event in events {
            sender.send(event).await.unwrap();
        }
    }

    fn names(folder: &TempDir) -> Vec<String> {
        let files = folder.path().read_dir().unwrap();
        let mut names: Vec<_> = files
            .map(|file| file.unwrap().file_name().into_string().unwrap())
            .collect();
        names.sort();
        names
    }

    #[test]
    fn a_file_holds_one_result() {
        let events = vec![columns(), rows(0..1), columns(), rows(0..1), finished()];
        let (written, content, files) = exported(events);
        assert!(matches!(written, Err(ExportError::SeveralResults)));
        assert_eq!((content.as_str(), files), ("before", 1));
    }

    /// The name of the file that is not complete yet.
    async fn started_writing(folder: &TempDir) -> String {
        loop {
            let mut names = names(folder).into_iter();
            if let Some(partial) = names.find(|name| name.ends_with(".partial")) {
                return partial;
            }
            tokio::task::yield_now().await;
        }
    }

    #[tokio::test]
    async fn a_file_or_link_that_is_in_the_way_is_left_alone() {
        let folder = TempDir::new().unwrap();
        let private = folder.path().join("private");
        std::fs::write(&private, "before").unwrap();
        for name in [".orders.csv.partial", ".datawicket-0.partial"] {
            std::os::unix::fs::symlink(&private, folder.path().join(name)).unwrap();
        }
        let before = names(&folder);
        let path = folder.path().join("orders.csv");
        let mut events = said(vec![columns(), rows(0..1), finished()]);
        let written = write(&target(path.clone()), &mut events).await;
        assert_eq!(written.unwrap(), 1);
        assert_eq!(std::fs::read_to_string(&private).unwrap(), "before");
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "id\n0\n");
        assert_eq!(names(&folder).len(), before.len() + 1);
    }

    #[tokio::test]
    async fn two_exports_to_one_file_do_not_mix() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders.csv");
        let (one, two) = (target(path.clone()), target(path.clone()));
        let (first, mut first_events) = mpsc::channel(4);
        let (second, mut second_events) = mpsc::channel(4);
        let send_both = async {
            send(&first, vec![columns(), rows(0..20_000)]).await;
            send(&second, vec![columns(), rows(0..3), finished()]).await;
            second.closed().await;
            send(&first, vec![finished()]).await;
        };
        let write_second = async {
            let written = write(&two, &mut second_events).await;
            drop(second_events);
            written
        };
        let (_, first_written, second_written) =
            tokio::join!(send_both, write(&one, &mut first_events), write_second);
        assert_eq!(first_written.unwrap(), 20_000);
        assert_eq!(second_written.unwrap(), 3);
        let text = std::fs::read_to_string(&path).unwrap();
        assert_eq!(text.lines().count(), 20_001);
        assert_eq!(names(&folder), ["orders.csv"]);
    }

    #[tokio::test]
    async fn nothing_is_left_behind_when_the_file_cannot_take_its_place() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders.csv");
        std::fs::create_dir(&path).unwrap();
        let mut events = said(vec![columns(), finished()]);
        let written = write(&target(path), &mut events).await;
        assert!(matches!(written, Err(ExportError::File(_))));
        assert_eq!(names(&folder), ["orders.csv"]);
    }

    #[tokio::test]
    async fn no_part_of_a_file_is_left_after_a_cancel() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders.csv");
        std::fs::write(&path, "before").unwrap();
        let (sender, mut events) = mpsc::channel(4);
        send(&sender, vec![columns(), rows(0..20_000)]).await;
        let cancel = CancellationToken::new();
        let (target, progress) = (target(path.clone()), watch::Sender::new(0));
        let cancel_while_writing = async {
            started_writing(&folder).await;
            cancel.cancel();
        };
        let (written, ()) = tokio::join!(
            target.write((&mut events, &progress), &cancel),
            cancel_while_writing
        );
        assert!(matches!(written, Err(ExportError::Run(_))));
        assert_eq!(names(&folder), ["orders.csv"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Of the file while it is being written, and afterwards.
    async fn modes_during_export(folder: &TempDir) -> (u32, u32) {
        let path = folder.path().join("orders.csv");
        let (sender, mut events) = mpsc::channel(4);
        let look_while_writing = async {
            send(&sender, vec![columns()]).await;
            let partial = started_writing(folder).await;
            let seen = mode(&folder.path().join(partial));
            send(&sender, vec![finished()]).await;
            seen
        };
        let target = target(path.clone());
        let (seen, written) = tokio::join!(look_while_writing, write(&target, &mut events));
        written.unwrap();
        (seen, mode(&path))
    }

    #[tokio::test]
    async fn others_can_read_the_rows_only_if_they_could_read_the_file_before() {
        let folder = TempDir::new().unwrap();
        assert_eq!(modes_during_export(&folder).await, (0o600, 0o600));
        let path = folder.path().join("orders.csv");
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        assert_eq!(modes_during_export(&folder).await, (0o600, 0o644));
    }

    #[tokio::test]
    async fn a_file_that_cannot_take_its_place_stays_closed_to_others() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders.csv");
        std::fs::write(&path, "before").unwrap();
        std::fs::set_permissions(&path, Permissions::from_mode(0o644)).unwrap();
        let (partial, file) = create_beside(&path).await.unwrap();
        std::fs::set_permissions(folder.path(), Permissions::from_mode(0o500)).unwrap();
        let placed = take_place((&partial, &path), &file).await;
        std::fs::set_permissions(folder.path(), Permissions::from_mode(0o700)).unwrap();
        assert!(placed.is_err());
        assert_eq!(mode(&partial), 0o600);
    }

    #[tokio::test]
    async fn an_export_of_a_script_holds_the_value_that_was_on_screen() {
        let order = |id, extra: &[(&str, Value)]| {
            let id = ("_id".to_owned(), Value::Int32(id));
            let extra = extra
                .iter()
                .map(|(name, it)| ((*name).to_owned(), it.clone()));
            Value::Document([id].into_iter().chain(extra).collect())
        };
        let nested = Value::Array(vec![Value::Int32(1), Value::Int32(2)]);
        let orders = Value::Array(vec![order(1, &[]), order(2, &[("sizes", nested)])]);
        let name = |label: &str, place| Name {
            label: label.to_owned(),
            place,
        };
        let cases: [(Subject, &'static dyn RowFormat, &str); 3] = [
            (
                Subject::Documents(name("orders", 1)),
                &ExtendedJson,
                "[\n  {\"_id\": 1},\n  {\"_id\": 2, \"sizes\": [1, 2]}\n]\n",
            ),
            (
                Subject::Fields(name("orders", 1)),
                &Csv,
                "_id,sizes\n1,\n2,\"[1, 2]\"\n",
            ),
            (Subject::Fields(name("total", 0)), &Csv, "value\n7\n"),
        ];
        for (subject, format, expected) in cases {
            let folder = TempDir::new().unwrap();
            let path = folder.path().join("orders");
            let target = Target {
                path: path.clone(),
                format,
                subject,
            };
            let result = |label: &str, value| RunEvent::Result {
                label: label.to_owned(),
                value,
            };
            let mut events = said(vec![
                result("orders", Value::Null),
                result("total", Value::Int32(7)),
                result("orders", orders.clone()),
                finished(),
            ]);
            write(&target, &mut events).await.unwrap();
            assert_eq!(std::fs::read_to_string(&path).unwrap(), expected);
        }
    }

    #[test]
    fn every_row_is_written_however_many_there_are() {
        let (written, text, files) = exported(vec![
            columns(),
            rows(0..60_000),
            rows(60_000..70_000),
            finished(),
        ]);
        assert_eq!(written.unwrap(), 70_000);
        assert_eq!(text.lines().count(), 70_001);
        assert_eq!(text.lines().last(), Some("69999"));
        assert_eq!(files, 1);
    }

    #[test]
    fn an_export_that_did_not_finish_leaves_the_old_file_alone() {
        let lost = RunEvent::Finished(Err(EngineError::Lost));
        for events in [
            vec![columns(), rows(0..60_000), lost],
            vec![columns(), rows(0..3)],
            vec![finished()],
        ] {
            let (written, text, files) = exported(events);
            assert!(written.is_err());
            assert_eq!((text.as_str(), files), ("before", 1));
        }
    }
}
