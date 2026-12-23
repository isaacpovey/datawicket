use tokio::task::JoinError;

#[derive(Debug, thiserror::Error)]
pub enum StoreError {
    #[error("a folder cannot go inside itself")]
    FolderLoop,
    #[error("this no longer exists")]
    NotFound,
    #[error("this access was changed outside the app")]
    Tampered,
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
