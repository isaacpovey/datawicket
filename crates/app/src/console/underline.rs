use std::ops::Range;

use gpui::{Context, SharedString};
use gpui_component::{
    highlighter::{Diagnostic, DiagnosticSeverity},
    input::RopeExt,
};

use super::{Console, grouped};
use crate::{complete::Hint, grid::one_line};

/// Where the last run went wrong, until the text changes.
pub(super) struct Failed {
    /// In bytes.
    pub range: Range<usize>,
    pub message: SharedString,
}

impl Console {
    /// The error and the hints together, because the editor only has one set of lines.
    pub(super) fn underline(&self, cx: &mut Context<Self>) {
        let hints = self.completion.read(cx).hints().clone();
        let failed = self.failed.iter().map(|failed| {
            let message = failed.message.clone();
            (&failed.range, message, DiagnosticSeverity::Error)
        });
        let unseen = hints.iter().map(|hint| {
            let message = never_seen(hint).into();
            (&hint.range, message, DiagnosticSeverity::Hint)
        });
        let mut lines: Vec<_> = failed.chain(unseen).collect();
        // The editor looks for them in this order.
        lines.sort_by_key(|(range, ..)| range.start);
        self.editor.update(cx, |editor, cx| {
            let text = editor.text().clone();
            let Some(diagnostics) = editor.diagnostics_mut() else {
                return;
            };
            diagnostics.reset(&text);
            for (range, message, severity) in lines {
                let range =
                    text.offset_to_position(range.start)..text.offset_to_position(range.end);
                diagnostics.push(Diagnostic::new(range, message).with_severity(severity));
            }
            cx.notify();
        });
    }
}

fn never_seen(hint: &Hint) -> String {
    let name = code(&hint.name);
    let (documents, collection) = (
        grouped(hint.origin.documents),
        code(&hint.origin.collection),
    );
    // Not that none of them has it, because a stage of a pipeline can have left it out
    let unseen = format!("Going by {documents} sampled {collection}, there is no {name} here.");
    match &hint.nearest {
        Some(nearest) => format!("{unseen} Did you mean {}?", code(nearest)),
        None => unseen,
    }
}

/// The editor shows Markdown, and names come from the database. Nothing in code is a link.
fn code(name: &str) -> String {
    format!("`{}`", one_line(name).replace('`', "'"))
}
