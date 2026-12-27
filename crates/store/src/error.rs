use tokio::task::JoinError;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("a folder cannot go inside itself")]
    FolderLoop,
    #[error("this no longer exists")]
    NotFound,
    /// So what the person decided was about something else.
    #[error("a connection was changed after it was shown")]
    ChangedMeanwhile,
    #[error("this change would make the reader incompatible with its writers")]
    ReaderConflict { writers: Vec<String> },
    #[error("this was changed outside the app")]
    Tampered,
    /// Its indexes were changed too, so what it said before would still count.
    #[error("the saved data was changed outside the app and does not take this")]
    NotKept,
    /// SQLite could put back later what the app changed, so nothing is read or written.
    #[error("the saved data was changed outside the app")]
    TablesChanged,
    #[error("the saved data comes from a newer version of the app")]
    NewerVersion,
    #[error("the saved data file cannot be opened")]
    File(#[from] std::io::Error),
    #[error("the saved data cannot be read or written")]
    Database(#[from] rusqlite::Error),
    #[error("the saved data is not in the expected form")]
    Json(#[from] serde_json::Error),
    #[error("the save or load was stopped")]
    Stopped(#[from] JoinError),
}
