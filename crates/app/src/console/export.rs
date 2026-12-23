use std::{
    io,
    path::{Path, PathBuf},
};

use datawicket_core::{
    engine::{Column, EngineError, RunEvent, RunSummary},
    value::Value,
};
use datawicket_runtime::ConnectionError;
use tokio::{
    fs::{self, File, OpenOptions},
    io::AsyncWriteExt,
    sync::{mpsc, watch},
};
use tokio_util::{sync::CancellationToken, task::TaskTracker};

use super::results::{as_rows, document_column};
use crate::grid::{RowFormat, RowOf};

/// Text collected before it is written to the file.
const CHUNK_BYTES: usize = 64 * 1024;
/// The mode of a file that nobody else can open.
const OWNER_ONLY: u32 = 0o600;

#[derive(Debug, thiserror::Error)]
pub enum ExportError {
    #[error(transparent)]
    Connection(#[from] ConnectionError),
    #[error("the file could not be written: {0}")]
    File(#[from] io::Error),
    #[error("the statement returned no rows")]
    NoRows,
    /// Without a last event nobody knows whether every row came.
    #[error("the database stopped before the last row")]
    Incomplete,
}

pub struct Target {
    pub path: PathBuf,
    pub format: &'static dyn RowFormat,
}

type Source<'a> = (&'a mut mpsc::Receiver<RunEvent>, &'a watch::Sender<u64>);

/// Every file that is being written. Quitting waits for them, so that none is left half written.
#[derive(Clone, Default)]
pub struct Exports {
    quit: CancellationToken,
    unfinished: TaskTracker,
}

impl Exports {
    /// The file appears under its own name only once it is complete, and replaces what was there.
    pub async fn write(&self, target: &Target, source: Source<'_>) -> Result<u64, ExportError> {
        // Before looking at `quit`, or quitting could miss a file that is about to be made.
        let _unfinished = self.unfinished.token();
        if self.quit.is_cancelled() {
            return Err(cancelled());
        }
        let (partial, file) = create_beside(&target.path).await?;
        let writing = target.write_rows(file, source);
        let written = self.quit.run_until_cancelled(writing).await;
        let placed = match written.unwrap_or_else(|| Err(cancelled())) {
            Ok(rows) => take_place((&partial, &target.path))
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

    /// Stops every export and removes what it wrote. None can start afterwards.
    pub async fn shut_down(&self) {
        self.quit.cancel();
        self.unfinished.close();
        self.unfinished.wait().await;
    }
}

fn cancelled() -> ExportError {
    ConnectionError::from(EngineError::Cancelled).into()
}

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
async fn take_place((partial, path): (&Path, &Path)) -> io::Result<()> {
    if let Ok(replaced) = fs::metadata(path).await
        && replaced.is_file()
    {
        // Some disks have no permissions to set, and the rows matter more.
        fs::set_permissions(partial, replaced.permissions())
            .await
            .unwrap_or(());
    }
    fs::rename(partial, path).await
}

impl Target {
    async fn write_rows(
        &self,
        file: File,
        (events, progress): Source<'_>,
    ) -> Result<u64, ExportError> {
        let mut file = FileText {
            file,
            format: self.format,
            text: String::new(),
            labels: None,
            rows: 0,
        };
        while let Some(event) = events.recv().await {
            if let Some(summary) = file.take(event).await? {
                return file.finish(summary).await;
            }
            progress.send_replace(row_count(file.rows));
        }
        Err(ExportError::Incomplete)
    }
}

struct FileText {
    file: File,
    format: &'static dyn RowFormat,
    text: String,
    labels: Option<Vec<String>>,
    rows: usize,
}

impl FileText {
    /// Gives the summary once the last row is in.
    async fn take(&mut self, event: RunEvent) -> Result<Option<RunSummary>, ExportError> {
        match event {
            RunEvent::Columns(columns) => self.start(&columns),
            RunEvent::Rows(rows) => self.add(&rows).await?,
            RunEvent::Documents(documents) => {
                if self.labels.is_none() {
                    self.start(&document_column());
                }
                self.add(&as_rows(documents)).await?;
            }
            RunEvent::Finished(finished) => {
                return Ok(Some(finished.map_err(ConnectionError::from)?));
            }
            RunEvent::Started { .. }
            | RunEvent::Print(_)
            | RunEvent::Notice(_)
            | RunEvent::OperationDone { .. } => {}
        }
        Ok(None)
    }

    fn start(&mut self, columns: &[Column]) {
        let labels = self.format.labels(columns);
        self.text.push_str(&self.format.start(&labels));
        self.labels = Some(labels);
    }

    async fn add(&mut self, rows: &[Vec<Value>]) -> Result<(), ExportError> {
        let labels = self.labels.as_deref().ok_or(ExportError::NoRows)?;
        for values in rows {
            let row = RowOf {
                labels,
                values,
                position: self.rows,
            };
            self.format.write_row(&mut self.text, row);
            self.rows += 1;
            if self.text.len() >= CHUNK_BYTES {
                self.file.write_all(self.text.as_bytes()).await?;
                self.text.clear();
            }
        }
        Ok(())
    }

    async fn finish(mut self, summary: RunSummary) -> Result<u64, ExportError> {
        if self.labels.is_none() {
            return Err(ExportError::NoRows);
        }
        if summary.truncated {
            return Err(ExportError::Incomplete);
        }
        self.text.push_str(self.format.end());
        self.file.write_all(self.text.as_bytes()).await?;
        // `sync_all` alone does not report a last write that failed.
        self.file.flush().await?;
        self.file.sync_all().await?;
        Ok(row_count(self.rows))
    }
}

fn row_count(rows: usize) -> u64 {
    u64::try_from(rows).unwrap_or(u64::MAX)
}

#[cfg(test)]
mod tests {
    use std::{fs::Permissions, os::unix::fs::PermissionsExt, time::Duration};

    use tempfile::TempDir;
    use tokio::runtime::Runtime;

    use super::*;
    use crate::grid::Csv;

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
        Target { path, format: &Csv }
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
        Exports::default().write(target, source).await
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
    async fn quitting_waits_until_no_part_of_a_file_is_left() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders.csv");
        std::fs::write(&path, "before").unwrap();
        let exports = Exports::default();
        let (sender, mut events) = mpsc::channel(4);
        send(&sender, vec![columns(), rows(0..20_000)]).await;
        let (writing, target) = (exports.clone(), target(path.clone()));
        let export = tokio::spawn(async move {
            let (progress, _) = watch::channel(0);
            writing.write(&target, (&mut events, &progress)).await
        });
        while names(&folder).len() < 2 {
            tokio::task::yield_now().await;
        }
        exports.shut_down().await;
        assert_eq!(names(&folder), ["orders.csv"]);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "before");
        assert!(export.await.unwrap().is_err());
    }

    #[tokio::test]
    async fn a_last_write_that_failed_is_an_error() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders.csv");
        std::fs::write(&path, "").unwrap();
        let mut file = FileText {
            // Refuses every write, as a full disk does.
            file: File::open(&path).await.unwrap(),
            format: &Csv,
            text: String::new(),
            labels: None,
            rows: 0,
        };
        file.take(columns()).await.unwrap();
        let summary = file.take(finished()).await.unwrap().unwrap();
        assert!(matches!(
            file.finish(summary).await,
            Err(ExportError::File(_))
        ));
    }

    fn mode(path: &Path) -> u32 {
        std::fs::metadata(path).unwrap().permissions().mode() & 0o777
    }

    /// Of the file while it is being written, and afterwards.
    async fn modes_during_export(folder: &TempDir) -> (u32, u32) {
        let path = folder.path().join("orders.csv");
        let (sender, mut events) = mpsc::channel(4);
        let is_partial = |name: &String| name.ends_with(".partial");
        let look_while_writing = async {
            send(&sender, vec![columns()]).await;
            while !names(folder).iter().any(is_partial) {
                tokio::task::yield_now().await;
            }
            let partial = names(folder).into_iter().find(is_partial).unwrap();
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
