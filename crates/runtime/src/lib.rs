//! Everything that runs in the background, for the UI and for agents. Knows nothing about GPUI.

mod broker;
mod connections;
mod mcp;

pub use broker::{
    AgentAccess, AgentClient, AgentFailure, AgentRequest, AgentResult, Answer, Appears,
    AskedOperation, Broker, BrokerError, BrokerSetup, Change, ChangeEnding, Changes, ConsentAnswer,
    ConsentId, ConsentVerdict, Counted, DecideError, DenyReason, ExpiredSession, Extent, Failure,
    Known, Moment, NamedValue, ObjectOf, OperationPreview, Outcome, PendingApproval,
    PendingConsent, QuestionId, RowSet, Sample, StoppedRun, StoredRequest, UNTRUSTED_LEVELS,
    Verdict, VisibleConnection, WhyAsked, access_lasts,
};
pub use connections::{
    Clock, ConnectionError, ConnectionSetup, ConnectionState, ConnectionTest, Connections,
    ConsoleGate, EngineRegistry, OpenEdit, Owner, PassedStep, SessionKey,
    Settings as ConnectionSettings, Step, SystemClock,
};
pub use mcp::McpServer;
#[cfg(target_os = "macos")]
pub use mcp::serve_agents;
