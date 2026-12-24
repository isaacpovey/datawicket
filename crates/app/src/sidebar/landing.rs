use datawicket_core::connection::FolderId;
use datawicket_store::{Item, MoveItem};

use super::rows::Fold;
use crate::saved_tree::{Entry, SavedTree};

/// The part of a row something is held over.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Zone {
    Before,
    /// Only a folder has one.
    Into,
    After,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Direction {
    Up,
    Down,
}

impl Zone {
    /// `folder` is how the row is folded, if it is a folder. `fraction` is how far down the row
    /// the pointer is, from 0 to 1.
    pub fn over(folder: Option<Fold>, fraction: f32) -> Self {
        let (before, into) = match folder {
            None => (0.5, 0.5),
            Some(Fold::Collapsed) => (0.25, 0.75),
            // What is below the row is in the folder, so it cannot mean "after" it.
            Some(Fold::Open) => (0.25, 1.),
        };
        if fraction < before {
            Self::Before
        } else if fraction < into {
            Self::Into
        } else {
            Self::After
        }
    }
}

/// Where something dropped on a row goes. `None` when it cannot go there or is there already.
pub fn dropped(saved: &SavedTree, item: Item, (target, zone): (Item, Zone)) -> Option<MoveItem> {
    if item == target {
        return None;
    }
    let to = match (target, zone) {
        (Item::Folder(folder), Zone::Into) => last_in(saved, (item, Some(folder))),
        (Item::Connection(_), Zone::Into) | (_, Zone::After) => beside(saved, item, (target, 1))?,
        (_, Zone::Before) => beside(saved, item, (target, 0))?,
    };
    changing(saved, to)
}

/// The end of a folder, or of the top level.
pub fn moved_into(saved: &SavedTree, (item, folder): (Item, Option<FolderId>)) -> Option<MoveItem> {
    changing(saved, last_in(saved, (item, folder)))
}

/// One place up or down. The first and last leave their folder.
pub fn stepped(saved: &SavedTree, (item, direction): (Item, Direction)) -> Option<MoveItem> {
    let folder = saved.folder_of(item)?;
    let position = position_of(saved, (item, folder))?;
    let next = match direction {
        Direction::Up => position.checked_sub(1),
        Direction::Down => Some(position + 1).filter(|next| *next < saved.inside(folder).len()),
    };
    match (next, folder) {
        (Some(position), _) => Some(place(item, (folder, position))),
        (None, None) => None,
        (None, Some(folder)) => {
            let offset = match direction {
                Direction::Up => 0,
                Direction::Down => 1,
            };
            beside(saved, item, (Item::Folder(folder), offset))
        }
    }
}

fn last_in(saved: &SavedTree, (item, folder): (Item, Option<FolderId>)) -> MoveItem {
    place(item, (folder, others(saved, (item, folder)).count()))
}

fn beside(saved: &SavedTree, item: Item, (target, offset): (Item, usize)) -> Option<MoveItem> {
    let folder = saved.folder_of(target)?;
    let position = others(saved, (item, folder)).position(|other| other == target)?;
    Some(place(item, (folder, position + offset)))
}

fn changing(saved: &SavedTree, to: MoveItem) -> Option<MoveItem> {
    let is_in_itself = match to.item {
        Item::Folder(id) => saved.is_within(to.folder, id),
        Item::Connection(_) => false,
    };
    let is_there = saved.folder_of(to.item)? == to.folder
        && position_of(saved, (to.item, to.folder))
            .is_some_and(|position| place(to.item, (to.folder, position)) == to);
    (!is_in_itself && !is_there).then_some(to)
}

/// What the store counts positions among.
fn others(
    saved: &SavedTree,
    (item, folder): (Item, Option<FolderId>),
) -> impl Iterator<Item = Item> {
    saved
        .inside(folder)
        .into_iter()
        .map(Entry::item)
        .filter(move |other| *other != item)
        .collect::<Vec<_>>()
        .into_iter()
}

fn position_of(saved: &SavedTree, (item, folder): (Item, Option<FolderId>)) -> Option<usize> {
    saved
        .inside(folder)
        .into_iter()
        .position(|entry| entry.item() == item)
}

fn place(item: Item, (folder, position): (Option<FolderId>, usize)) -> MoveItem {
    MoveItem {
        item,
        folder,
        // Past the end means last, so a position too large for the store is still right.
        position: i64::try_from(position).unwrap_or(i64::MAX),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::test_world::outline::{named, tree};

    const SAVED: &str = "
a
shop/
  b
  inner/
    c
  d
e
";

    /// The name of the folder, and the position in it.
    fn place_of(saved: &SavedTree, to: Option<MoveItem>) -> Option<(&str, i64)> {
        let to = to?;
        let folder = to.folder.and_then(|id| saved.folder(id));
        Some((folder.map_or("", |folder| &folder.name), to.position))
    }

    #[test]
    fn something_dropped_lands_where_the_line_was() {
        let saved = tree(SAVED);
        for (item, target, zone, expected) in [
            ("a", "e", Zone::Before, Some(("", 1))),
            ("a", "e", Zone::After, Some(("", 2))),
            ("a", "shop", Zone::After, Some(("", 1))),
            ("a", "shop", Zone::Into, Some(("shop", 3))),
            ("a", "c", Zone::Before, Some(("inner", 0))),
            ("e", "a", Zone::After, Some(("", 1))),
            ("inner", "a", Zone::Before, Some(("", 0))),
            ("b", "shop", Zone::Into, Some(("shop", 2))),
            ("b", "d", Zone::After, Some(("shop", 2))),
            ("shop", "e", Zone::After, Some(("", 2))),
            // It is there already.
            ("a", "shop", Zone::Before, None),
            ("d", "shop", Zone::Into, None),
            ("c", "inner", Zone::Into, None),
            ("a", "a", Zone::After, None),
            // A folder cannot be in itself.
            ("shop", "shop", Zone::Into, None),
            ("shop", "inner", Zone::Into, None),
            ("shop", "c", Zone::Before, None),
            ("shop", "b", Zone::After, None),
        ] {
            let to = dropped(&saved, named(&saved, item), (named(&saved, target), zone));
            assert_eq!(place_of(&saved, to), expected, "{item} {zone:?} {target}");
        }
    }

    #[test]
    fn a_step_past_the_edge_leaves_the_folder() {
        let saved = tree(SAVED);
        for (item, direction, expected) in [
            ("a", Direction::Down, Some(("", 1))),
            ("a", Direction::Up, None),
            ("e", Direction::Up, Some(("", 1))),
            ("e", Direction::Down, None),
            ("inner", Direction::Up, Some(("shop", 0))),
            ("b", Direction::Up, Some(("", 1))),
            ("d", Direction::Down, Some(("", 2))),
            ("c", Direction::Up, Some(("shop", 1))),
            ("c", Direction::Down, Some(("shop", 2))),
        ] {
            let to = stepped(&saved, (named(&saved, item), direction));
            assert_eq!(place_of(&saved, to), expected, "{item} {direction:?}");
        }
    }

    #[test]
    fn only_a_folder_takes_something_in() {
        let folded = Some(Fold::Collapsed);
        let open = Some(Fold::Open);
        for (folder, fraction, expected) in [
            (None, 0.4, Zone::Before),
            (None, 0.6, Zone::After),
            (folded, 0.1, Zone::Before),
            (folded, 0.5, Zone::Into),
            (folded, 0.9, Zone::After),
            (open, 0.1, Zone::Before),
            (open, 0.9, Zone::Into),
        ] {
            assert_eq!(Zone::over(folder, fraction), expected);
        }
    }
}
