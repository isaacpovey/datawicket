//! What a request wants to do, in one line.

use datawicket_core::engine::{Matched, Returns};
use datawicket_runtime::{AskedOperation, Known, Moment, OperationPreview, PendingApproval};

use crate::{
    agents::{shortened, visible},
    console::count,
};

/// A name can be as long as the agent likes.
const LONGEST: usize = 140;

/// How much the list of operations says about what will run.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Listing {
    Everything,
    /// A script and what its text names.
    Guess,
}

impl Listing {
    pub fn of(question: &PendingApproval) -> Self {
        match question.complete {
            true => Self::Everything,
            false => Self::Guess,
        }
    }
}

/// Goes after "wants to".
pub fn task((operations, listing): (&[AskedOperation], Listing), returns: Returns) -> String {
    let task = match (operations, listing) {
        ([], _) => "run a query".to_owned(),
        ([script, named @ ..], Listing::Guess) => script_task((script, named), returns),
        (operations, Listing::Everything) => statements_task(operations, returns),
    };
    shortened(&task, LONGEST)
}

/// The same as the title of a row or a notification.
pub fn capitalised(task: &str) -> String {
    let mut rest = task.chars();
    match rest.next() {
        Some(first) => format!("{}{}", first.to_uppercase(), rest.as_str()),
        None => String::new(),
    }
}

/// The number that is right as far as anybody knows.
pub fn exact(asked: &AskedOperation) -> Option<u64> {
    match &asked.preview {
        OperationPreview::Ready(counted) => match counted.preview.matched {
            Matched::Exact(number) => Some(number),
            Matched::WhenCounted(_)
            | Matched::Estimate(_)
            | Matched::Unknown
            | Matched::DependsOnEarlier => None,
        },
        OperationPreview::Awaited
        | OperationPreview::OutOfDate(_)
        | OperationPreview::Failed(_)
        | OperationPreview::NotCounted => None,
    }
}

pub fn unit(returns: Returns) -> &'static str {
    match returns {
        Returns::Rows => "row",
        Returns::Documents => "document",
    }
}

fn statements_task(operations: &[AskedOperation], returns: Returns) -> String {
    let known = operations
        .iter()
        .filter(|it| it.known == Known::FromTheSource);
    let known = known.count();
    let most = operations.iter().map(|it| it.operation.risk).max();
    let mut riskiest = operations
        .iter()
        .filter(|it| Some(it.operation.risk) == most);
    // To name one of several would hide the others.
    let (Some(only), None) = (riskiest.next(), riskiest.next()) else {
        return match known {
            1 => "run a statement".to_owned(),
            _ => format!("run {known} statements"),
        };
    };
    let only = statement_task((&only.operation.summary, exact(only)), returns);
    match known.saturating_sub(1) {
        0 => only,
        1 => format!("{only} and run 1 more statement"),
        others => format!("{only} and run {others} more statements"),
    }
}

/// Engines write what one statement does as a verb and a name, and join several with a comma.
fn statement_task((summary, number): (&str, Option<u64>), returns: Returns) -> String {
    let summary = visible(summary);
    if let Some(names) = summary.strip_prefix("select from ") {
        return format!("read {names}");
    }
    if summary.contains(", ") {
        return summary;
    }
    let rows = match number {
        Some(number) => count(number, unit(returns)),
        None => format!("{}s", unit(returns)),
    };
    if let Some((verbs, name)) = several_changes(&summary) {
        return format!("{verbs} {rows} in {name}");
    }
    let verbs = [
        ("update ", "update", "in"),
        ("delete from ", "delete", "from"),
        ("insert into ", "insert", "into"),
    ];
    let reworded = verbs.iter().find_map(|(start, verb, place)| {
        let name = summary.strip_prefix(start)?;
        Some(format!("{verb} {rows} {place} {name}"))
    });
    reworded.unwrap_or(summary)
}

/// What the summary "insert or update in orders" says it may do, and where. `None` for one of them.
pub fn several_changes(summary: &str) -> Option<(&str, &str)> {
    let (verbs, name) = summary.split_once(" in ")?;
    let mut all = verbs.split(" or ");
    let is_several =
        verbs.contains(" or ") && all.all(|verb| matches!(verb, "insert" | "update" | "delete"));
    is_several.then_some((verbs, name))
}

