use datawicket_runtime::AgentAccess;

/// Menus that are longer than the screen are hard to use.
const MOST_APPROVALS: usize = 10;

/// What the menu holds, from the top.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Item {
    Approval {
        id: String,
        label: String,
    },
    /// How many are not in the menu.
    MoreApprovals(usize),
    Words(&'static str),
    Separator,
    Open,
    Pause,
    Resume,
    Quit,
}

/// `access` is `None` when it cannot be read. Pausing has to work then too.
pub fn items((approvals, access): (&[(String, String)], Option<AgentAccess>)) -> Vec<Item> {
    let shown = approvals.iter().take(MOST_APPROVALS);
    let shown = shown.map(|(id, label)| Item::Approval {
        id: id.clone(),
        label: label.clone(),
    });
    let rest = match approvals.len() {
        0 => Some(Item::Words("No approvals waiting")),
        waiting if waiting > MOST_APPROVALS => Some(Item::MoreApprovals(waiting - MOST_APPROVALS)),
        _ => None,
    };
    let pause = match access {
        Some(AgentAccess::Paused) => Item::Resume,
        Some(AgentAccess::On) | None => Item::Pause,
    };
    shown
        .chain(rest)
        .chain([
            Item::Separator,
            Item::Open,
            pause,
            Item::Separator,
            Item::Quit,
        ])
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn approvals(count: usize) -> Vec<(String, String)> {
        let approvals = (1..=count).map(|it| (format!("approval-{it}"), format!("Read {it}")));
        approvals.collect()
    }

    #[test]
    fn what_waits_is_at_the_top() {
        let items = items((&approvals(2), Some(AgentAccess::On)));
        let approval = |number| Item::Approval {
            id: format!("approval-{number}"),
            label: format!("Read {number}"),
        };
        let expected = [
            approval(1),
            approval(2),
            Item::Separator,
            Item::Open,
            Item::Pause,
            Item::Separator,
            Item::Quit,
        ];
        assert_eq!(items, expected);
    }

    #[test]
    fn a_long_list_says_how_much_is_missing() {
        for (count, shown, last) in [
            (0, 0, Item::Words("No approvals waiting")),
            (10, 10, Item::Separator),
            (13, 10, Item::MoreApprovals(3)),
        ] {
            let items = items((&approvals(count), None));
            assert_eq!(items[shown], last);
        }
    }

    #[test]
    fn agents_can_be_paused_unless_they_are() {
        for (access, expected) in [
            (Some(AgentAccess::On), Item::Pause),
            (None, Item::Pause),
            (Some(AgentAccess::Paused), Item::Resume),
        ] {
            assert!(items((&[], access)).contains(&expected));
        }
    }
}
