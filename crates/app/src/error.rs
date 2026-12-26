use std::{env::VarError, fmt::Display, io, path::PathBuf};

use datawicket_aws::AwsError;
use datawicket_core::APP_NAME;
use datawicket_runtime::DecideError;
use datawicket_secrets::SecretsError;
use datawicket_store::{StoreError, UnreadableTab};
use datawicket_ui::UiError;
use thiserror::Error;
use tokio::task::JoinError;

/// Why the app could not start or show its window. Shown to the user as it is.
#[derive(Debug, Error)]
pub enum AppError {
    #[error("\"{0}\" is not an option. The only one is --background.")]
    UnknownOption(String),
    #[error("Your home folder could not be found.")]
    NoHomeFolder,
    #[error(
        "HOME is not your home folder, but your passwords would still be read from your Keychain. Open DataWicket from the Applications folder."
    )]
    OtherHomeFolder,
    #[error(
        "The path of your home folder is too long, so {APP_NAME} cannot start. macOS allows 103 bytes for the path of a file it needs there, and this one has {}: {}",
        .0.as_os_str().len(),
        .0.display()
    )]
    HomePathTooLong(PathBuf),
    #[error("Your user name could not be found.")]
    NoUserName(#[source] VarError),
    #[error("The DataWicket folder in Application Support cannot be used: {0}")]
    Folder(#[source] io::Error),
    #[error("Another copy is running but does not answer. Quit it, then try again. ({0})")]
    OtherCopySilent(#[source] io::Error),
    #[error("Opening DataWicket a second time will not show its window any more: {0}")]
    StoppedListening(#[source] io::Error),
    #[error("Background work could not be started: {0}")]
    Runtime(#[source] io::Error),
    #[error("Background work stopped: {0}")]
    BackgroundWork(#[source] JoinError),
    #[error("Your open queries could not be saved: {0}")]
    TabsNotSaved(#[source] StoreError),
    #[error("Some of your open queries could not be read. They are still in the data file: {}", listed(.0))]
    TabsNotRestored(Vec<UnreadableTab>),
    #[error("The window's position could not be saved: {0}")]
    WindowNotSaved(#[source] StoreError),
    #[error("The window's last position could not be read, so it opens in the usual place: {0}")]
    WindowNotRestored(#[source] StoreError),
    #[error("The change to your connections could not be saved: {0}")]
    ConnectionsNotChanged(#[source] StoreError),
    #[error("It was changed while this form was open. Close the form and edit it again.")]
    ConnectionChangedMeanwhile,
    #[error("Your saved queries could not be read: {0}")]
    QueriesNotRead(#[source] StoreError),
    #[error("The change to your saved queries could not be saved: {0}")]
    QueriesNotChanged(#[source] StoreError),
    #[error("Your history could not be read: {0}")]
    HistoryNotRead(#[source] StoreError),
    #[error(
        "The names in your databases could not be read, so search finds them once you connect: {0}"
    )]
    NamesNotRead(#[source] StoreError),
    #[error("The names in a database could not be saved, so search may miss some: {0}")]
    NamesNotSaved(#[source] StoreError),
    #[error("Your settings could not be read, so the theme follows macOS: {0}")]
    SettingsNotRead(#[source] StoreError),
    #[error("The change to your settings could not be saved: {0}")]
    SettingsNotSaved(#[source] StoreError),
    #[error("What agents may do could not be read: {0}")]
    AgentsNotRead(#[source] StoreError),
    #[error("The change to what agents may do could not be saved: {0}")]
    AgentsNotChanged(#[source] StoreError),
    #[error("Your answer to the agent could not be saved: {0}")]
    AgentNotAnswered(#[source] DecideError),
    #[error("DataWicket could not sign in to AWS: {0}")]
    NotSignedInToAws(#[source] AwsError),
    #[error("Your answer did not count: {0}")]
    RequestNotAnswered(#[source] DecideError),
    #[error("{APP_NAME} could not remember that it told you something, so it does not: {0}")]
    NotRemembered(#[source] StoreError),
    #[error("macOS did not add {APP_NAME} to what opens at login: {reason}")]
    LoginItem { reason: String },
    #[error("The Keychain cannot be used: {0}")]
    Secrets(#[from] SecretsError),
    #[error("Your saved connections could not be opened: {0}")]
    Store(#[from] StoreError),
    #[error(transparent)]
    Ui(#[from] UiError),
    #[error("The menu bar icon could not be drawn: {reason}")]
    MenuBarGlyph { reason: String },
    #[error("The menu bar icon could not be shown: {0}")]
    MenuBar(#[from] tray_icon::Error),
    #[error("The menu bar menu could not be made: {0}")]
    MenuBarMenu(#[from] tray_icon::menu::Error),
    #[error("macOS did not open the window: {reason}")]
    Window { reason: String },
}

impl AppError {
    /// GPUI and its SVG renderer return errors that can only be shown.
    pub fn window(error: &impl Display) -> Self {
        Self::Window {
            reason: error.to_string(),
        }
    }

    pub fn menu_bar_glyph(error: &impl Display) -> Self {
        Self::MenuBarGlyph {
            reason: error.to_string(),
        }
    }
}

fn listed(tabs: &[UnreadableTab]) -> String {
    let tabs = tabs.iter().map(|UnreadableTab { id, error }| match id {
        Some(id) => format!("{} ({error})", id.0),
        None => format!("no id ({error})"),
    });
    tabs.collect::<Vec<_>>().join(", ")
}
