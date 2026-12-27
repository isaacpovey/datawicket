//! What a table, collection, view or function is made of.

mod ask;
mod content;
mod diagram;
mod diagram_view;
mod facts;
mod keys;
mod list_view;
mod listing;
mod panel;
mod schema;
mod segments;
#[cfg(test)]
mod tests;
mod trouble;
mod view;
mod words;

use std::time::{Duration, Instant};

use datawicket_core::{
    browse::Condition,
    catalog::{ObjectKind, ObjectRef},
};
use datawicket_runtime::ConnectionSettings;
use gpui::{
    App, AppContext, ClipboardItem, Context, Entity, EventEmitter, FocusHandle, ListAlignment,
    ListState, ScrollStrategy, SharedString, Subscription, Task, UniformListScrollHandle, Window,
    px,
};
use gpui_component::input::{EditorState, InputEvent, InputState, Search};
use tokio::task::JoinError;

use self::{
    ask::Asked,
    content::Content,
    listing::{Listing, Row},
};
pub use self::{
    content::{Page, pages},
    keys::{highlighting, shortcuts},
    segments::{Segment, segments},
    trouble::{Remedy, SigningIn, Trouble, trouble_view},
};
use crate::{
    console::SHOWN_AFTER,
    palette::{OpenAs, OpenFound, Target},
    read_route::AskError,
    search_list::Step,
    services::{KnownConnection, Services},
};

/// How long the word "Copied" stays.
const NOTE_TIME: Duration = Duration::from_secs(2);

pub struct Structure {
    services: Services,
    /// As it was when the tab last asked it something. What is shown came from there.
    connection: ConnectionSettings,
    object: ObjectRef,
    shown: Option<Listing>,
    /// The page to start on, when there is one like that.
    wanted: Option<Page>,
    /// Why there is nothing newer to show.
    trouble: Option<Trouble>,
    not_copied: Option<Trouble>,
    loading: Option<Loading>,
    signing_in: Option<SigningIn>,
    copying: Copying,
    search: Entity<InputState>,
    search_box: SearchBox,
    /// The definition or source. It can be selected, but not changed.
    text: Entity<EditorState>,
    list: FocusHandle,
    scroll: UniformListScrollHandle,
    /// The rows of the panel beside a table.
    panel: ListState,
    _subscriptions: [Subscription; 2],
}

struct Loading {
    started: Instant,
    _work: Task<()>,
    _shown_later: Task<()>,
}

enum Copying {
    Nothing,
    Asking {
        _work: Task<()>,
    },
    /// Until the note about it goes away.
    Copied {
        _until: Task<()>,
    },
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SearchBox {
    Shown,
    Hidden,
}

impl EventEmitter<OpenFound> for Structure {}

/// Asks for the rows that meet all of these, in the other part of the tab.
pub struct ShowRows(pub Vec<Condition>);

impl EventEmitter<ShowRows> for Structure {}

/// Whether there is something to see beside the page, such as the tables that are linked to it.
pub fn has_details(kind: ObjectKind) -> bool {
    match kind {
        ObjectKind::Table | ObjectKind::Collection => true,
        ObjectKind::Database
        | ObjectKind::Schema
        | ObjectKind::View
        | ObjectKind::MaterializedView
        | ObjectKind::Function
        | ObjectKind::Type => false,
    }
}

impl Structure {
    pub fn new(
        (known, object): (&KnownConnection, ObjectRef),
        services: Services,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) -> Self {
        let search = cx.new(|cx| InputState::new(window, cx).placeholder("Search this page"));
        let language = known.engine.descriptor().language;
        let text = cx.new(|cx| {
            EditorState::new(window, cx)
                .language(keys::highlighting(language))
                .searchable(true)
                .folding(false)
                .indent_guides(false)
                .soft_wrap(false)
        });
        let typing = cx.subscribe(&search, |view, _, event: &InputEvent, cx| match event {
            InputEvent::Change => view.filter(cx),
            InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
        });
        let changes = cx.observe(&services.known, |view, _, cx| view.follow_connection(cx));
        let mut view = Self {
            connection: services.known.read(cx).tree.settings(&known.saved),
            services,
            object,
            shown: None,
            wanted: None,
            trouble: None,
            not_copied: None,
            loading: None,
            signing_in: None,
            copying: Copying::Nothing,
            search,
            search_box: SearchBox::Hidden,
            text,
            list: cx.focus_handle().tab_stop(true),
            scroll: UniformListScrollHandle::new(),
            panel: ListState::new(0, ListAlignment::Top, px(200.)),
            _subscriptions: [typing, changes],
        };
        view.load((window, cx));
        view
    }