/// A script is only counted when it is one change that is written out.
fn script_task((script, named): (&AskedOperation, &[AskedOperation]), returns: Returns) -> String {
    let (Some(number), [change]) = (exact(script), named) else {
        return "run a script".to_owned();
    };
    let rows = count(number, unit(returns));
    match change.operation.summary.split_once(' ') {
        Some((method, name)) => format!("run {} on {rows} in {}", visible(method), visible(name)),
        None => format!("run {} on {rows}", visible(&change.operation.summary)),
    }
}

/// Which operations the run came to, and on its own the one it could not go on without.
pub fn while_it_ran(
    (operations, moment): (&[AskedOperation], Moment),
) -> (Vec<usize>, Option<usize>) {
    let needed = match moment {
        Moment::BeforeItRan => None,
        Moment::WhileItRan { needed } => Some(needed),
    };
    let found = operations.iter().enumerate();
    let found = found
        .filter(|(place, asked)| asked.known == Known::FromRunningIt && Some(*place) != needed)
        .map(|(place, _)| place);
    (found.collect(), needed)
}

#[cfg(test)]
pub mod tests {
    use std::collections::BTreeSet;

    use datawicket_core::{
        engine::{Before, EngineError, Preview},
        operation::{Operation, Risk},
    };
    use datawicket_runtime::{Counted, Extent, Sample};
    use time::OffsetDateTime;

    use super::*;

    pub fn asked(summary: &str, preview: OperationPreview) -> AskedOperation {
        AskedOperation {
            operation: Operation {
                summary: summary.to_owned(),
                source: summary.to_owned(),
                risk: match summary.split(' ').next() {
                    Some("select" | "explain") => Risk::Read,
                    Some("drop") => Risk::High,
                    _ => Risk::Change,
                },
                objects: vec![],
                traits: BTreeSet::new(),
            },
            known: Known::FromTheSource,
            extent: Extent::Whole,
            before: Before::OnlyReads,
            preview,
        }
    }

    pub fn counted(matched: Matched) -> Counted {
        Counted {
            preview: Preview::without_rows(matched),
            sample: Sample::Shown,
            at: OffsetDateTime::now_utc(),
        }
    }

    fn ready(number: u64) -> OperationPreview {
        OperationPreview::Ready(counted(Matched::Exact(number)))
    }

    fn uncounted() -> OperationPreview {
        OperationPreview::NotCounted
    }

    #[test]
    fn a_title_has_a_number_only_when_it_is_right() {
        let of = |matched| OperationPreview::Ready(counted(matched));
        for (preview, title) in [
            (ready(1_284), "update 1,284 rows in orders"),
            (ready(1), "update 1 row in orders"),
            (ready(0), "update 0 rows in orders"),
            (of(Matched::WhenCounted(1)), "update rows in orders"),
            (of(Matched::Estimate(1_284)), "update rows in orders"),
            (of(Matched::Unknown), "update rows in orders"),
            (of(Matched::DependsOnEarlier), "update rows in orders"),
            (OperationPreview::Awaited, "update rows in orders"),
            (
                OperationPreview::OutOfDate(counted(Matched::Exact(1_284))),
                "update rows in orders",
            ),
            (
                OperationPreview::Failed(EngineError::Lost),
                "update rows in orders",
            ),
            (uncounted(), "update rows in orders"),
        ] {
            let operations = [asked("update orders", preview)];
            let task = task((&operations, Listing::Everything), Returns::Rows);
            assert_eq!(task, title);
        }
    }

