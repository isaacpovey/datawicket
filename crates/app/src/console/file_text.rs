use datawicket_core::{
    engine::{Column, RunEvent, RunSummary},
    value::Value,
};
use tokio::{fs::File, io::AsyncWriteExt};

use super::{
    AskError,
    export::{ExportError, Subject},
};
use crate::{
    grid::{RowFormat, RowOf},
    playground::{Fields, has_repeated_field},
};

/// Text collected before it is written to the file.
const CHUNK_BYTES: usize = 64 * 1024;
/// Documents have no columns of their own. This many are read to find them.
pub const MIB_FOR_COLUMNS: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Wanted {
    NotYet,
    /// More items of a value come right after it.
    Coming,
    Complete,
}

/// Writes the events of a run to a file as they come.
pub struct FileText {
    file: File,
    format: &'static dyn RowFormat,
    subject: Subject,
    /// How many values so far had the label of the wanted one.
    same_label: usize,
    wanted: Wanted,
    /// Until it is known which columns there are.
    waiting: Vec<Value>,
    room_to_wait: usize,
    fields: Option<Fields>,
    text: String,
    labels: Option<Vec<String>>,
    rows: usize,
}

impl FileText {
    pub fn new(file: File, (format, subject): (&'static dyn RowFormat, Subject)) -> Self {
        Self {
            file,
            format,
            subject,
            same_label: 0,
            wanted: Wanted::NotYet,
            waiting: vec![],
            room_to_wait: MIB_FOR_COLUMNS * 1024 * 1024,
            fields: None,
            text: String::new(),
            labels: None,
            rows: 0,
        }
    }

    pub fn row_count(&self) -> u64 {
        u64::try_from(self.rows).unwrap_or(u64::MAX)
    }

    /// Gives the summary once the last row is in.
    pub async fn take(&mut self, event: RunEvent) -> Result<Option<RunSummary>, ExportError> {
        match event {
            RunEvent::Columns(_) if self.labels.is_some() => {
                return Err(ExportError::SeveralResults);
            }
            RunEvent::Columns(columns) => self.start(&columns),
            RunEvent::Rows(rows) => {
                for row in rows {
                    self.add_row(&row).await?;
                }
            }
            RunEvent::Result { label, value } => {
                if self.is_wanted_one(&label) {
                    self.wanted = Wanted::Coming;
                } else if self.wanted == Wanted::Coming {
                    self.wanted = Wanted::Complete;
                }
                self.add_items(into_items(value)).await?;
            }
            RunEvent::MoreItems(items) => self.add_items(items).await?,
            RunEvent::Finished(finished) => {
                return Ok(Some(finished.map_err(AskError::from)?));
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

    fn is_wanted_one(&mut self, label: &str) -> bool {
        let (Subject::Documents(name) | Subject::Fields(name)) = &self.subject else {
            return false;
        };
        if name.label != label {
            return false;
        }
        let place = self.same_label;
        self.same_label += 1;
        name.place == place
    }

    async fn add_items(&mut self, items: Vec<Value>) -> Result<(), ExportError> {
        if self.wanted != Wanted::Coming {
            return Ok(());
        }
        if matches!(self.subject, Subject::Fields(_)) {
            for item in items {
                self.add_fields_of(item).await?;
            }
            return Ok(());
        }
        if self.labels.is_none() {
            self.start(&[]);
        }
        for item in items {
            self.add_row(&[item]).await?;
        }
        Ok(())
    }

    /// One at a time, so that the columns do not depend on how the server cuts its batches.
    async fn add_fields_of(&mut self, item: Value) -> Result<(), ExportError> {
        if self.fields.is_some() {
            return self.write_fields_of(&item).await;
        }
        let room = self.room_to_wait.checked_sub(item.size());
        self.waiting.push(item);
        match room {
            Some(room) => {
                self.room_to_wait = room;
                Ok(())
            }
            None => self.fix_columns().await,
        }
    }

    /// From here on, a document can only have the fields of those that waited.
    async fn fix_columns(&mut self) -> Result<(), ExportError> {
        let waiting = std::mem::take(&mut self.waiting);
        let fields = Fields::of(&waiting, usize::MAX);
        self.start(&fields.columns());
        self.fields = Some(fields);
        for item in waiting {
            self.write_fields_of(&item).await?;
        }
        Ok(())
    }

    async fn write_fields_of(&mut self, item: &Value) -> Result<(), ExportError> {
        if has_repeated_field(item) {
            return Err(ExportError::RepeatedField);
        }
        let fields = self.fields.as_ref();
        let fields = fields.filter(|fields| fields.has_all_of(item));
        let row = fields.ok_or(ExportError::NoColumn)?.row(item);
        self.add_row(&row).await
    }

    async fn add_row(&mut self, values: &[Value]) -> Result<(), ExportError> {
        let row = RowOf {
            labels: self.labels.as_deref().ok_or(ExportError::NoRows)?,
            values,
            position: self.rows,
        };
        self.format.write_row(&mut self.text, row);
        self.rows += 1;
        if self.text.len() >= CHUNK_BYTES {
            self.file.write_all(self.text.as_bytes()).await?;
            self.text.clear();
        }
        Ok(())
    }

    pub async fn finish(mut self, summary: RunSummary) -> Result<(u64, File), ExportError> {
        let is_waiting = matches!(self.subject, Subject::Fields(_)) && self.fields.is_none();
        if is_waiting && self.wanted != Wanted::NotYet {
            self.fix_columns().await?;
        }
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
        Ok((self.row_count(), self.file))
    }
}

fn into_items(value: Value) -> Vec<Value> {
    if let Value::Array(items) = value {
        items
    } else {
        vec![value]
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use tempfile::TempDir;
    use tokio::fs;

    use super::*;
    use crate::{
        grid::Csv,
        playground::{ExtendedJson, Name},
    };

    fn summary() -> RunSummary {
        RunSummary {
            returned: 0,
            truncated: false,
            took: Duration::ZERO,
        }
    }

    fn orders() -> Name {
        Name {
            label: "orders".to_owned(),
            place: 0,
        }
    }

    fn order(fields: &[&str]) -> Value {
        let fields = fields.iter();
        Value::Document(
            fields
                .map(|it| ((*it).to_owned(), Value::Int32(1)))
                .collect(),
        )
    }

    /// What the file holds when only this many bytes may wait for the columns.
    async fn written(
        (format, subject): (&'static dyn RowFormat, Subject),
        room: usize,
        events: Vec<RunEvent>,
    ) -> Result<String, ExportError> {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders");
        let file = File::create(&path).await.unwrap();
        let mut file = FileText::new(file, (format, subject));
        file.room_to_wait = room;
        for event in events {
            file.take(event).await?;
        }
        file.finish(summary()).await?;
        Ok(fs::read_to_string(&path).await.unwrap())
    }

    fn in_parts(last: Value) -> Vec<RunEvent> {
        let first = |label: &str, item| RunEvent::Result {
            label: label.to_owned(),
            value: Value::Array(vec![item]),
        };
        vec![
            first("users", order(&["name"])),
            RunEvent::MoreItems(vec![order(&["name"])]),
            first("orders", order(&["_id"])),
            RunEvent::MoreItems(vec![order(&["_id", "total"])]),
            RunEvent::MoreItems(vec![last]),
        ]
    }

    #[tokio::test]
    async fn a_value_that_comes_in_parts_is_written_as_one() {
        let events = || in_parts(order(&["total"]));
        let text = written((&ExtendedJson, Subject::Documents(orders())), 0, events()).await;
        assert_eq!(
            text.unwrap(),
            "[\n  {\"_id\": 1},\n  {\"_id\": 1, \"total\": 1},\n  {\"total\": 1}\n]\n"
        );
        let text = written((&Csv, Subject::Fields(orders())), usize::MAX, events()).await;
        assert_eq!(text.unwrap(), "_id,total\n1,\n1,1\n,1\n");
    }

    #[tokio::test]
    async fn no_field_is_left_out_once_the_columns_are_written() {
        let room = order(&["_id"]).size() + 1;
        let export = |last| written((&Csv, Subject::Fields(orders())), room, in_parts(last));
        let text = export(order(&["total"])).await.unwrap();
        assert_eq!(text, "_id,total\n1,\n1,1\n,1\n");
        let late = export(order(&["status"])).await;
        assert!(matches!(late, Err(ExportError::NoColumn)));
    }

    /// Documents with these fields, each list as the server sent it.
    fn in_batches(batches: &[&[&[&str]]]) -> Vec<RunEvent> {
        let documents = |batch: &&[&[&str]]| batch.iter().map(|fields| order(fields)).collect();
        let first = RunEvent::Result {
            label: orders().label,
            value: Value::Array(vec![]),
        };
        let rest = batches.iter().map(documents).map(RunEvent::MoreItems);
        [first].into_iter().chain(rest).collect()
    }

    #[tokio::test]
    async fn the_columns_do_not_depend_on_the_batches() {
        let room = order(&["_id"]).size();
        for batches in [
            &[&[&["_id"][..], &["total"], &["status"]][..]][..],
            &[&[&["_id"]], &[&["total"]], &[&["status"]]],
            &[&[&["_id"], &["total"]], &[&["status"]]],
        ] {
            let subject = Subject::Fields(orders());
            let text = written((&Csv, subject), room, in_batches(batches)).await;
            assert!(matches!(text, Err(ExportError::NoColumn)), "{batches:?}");
        }
    }

    /// It ran again, and can leave fewer values than the first time.
    #[tokio::test]
    async fn another_value_of_the_same_name_is_not_the_one_that_was_asked_for() {
        let second = Name {
            place: 1,
            ..orders()
        };
        let subjects: [(&'static dyn RowFormat, Subject); 2] = [
            (&Csv, Subject::Fields(second.clone())),
            (&ExtendedJson, Subject::Documents(second)),
        ];
        for subject in subjects {
            let events = in_batches(&[&[&["_id"]]]);
            let text = written(subject, usize::MAX, events).await;
            assert!(matches!(text, Err(ExportError::NoRows)));
        }
        let empty = in_batches(&[]);
        let text = written((&Csv, Subject::Fields(orders())), usize::MAX, empty).await;
        assert!(text.is_ok());
    }

    #[tokio::test]
    async fn a_csv_leaves_out_no_field_with_a_name_that_repeats() {
        let twice = || in_batches(&[&[&["_id"], &["_id", "total", "total"]]]);
        for room in [0, usize::MAX] {
            let text = written((&Csv, Subject::Fields(orders())), room, twice()).await;
            assert!(matches!(text, Err(ExportError::RepeatedField)), "{room}");
        }
        let subject = Subject::Documents(orders());
        let text = written((&ExtendedJson, subject), 0, twice()).await;
        assert!(text.unwrap().contains("\"total\": 1, \"total\": 1"));
    }

    #[tokio::test]
    async fn a_last_write_that_failed_is_an_error() {
        let folder = TempDir::new().unwrap();
        let path = folder.path().join("orders.csv");
        std::fs::write(&path, "").unwrap();
        // Refuses every write, as a full disk does.
        let file = File::open(&path).await.unwrap();
        let mut file = FileText::new(file, (&Csv, Subject::EveryRow));
        file.take(RunEvent::Columns(vec![])).await.unwrap();
        assert!(matches!(
            file.finish(summary()).await,
            Err(ExportError::File(_))
        ));
    }
}