    fn known<'a>(&self, cx: &'a App) -> Option<&'a KnownConnection> {
        self.services.known.read(cx).find(self.connection.writer.id)
    }

    fn name(&self) -> SharedString {
        self.object.path.last().map(words::line).unwrap_or_default()
    }

    fn asked(&self) -> Asked {
        Asked {
            connections: self.services.connections.clone(),
            connection: self.connection.clone(),
            object: self.object.clone(),
        }
    }

    /// Asks again. What is there stays until the answer comes.
    fn load(&mut self, (window, cx): (&mut Window, &mut Context<Self>)) {
        let Some(settings) = self
            .services
            .known
            .read(cx)
            .settings(self.connection.writer.id)
        else {
            return;
        };
        self.connection = settings;
        let loading = self.services.bridge.run(self.asked().content());
        let work = cx.spawn_in(window, async move |view, cx| {
            let loaded = loading.await;
            // The tab may be closed by now.
            view.update_in(cx, |view, window, cx| {
                view.finish_loading(loaded, (window, cx));
            })
            .unwrap_or(());
        });
        self.loading = Some(Loading {
            started: Instant::now(),
            _work: work,
            _shown_later: cx.spawn(async move |view, cx| {
                cx.background_executor().timer(SHOWN_AFTER).await;
                view.update(cx, |_, cx| cx.notify()).unwrap_or(());
            }),
        });
        cx.notify();
    }

    fn finish_loading(
        &mut self,
        loaded: Result<Result<Content, AskError>, JoinError>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.loading = None;
        self.not_copied = None;
        self.trouble = match loaded {
            Ok(Ok(content)) => {
                self.show(content, (window, cx));
                None
            }
            Ok(Err(error)) => Some(Trouble::of("It could not be read", &error)),
            Err(panic) => Some(Trouble::failed("It could not be read", &panic.to_string())),
        };
        cx.notify();
    }

    fn show(&mut self, content: Content, (window, cx): (&mut Window, &mut Context<Self>)) {
        let source = SharedString::from(content.answer.source.clone().unwrap_or_default());
        self.text.update(cx, |text, cx| {
            // Setting it again would lose what is selected in it.
            if text.value() != source {
                text.set_value(source, window, cx);
            }
        });
        match &mut self.shown {
            Some(shown) => shown.replace(content),
            None => {
                let mut listing = Listing::new(content);
                listing.search(&self.search.read(cx).value());
                let wanted = self.wanted.take();
                if let Some(page) = wanted.filter(|it| listing.content.pages.contains(it)) {
                    listing.turn_to(page);
                }
                self.shown = Some(listing);
                if self.list.is_focused(window) {
                    self.take_keyboard(window, cx);
                }
            }
        }
        self.listed_again();
    }

    /// The panel measures its rows once, and these are others.
    fn listed_again(&self) {
        let constraints = self.shown.as_ref().map_or(0, |it| it.constraints.len());
        self.panel.reset(panel::rows(constraints));
    }

    /// Nothing is asked again on its own. What came from the settings before is no longer true.
    fn follow_connection(&mut self, cx: &mut Context<Self>) {
        cx.notify();
        self.trouble = match self
            .services
            .known
            .read(cx)
            .settings(self.connection.writer.id)
        {
            Some(now) if self.connection.is_same_place(&now) => return,
            Some(_) => Some(Trouble::connection_changed()),
            None => Some(Trouble::connection_deleted()),
        };
        self.shown = None;
        self.loading = None;
        self.signing_in = None;
        self.not_copied = None;
        self.copying = Copying::Nothing;
    }

    fn put_right(&mut self, remedy: &Remedy, (window, cx): (&mut Window, &mut Context<Self>)) {
        match remedy {
            Remedy::LoadAgain | Remedy::Reconnect => self.load((window, cx)),
            Remedy::CopyAgain => self.copy_as_sql(cx),
            Remedy::SignInToAws(profile) => self.sign_in_to_aws(profile, (window, cx)),
            Remedy::CancelSignIn => self.cancel_sign_in(cx),
        }
    }

    /// In the browser. Asks the server again afterwards.
    fn sign_in_to_aws(&mut self, profile: &str, (window, cx): (&mut Window, &mut Context<Self>)) {
        let signing_in = (self.services.sign_in_to_aws)(profile.to_owned());
        let signing_in = self.services.bridge.run(signing_in);
        let work = cx.spawn_in(window, async move |view, cx| {
            let signed_in = match signing_in.await {
                Ok(result) => result.map_err(|error| error.to_string()),
                Err(panic) => Err(panic.to_string()),
            };
            // The tab may be closed by now.
            view.update_in(cx, |view, window, cx| {
                view.finish_signing_in(signed_in, (window, cx));
            })
            .unwrap_or(());
        });
        self.signing_in = Some(SigningIn::new(profile, work));
        cx.notify();
    }

    fn cancel_sign_in(&mut self, cx: &mut Context<Self>) {
        self.signing_in = None;
        cx.notify();
    }

    fn finish_signing_in(
        &mut self,
        signed_in: Result<(), String>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.signing_in = None;
        cx.notify();
        match signed_in {
            Ok(()) => self.load((window, cx)),
            Err(reason) => {
                // Its answer would only say again that the session has expired.
                self.loading = None;
                self.trouble = Some(Trouble::failed("Could not sign in to AWS", &reason));
            }
        }
    }

    /// What is on the page when it has the source, or else what the server makes of the table.
    fn copy_as_sql(&mut self, cx: &mut Context<Self>) {
        let source = self.shown.as_ref().map(|it| &it.content.answer.source);
        if let Some(Some(source)) = source {
            return self.finish_copying(source.clone(), cx);
        }
        let asking = self.services.bridge.run(self.asked().source());
        let work = cx.spawn(async move |view, cx| {
            let answer = asking.await;
            view.update(cx, |view, cx| {
                let trouble = match answer {
                    Ok(Ok(Some(source))) => return view.finish_copying(source, cx),
                    Ok(Ok(None)) => Trouble::has_no_source(&view.name()),
                    Ok(Err(error)) => Trouble::of("Nothing was copied", &error),
                    Err(panic) => Trouble::failed("Nothing was copied", &panic.to_string()),
                };
                view.copying = Copying::Nothing;
                view.not_copied = Some(trouble.about_copying());
                cx.notify();
            })
            .unwrap_or(());
        });
        self.copying = Copying::Asking { _work: work };
        cx.notify();
    }

    fn finish_copying(&mut self, source: String, cx: &mut Context<Self>) {
        cx.write_to_clipboard(ClipboardItem::new_string(source));
        self.not_copied = None;
        let until = cx.spawn(async move |view, cx| {
            cx.background_executor().timer(NOTE_TIME).await;
            view.update(cx, |view, cx| {
                view.copying = Copying::Nothing;
                cx.notify();
            })
            .unwrap_or(());
        });
        self.copying = Copying::Copied { _until: until };
        cx.notify();
    }

    fn page(&self) -> Option<Page> {
        Some(self.shown.as_ref()?.page)
    }

    pub fn turn_to(&mut self, page: Page, (window, cx): (&mut Window, &mut Context<Self>)) {
        match &mut self.shown {
            Some(shown) => shown.turn_to(page),
            None => self.wanted = Some(page),
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.take_keyboard(window, cx);
        cx.notify();
    }

    /// Gives the keyboard to what is on the page.
    pub fn take_keyboard(&self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page().is_some_and(Page::is_text) {
            true => self.text.update(cx, |text, cx| text.focus(window, cx)),
            false => self.list.focus(window, cx),
        }
    }

    fn filter(&mut self, cx: &mut Context<Self>) {
        let typed = self.search.read(cx).value();
        if let Some(shown) = &mut self.shown {
            shown.search(&typed);
        }
        self.scroll.scroll_to_item(0, ScrollStrategy::Top);
        self.listed_again();
        cx.notify();
    }

    /// A definition is searched by its editor, which goes from one place to the next.
    fn find(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        match self.page() {
            None => {}
            Some(page) if page.is_text() => {
                self.take_keyboard(window, cx);
                cx.defer_in(window, |_, window, cx| {
                    window.dispatch_action(Box::new(Search), cx);
                });
            }
            Some(_) => {
                self.search_box = SearchBox::Shown;
                self.search
                    .update(cx, |search, cx| search.focus(window, cx));
                cx.notify();
            }
        }
    }

    fn stop_searching(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        self.search_box = SearchBox::Hidden;
        self.search
            .update(cx, |search, cx| search.set_value("", window, cx));
        self.filter(cx);
        self.take_keyboard(window, cx);
    }

    fn step(&mut self, step: Step, cx: &mut Context<Self>) {
        let Some(shown) = &mut self.shown else {
            return;
        };
        shown.step(step);
        if let Some(position) = shown.position() {
            self.scroll
                .scroll_to_item(position, ScrollStrategy::Nearest);
        }
        cx.notify();
    }

    fn select(&mut self, row: Row, cx: &mut Context<Self>) {
        if let Some(shown) = &mut self.shown {
            shown.select(row);
            cx.notify();
        }
    }

    /// What the selected column points to.
    fn open_linked(&self, cx: &mut Context<Self>) {
        let linked = self.shown.as_ref().and_then(Listing::points_to);
        if let Some(object) = linked {
            self.open(object.clone(), cx);
        }
    }

    fn open(&self, object: ObjectRef, cx: &mut Context<Self>) {
        cx.emit(OpenFound {
            target: Target::Object(self.connection.writer.id, object),
            open_as: OpenAs::Structure,
        });
    }

    /// Something that ends sooner would only flicker.
    fn is_waiting(&self) -> bool {
        self.loading
            .as_ref()
            .is_some_and(|loading| loading.started.elapsed() >= SHOWN_AFTER)
    }
}
