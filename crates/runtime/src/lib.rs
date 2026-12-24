//! Everything that runs in the background, for the UI and for agents. Knows nothing about GPUI.

mod broker;
mod connections;

pub use broker::{
    AgentAccess, AgentClient, AgentFailure, AgentRequest, AgentResult, Answer, AskedOperation,
    Broker, BrokerError, BrokerSetup, Change, ChangeEnding, Changes, ConsentAnswer, ConsentId,
    ConsentVerdict, Counted, DecideError, DenyReason, Extent, Failure, NamedValue, ObjectOf,
    OperationPreview, Outcome, PendingApproval, PendingConsent, QuestionId, RowSet, Sample,
    StoredRequest, Verdict, VisibleConnection, WhyAsked,
};
pub use connections::{
    Clock, ConnectionError, ConnectionSetup, ConnectionState, ConnectionTest, Connections,
    ConsoleGate, EngineRegistry, OpenEdit, Owner, PassedStep, SessionKey, Step, SystemClock,
};
