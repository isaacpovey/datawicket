//! Saves everything that outlives a run in one SQLite file.

mod agents;
mod catalogs;
mod column;
mod connections;
mod definitions;
mod error;
mod folders;
mod grants;
mod history;
mod levels;
mod migrations;
mod saved_queries;
mod seal;
mod settings;
mod store;
mod tabs;

pub use agents::{Agent, AgentUse, Agents};
pub use catalogs::{Catalog, Catalogs, SavedField, SavedObject};
pub use connections::{ConnectionTree, Connections};
pub use error::StoreError;
pub use folders::{Item, MoveItem, RenameFolder};
pub use grants::{GrantId, NewGrant};
pub use history::{
    Approval, ApprovalDecision, History, HistoryEntry, HistoryFilter, HistoryId, ListedRun, RanBy,
    RanByFilter, RunOutcome,
};
pub use levels::AccessLevels;
pub use saved_queries::{EditedQuery, QueryName, SavedQueries, SavedQuery, SavedQueryId};
pub use seal::Checked;
pub use settings::{Setting, SettingKey, Settings};
pub use store::{Area, OpenStore, Store};
pub use tabs::{SavedTabs, Tab, TabChange, TabKind, Tabs, UnreadableTab};
