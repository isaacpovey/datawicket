use std::{env, num::NonZeroU64, path::PathBuf, sync::Arc};

use datawicket_core::{connection::ServerConnectionId, engine::Limits};
use datawicket_runtime::ConnectionSettings;
use gpui::{Context, Window};
use tokio::sync::{oneshot::error::RecvError, watch};

use super::{
    Console, Page,
    access::Run,
    export::{ExportError, Subject, Target},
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
struct Origin {
    source: Arc<String>,
    database: Option<String>,
    schema: Option<String>,
    on: Option<ServerConnectionId>,
    connection: ConnectionSettings,
    reads: crate::read_route::ReadRoute,
}

type Written = Result<Result<u64, ExportError>, RecvError>;

impl Console {
    /// Asks where to, then runs what is on screen again and writes everything it gives back. Not
    /// while a run may change data, whose end would go unseen.
    pub(super) fn export(
        &mut self,
        (format, subject): (&'static dyn RowFormat, Subject),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        if self.work.as_ref().is_some_and(Work::may_write) {
            return;
        }
        let Some(origin) = self.origin_on_screen() else {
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
            let target = Target {
                path,
                format,
                subject,
            };
            // The tab was closed.
            console
                .update(cx, |console, cx| console.write_file((target, origin), cx))
                .unwrap_or(());
        })
        .detach();
    }

    fn origin_on_screen(&self) -> Option<Origin> {
        let shown = self.shown.as_ref()?;
        let source = match shown.page {
            Page::Statement(position) => &shown.results.statements.get(position)?.source,
            Page::Value(_) => &shown.source,
            Page::Notices | Page::Errors => return None,
        };
        Some(Origin {
            source: Arc::clone(source),
            database: shown.database.clone(),
            schema: shown.schema.clone(),
            on: shown.on,
            connection: shown.connection.clone()?,
            reads: self.link.as_ref()?.runner.reads,
        })
    }

    fn write_file(&mut self, (target, origin): (Target, Origin), cx: &mut Context<Self>) {
        // Somebody pressed Run while the folder was chosen.
        if self.work.as_ref().is_some_and(Work::may_write) {
            return;
        }
        self.end_work(cx);
        let link = self.link.as_ref();
        let Some(link) = link.filter(|link| {
            link.runner.reads == origin.reads && link.connection.is_same_place(&origin.connection)
        }) else {
            self.say(Problem::other_connection());
            return cx.notify();
        };
        let cancel = link.runner.cancellation();
        let path = target.path.clone();
        let noun = match target.subject {
            Subject::EveryRow => "row",
            Subject::Documents(_) | Subject::Fields(_) => "document",
        };
        let (progress, rows) = watch::channel(0);
        let written = link.runner.export(Export {
            run: Run {
                source: origin.source,
                database: origin.database,
                schema: origin.schema,
                on: origin.on,
                limits: EVERY_ROW,
                cancel: cancel.clone(),
            },
            target,
            progress,
        });
        let steps = cx.spawn(async move |console, cx| {
            let ended = (path, noun, written.await);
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

    fn end_export(
        &mut self,
        (path, noun, written): (PathBuf, &str, Written),
        cx: &mut Context<Self>,
    ) {
        let was_cancelled = self.work.take().is_some_and(|work| work.is_cancelling());
        match written {
            Ok(Ok(rows)) => {
                let name = path.file_name().unwrap_or_default().to_string_lossy();
                self.exported = Some(format!("Exported {} to {name}", count(rows, noun)));
            }
            Ok(Err(_)) if was_cancelled => {}
            Ok(Err(error)) => {
                self.say(Problem::of_export(&error));
            }
            Err(_) => {
                self.say(Problem::no_answer());
            }
        }
        cx.notify();
    }
}
