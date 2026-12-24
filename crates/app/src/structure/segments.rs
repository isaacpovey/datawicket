use datawicket_core::catalog::ObjectKind;
use datawicket_ui::SegmentedControl;
use gpui::{App, Window};

use super::content::Page;
use crate::sidebar::holds_rows;

/// What a tab about a table or collection can show.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Segment {
    Rows,
    Page(Page),
}

/// The same in each part of the tab. `None` when there is nothing to choose between.
pub fn segments(
    (kind, pages, selected): (ObjectKind, &[Page], Segment),
    on_select: impl Fn(&Segment, &mut Window, &mut App) + 'static,
) -> Option<SegmentedControl<Segment>> {
    let rows = holds_rows(kind).then_some(Segment::Rows);
    let pages = pages.iter().copied().map(Segment::Page);
    let all: Vec<_> = rows.into_iter().chain(pages).collect();
    let control = SegmentedControl::new("segments", selected);
    (all.len() > 1).then(|| {
        let control = all.into_iter().fold(control, |control, segment| {
            control.segment(segment, label(kind, segment))
        });
        control.on_select(on_select)
    })
}

fn label(kind: ObjectKind, segment: Segment) -> &'static str {
    match segment {
        Segment::Page(page) => page.label(),
        Segment::Rows if kind == ObjectKind::Collection => "Documents",
        Segment::Rows => "Data",
    }
}
