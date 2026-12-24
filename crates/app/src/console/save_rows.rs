use std::{env, num::NonZeroU64, path::PathBuf, sync::Arc};

use datawicket_core::{connection::Connection, engine::Limits};
use gpui::{Context, Window};
use tokio::sync::{oneshot::error::RecvError, watch};

use super::{
    Console, Page,
    access::{Run, is_same_place},
    export::{ExportError, Target},
    problem::Problem,
    run::TIME_LIMIT,
    runner::Export,
    words::{count, title_of},
    work::{Start, Work, WorkKind},
};
use crate::grid::RowFormat;

const EVERY_ROW: Limits = Limits {
    rows: NonZeroU64::MAX,
    bytes: None,
    time: TIME_LIMIT,
};

/// The tab can move to another connection while somebody looks for a folder.
struct Chosen {
    target: Target,
    source: Arc<String>,
    connection: Connection,
}

type Written = Result<Result<u64, ExportError>, RecvError>;

impl Console {
    /// Asks where to, then runs the statement on screen again and writes all of its rows.
    pub(super) fn export(
        &mut self,
        format: &'static dyn RowFormat,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let Some((source, connection)) = self.source_on_screen() else {
            return;
        };
        let title = title_of(self.text(cx)).replace(['/', ':'], "-");
        let name = format!("{title}.{}", format.extension());
        let folder = env::home_dir().unwrap_or_default().join("Downloads");
        let chosen = cx.prompt_for_new_path(&folder, Some(&name));
        cx.spawn_in(window, async move |console, cx| {
            // Nothing was chosen, or the window closed.
            let Ok(Ok(Some(path))) = chosen.await else {
                return;
            };
            let chosen = Chosen {
                target: Target { path, format },
                source,
                connection,
            };
            // The tab was closed.
            console
                .update(cx, |console, cx| console.write_file(chosen, cx))
                .unwrap_or(());
        })
        .detach();
    }

    fn source_on_screen(&self) -> Option<(Arc<String>, Connection)> {
        self.grid()?;
        let shown = self.shown.as_ref()?;
        let Page::Statement(position) = shown.page else {
            return None;
        };
        let statement = shown.results.statements.get(position)?;
        Some((Arc::clone(&statement.source), shown.connection.clone()?))
    }

    fn write_file(&mut self, chosen: Chosen, cx: &mut Context<Self>) {
        let Chosen {
            target,
            source,
            connection,
        } = chosen;
        self.end_work();
        let link = self.link.as_ref();
        let Some(link) = link.filter(|link| is_same_place(&link.connection, &connection)) else {
            self.problem = Some(Problem::other_connection());
            return cx.notify();
        };
        let cancel = link.runner.cancellation();
        let path = target.path.clone();
        let (progress, rows) = watch::channel(0);
        let written = link.runner.export(Export {
            run: Run {
                source,
                limits: EVERY_ROW,
                cancel: cancel.clone(),
            },
            target,
            progress,
        });
        let steps = cx.spawn(async move |console, cx| {
            let ended = (path, written.await);
            // The tab was closed.
            console
                .update(cx, |console, cx| console.end_export(ended, cx))
                .unwrap_or(());
        });
        let start = Start {
            kind: WorkKind::Export(rows),
            cancel,
            steps,
        };
        self.work = Some(Work::start(start, cx));
        cx.notify();
    }

    fn end_export(&mut self, (path, written): (PathBuf, Written), cx: &mut Context<Self>) {
        let was_cancelled = self.work.take().is_some_and(|work| work.is_cancelling());
        match written {
            Ok(Ok(rows)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.exported = Some(format!("Exported {} to {name}", count(rows, "row")));
            }
            Ok(Err(_)) if was_cancelled => {}
            Ok(Err(error)) => self.problem = Some(Problem::of_export(&error)),
            Err(_) => self.problem = Some(Problem::no_answer()),
        }
        cx.notify();
    }
}