    #[test]
    fn a_statement_is_told_in_plain_words() {
        for (summary, preview, title) in [
            ("delete from orders", ready(3), "delete 3 rows from orders"),
            ("insert into orders", ready(2), "insert 2 rows into orders"),
            (
                "insert or update in orders",
                ready(2),
                "insert or update 2 rows in orders",
            ),
            (
                "update or delete in shop.orders",
                uncounted(),
                "update or delete rows in shop.orders",
            ),
            (
                "delete from \"a or b in c\"",
                uncounted(),
                "delete rows from \"a or b in c\"",
            ),
            ("select from customers", uncounted(), "read customers"),
            ("select from a, b", uncounted(), "read a, b"),
            ("drop index carts_idx", uncounted(), "drop index carts_idx"),
            (
                "run SQL that DataWicket cannot read",
                uncounted(),
                "run SQL that DataWicket cannot read",
            ),
            // The number would be of only one of them.
            (
                "delete from orders, call evil",
                ready(3),
                "delete from orders, call evil",
            ),
            (
                "drop table a\u{202e}b",
                uncounted(),
                "drop table a<U+202E>b",
            ),
        ] {
            let operations = [asked(summary, preview)];
            let task = task((&operations, Listing::Everything), Returns::Rows);
            assert_eq!(task, title);
        }
    }

    #[test]
    fn the_riskiest_of_several_statements_is_named() {
        let read = || asked("select from a", uncounted());
        let update = || asked("update b", ready(5));
        let drop = || asked("drop table c", uncounted());
        for (operations, title) in [
            (vec![], "run a query"),
            (vec![read(), read()], "run 2 statements"),
            (vec![update(), read(), update()], "run 3 statements"),
            (
                vec![read(), update()],
                "update 5 rows in b and run 1 more statement",
            ),
            (
                vec![read(), update(), drop()],
                "drop table c and run 2 more statements",
            ),
        ] {
            let task = task((&operations, Listing::Everything), Returns::Rows);
            assert_eq!(task, title);
        }
    }

    #[test]
    fn a_statement_that_did_more_than_it_seemed_is_one_statement() {
        let read = asked("select from f", uncounted());
        let change = AskedOperation {
            known: Known::FromRunningIt,
            ..asked("update b", uncounted())
        };
        for (operations, title) in [
            (vec![read.clone(), change.clone()], "update rows in b"),
            (vec![read, change.clone(), change], "run a statement"),
        ] {
            let task = task((&operations, Listing::Everything), Returns::Rows);
            assert_eq!(task, title);
        }
    }

    #[test]
    fn what_a_run_needs_now_is_apart_from_what_it_found_before() {
        let found = |summary| AskedOperation {
            known: Known::FromRunningIt,
            ..asked(summary, uncounted())
        };
        let operations = [
            asked("script", uncounted()),
            asked("drop carts", uncounted()),
            found("updateMany carts"),
            found("deleteMany events"),
        ];
        for (moment, expected) in [
            (Moment::BeforeItRan, (vec![2, 3], None)),
            (Moment::WhileItRan { needed: 3 }, (vec![2], Some(3))),
            (Moment::WhileItRan { needed: 1 }, (vec![2, 3], Some(1))),
        ] {
            assert_eq!(while_it_ran((&operations, moment)), expected);
        }
    }

    #[test]
    fn a_script_is_not_called_by_what_it_names() {
        let named = |summary| asked(summary, uncounted());
        for (preview, names, title) in [
            (uncounted(), vec![], "run a script"),
            (uncounted(), vec!["updateMany carts"], "run a script"),
            (
                ready(12),
                vec!["updateMany carts"],
                "run updateMany on 12 documents in carts",
            ),
            (
                ready(1),
                vec![r#"deleteOne "a \"b""#],
                r#"run deleteOne on 1 document in "a \"b""#,
            ),
            (
                ready(12),
                vec!["updateMany carts", "drop carts"],
                "run a script",
            ),
        ] {
            let script = asked("script", preview);
            let operations: Vec<_> = [script]
                .into_iter()
                .chain(names.into_iter().map(named))
                .collect();
            let task = task((&operations, Listing::Guess), Returns::Documents);
            assert_eq!(task, title);
        }
    }

    #[test]
    fn two_long_names_do_not_look_the_same() {
        let long = |end: &str| format!("drop table {}{end}", "a".repeat(400));
        let title = |end: &str| {
            let operations = [asked(&long(end), uncounted())];
            task((&operations, Listing::Everything), Returns::Rows)
        };
        assert!(title("_old").chars().count() < 200);
        assert_ne!(title("_old"), title("_new"));
        assert_eq!(capitalised("read orders"), "Read orders");
    }
}
