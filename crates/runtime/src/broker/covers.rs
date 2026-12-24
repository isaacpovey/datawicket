use datawicket_access::Reason;
use datawicket_core::operation::{Operation, Risk, Trait};

use super::{outcome::DenyReason, standing::Judgement};

/// What the operations of one run are held against, on top of the saved access.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Covers {
    /// Nobody was asked. Holds the highest risk that was expected.
    Rules { expected: Risk },
    /// A person saw this risk and approved it. Only for the person's own answer.
    Approval { up_to: Risk },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Admission {
    Admit,
    Ask(WhyAsked),
    Deny(DenyReason),
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum WhyAsked {
    Rule(Reason),
    /// It ran as something less risky and then reached this.
    MoreThanItSeemed,
}

pub(super) fn highest_risk<'a>(operations: impl IntoIterator<Item = &'a Operation>) -> Risk {
    let risks = operations.into_iter().map(|operation| operation.risk);
    risks.max().unwrap_or(Risk::Read)
}

impl Covers {
    /// The highest risk that was known before the run.
    pub(super) fn risk(self) -> Risk {
        let (Self::Rules { expected: risk } | Self::Approval { up_to: risk }) = self;
        risk
    }

    pub(super) fn is_read_only(self) -> bool {
        match self.risk() {
            Risk::Read => true,
            Risk::Change | Risk::High => false,
        }
    }

    /// Approval lifts a question but never a denial.
    pub(super) fn admission(self, (judgement, risk): (Judgement, Risk)) -> Admission {
        match (self, judgement) {
            (_, Judgement::Deny(reason)) => Admission::Deny(reason),
            (Self::Approval { up_to }, Judgement::Allow | Judgement::Ask(_)) if risk <= up_to => {
                Admission::Admit
            }
            (Self::Approval { .. }, Judgement::Allow | Judgement::Ask(_)) => {
                Admission::Ask(WhyAsked::MoreThanItSeemed)
            }
            (Self::Rules { .. }, Judgement::Ask(reason)) => Admission::Ask(WhyAsked::Rule(reason)),
            (Self::Rules { .. }, Judgement::Allow) if self.is_read_only() && risk > Risk::Read => {
                Admission::Ask(WhyAsked::MoreThanItSeemed)
            }
            (Self::Rules { .. }, Judgement::Allow) => Admission::Admit,
        }
    }

    pub(super) fn may_change(self, operation: &Operation) -> bool {
        match operation.risk {
            Risk::Change | Risk::High => true,
            // Only a read-only run makes the server stop what such a read may do.
            Risk::Read => !self.is_read_only() && operation.traits.contains(&Trait::HiddenEffects),
        }
    }
}
