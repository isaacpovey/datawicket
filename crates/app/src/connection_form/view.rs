use std::iter;

use datawicket_core::{
    connection::{Environment, FolderId, SignInKind},
    engine::IamRegion,
};
use datawicket_ui::{
    ActiveTokens, Availability, Button, ButtonKind, ErrorState, Icon, IconName, Logo, PickerChip,
    SegmentedControl, StatusRow, title,
};
use gpui::{
    AnyElement, App, Context, Div, Entity, InteractiveElement, IntoElement, ParentElement, Pixels,
    Render, SharedString, StatefulInteractiveElement, Styled, Window, div, prelude::FluentBuilder,
    px,
};
use gpui_component::menu::{DropdownMenu, PopupMenuItem};
use time::OffsetDateTime;

use super::{
    CONTEXT, ConnectionForm, Subject,
    choices::environment_label,
    draft::Picked,
    fields::{full_width, labelled},
    running::Endpoint,
    steps::Moment,
    trouble::{Remedy, Trouble, alternatives, url_advice},
};
use crate::{
    actions::Save,
    shell::{Content, View},
};

pub(super) const GAP: Pixels = px(14.);
/// The one from [`super::shortcuts`].
const SAVE_SHORTCUT: &str = "⌘↵";

impl Render for ConnectionForm {
    fn render(&mut self, _: &mut Window, cx: &mut Context<Self>) -> impl IntoElement {
        let column = div()
            .w_full()
            .max_w(px(600.))
            .pt(px(28.))
            .pb(px(40.))
            .flex()
            .flex_col()
            .child(self.heading(cx))
            .child(self.address(cx))
            .child(self.settings(cx))
            .child(div().mt(px(16.)).h(px(1.)).bg(cx.tokens().line))
            .child(self.results(cx))
            .child(self.actions(cx));
        div()
            .id("connection form")
            .key_context(CONTEXT)
            .on_action(cx.listener(|form, _: &Save, window, cx| form.save(window, cx)))
            .size_full()
            .track_scroll(&self.scroll)
            .overflow_y_scroll()
            .px(px(24.))
            .flex()
            .flex_col()
            .items_center()
            .child(column)
    }
}

impl ConnectionForm {
    fn heading(&self, cx: &Context<Self>) -> Div {
        let names: Vec<_> = self
            .services
            .engines
            .engines()
            .iter()
            .map(|engine| engine.descriptor().name.to_owned())
            .collect();
        let hint = format!(
            "Paste a {} URL, or fill in the fields.",
            alternatives(&names)
        );
        div()
            .pb(px(16.))
            .child(title(self.name()).truncate())
            .child(div().pt(px(2.)).text_color(cx.tokens().muted).child(hint))
    }

    fn name(&self) -> SharedString {
        match self.subject {
            Subject::New(_) => "New connection".into(),
            Subject::Saved(_) => format!("Edit {}", self.original.name).into(),
        }
    }

    fn address(&self, cx: &mut Context<Self>) -> Div {
        let form = cx.weak_entity();
        let logo = Logo::try_from(self.draft.picked.engine.descriptor().logo).ok();
        let input = self
            .text_box((&self.boxes.url, "URL"), cx)
            .min_h(px(40.))
            .on_paste(move |_, _, cx| {
                // The tab was closed.
                form.update(cx, |form, _| form.url.is_pasted = true)
                    .unwrap_or(());
                false
            })
            .when_some(logo.filter(|_| self.url.spec.is_some()), |input, logo| {
                input.prefix(Icon::from(logo))
            });
        let advice = self.url.fault.as_ref().map(|fault| {
            let engines = self.services.engines.engines().iter();
            let engines: Vec<_> = engines.map(|engine| engine.descriptor()).collect();
            div()
                .pt(px(6.))
                .text_color(cx.tokens().red)
                .child(url_advice(fault, &engines))
        });
        div().child(input).children(advice)
    }

    fn settings(&self, cx: &mut Context<Self>) -> Div {
        let fields = self.draft.fields(self.url.spec.as_ref());
        let rows = fields.chunks(2).map(|pair| {
            let cells = pair
                .iter()
                .map(|field| self.field(*field, cx).flex_1().w_0().into_any_element());
            let rest = iter::repeat_with(|| div().flex_1().into_any_element());
            div()
                .flex()
                .gap(GAP)
                .children(cells.chain(rest).take(2).collect::<Vec<_>>())
        });
        let rows: Vec<_> = rows.collect();
        div()
            .pt(GAP)
            .flex()
            .flex_col()
            .gap(GAP)
            .child(self.name_and_folder(cx))
            .children(rows)
            .children(self.routing(cx))
            .child(self.environments(cx))
    }

    fn name_and_folder(&self, cx: &Context<Self>) -> Div {
        let name =
            labelled("Name", None, cx).child(self.text_box((&self.boxes.texts.name, "Name"), cx));
        let folder = labelled("Folder", None, cx).child(full_width(self.folders(cx)));
        div()
            .flex()
            .gap(GAP)
            .child(name.flex_1())
            .child(folder.flex_none().w(px(195.)))
    }

    fn folders(&self, cx: &Context<Self>) -> impl IntoElement + use<> {
        let known = self.services.known.clone();
        let paths = known.read(cx).tree.folder_paths();
        let picked = self.draft.picked.folder;
        let name = paths
            .into_iter()
            .find(|(id, _)| Some(*id) == picked)
            .map_or_else(|| "No folder".to_owned(), |(_, path)| path);
        let name = div().flex_1().min_w_0().truncate().child(name);
        let form = cx.entity();
        PickerChip::new("Folder", name)
            .as_field()
            .dropdown_menu(move |menu, _, cx| {
                let folders = known.read(cx).tree.folder_paths();
                let top = (None, "No folder".to_owned());
                let folders = folders.into_iter().map(|(id, path)| (Some(id), path));
                let items = [top]
                    .into_iter()
                    .chain(folders)
                    .map(|(folder, path)| pick_folder(&form, folder, path));
                items.fold(menu, |menu, item| menu.item(item))
            })
    }

    fn environments(&self, cx: &Context<Self>) -> Div {
        let selected = self.draft.environment();
        let form = cx.entity();
        let control = [
            Environment::Development,
            Environment::Staging,
            Environment::Production,
        ]
        .into_iter()
        .fold(
            SegmentedControl::new("environment", selected).separate(),
            |control, environment| control.segment(environment, environment_label(environment)),
        )
        .on_select(move |environment, window, cx| {
            let environment = Some(*environment);
            form.update(cx, |form, cx| {
                let change = |picked| Picked {
                    environment,
                    ..picked
                };
                form.pick(change, (window, cx));
            });
        });
        let note = match selected {
            Environment::Production => Some("Opens read only"),
            Environment::Staging | Environment::Development => None,
        };
        let note = note.map(|note| div().text_color(cx.tokens().dim).child(note));
        labelled("Environment", None, cx).child(
            div()
                .flex()
                .items_center()
                .gap(GAP)
                .child(control)
                .children(note),
        )
    }

    fn results(&self, cx: &mut Context<Self>) -> Div {
        let lines = self.test.iter().flat_map(|test| {
            test.steps.lines(Moment {
                now: OffsetDateTime::now_utc(),
                waited: test.since.elapsed(),
            })
        });
        let rows: Vec<_> = lines
            .map(|line| {
                let row = StatusRow::new(line.label, line.progress);
                match line.detail {
                    Some(detail) => row.detail(detail),
                    None => row,
                }
            })
            .collect();
        let has_rows = !rows.is_empty();
        let tested = self
            .test
            .as_ref()
            .filter(|_| self.draft.has_reader())
            .map(|test| match test.endpoint {
                Endpoint::Writer => "Writer",
                Endpoint::Reader => "Reader",
            });
        div()
            .when_some(self.trouble.as_ref(), |results, trouble| {
                results.child(div().pt(px(16.)).child(self.trouble_banner(trouble, cx)))
            })
            .when(has_rows, |results| {
                let above = match self.trouble {
                    Some(_) => px(6.),
                    None => px(10.),
                };
                results.child(div().pt(above).children(tested).children(rows))
            })
    }

    fn trouble_banner(&self, trouble: &Trouble, cx: &Context<Self>) -> ErrorState {
        let banner = ErrorState::new(trouble.title.clone(), trouble.message.clone())
            .severity(trouble.severity);
        let Some(remedy) = &trouble.remedy else {
            return banner;
        };
        let is_working = self.work.is_some();
        let label = match remedy {
            Remedy::SignInToAws { .. } if is_working => "Signing in",
            Remedy::SignInToAws { .. } => "Sign in to AWS",
            Remedy::TrustHost(_) => "Trust this server",
            Remedy::UnlockKey(_) => "Unlock key",
            Remedy::CopyCommand(_) => "Copy command",
        };
        let icon = match remedy {
            Remedy::SignInToAws { .. } | Remedy::UnlockKey(_) => IconName::Key,
            Remedy::TrustHost(_) => IconName::Shield,
            Remedy::CopyCommand(_) => IconName::Terminal,
        };
        let passphrase = match remedy {
            Remedy::UnlockKey(_) => {
                let input = self.text_box((&self.boxes.passphrase, "Passphrase"), cx);
                Some(div().w(px(160.)).child(input))
            }
            Remedy::SignInToAws { .. } | Remedy::TrustHost(_) | Remedy::CopyCommand(_) => None,
        };
        let apply = remedy.clone();
        let button = Button::new(label)
            .kind(ButtonKind::Primary)
            .availability(match is_working {
                true => Availability::Unavailable,
                false => Availability::Available,
            })
            .on_click(cx.listener(move |form, _, window, cx| {
                form.apply(apply.clone(), (window, cx));
            }));
        let action = div()
            .flex_none()
            .flex()
            .gap(px(8.))
            .children(passphrase)
            .child(button);
        banner.icon(icon).action(action)
    }

    fn actions(&self, cx: &Context<Self>) -> Div {
        let label = match (self.is_testing(), &self.test) {
            (true, _) => "Stop testing",
            (false, _) if self.draft.has_reader() => "Test writer",
            (false, Some(_)) => "Test again",
            (false, None) => "Test",
        };
        let test = Button::new(label)
            .track_focus(&self.test_focus)
            .on_click(cx.listener(|form, _, window, cx| match form.is_testing() {
                true => form.forget_test(cx),
                false => form.test(Endpoint::Writer, (window, cx)),
            }));
        let test = div()
            .flex()
            .gap(px(8.))
            .when(self.draft.has_reader() && !self.is_testing(), |row| {
                row.child(Button::new("Test reader").on_click(cx.listener(
                    |form, _, window, cx| {
                        form.test(Endpoint::Reader, (window, cx));
                    },
                )))
            })
            .child(test);
        let has_remedy = self.trouble.as_ref().is_some_and(|it| it.remedy.is_some());
        let save = Button::new("Save and open")
            .kind(match has_remedy {
                true => ButtonKind::Plain,
                false => ButtonKind::Primary,
            })
            .shortcut(SAVE_SHORTCUT)
            .on_click(|_, window, cx| window.dispatch_action(Box::new(Save), cx));
        div()
            .pt(GAP)
            .flex()
            .items_center()
            .gap(px(8.))
            .child(
                div()
                    .flex_1()
                    .min_w_0()
                    .pr(px(16.))
                    .text_color(cx.tokens().dim)
                    .child(self.note()),
            )
            .child(test)
            .child(save)
    }

    /// Where the secret that signs in is kept.
    fn note(&self) -> &'static str {
        let iam_region = self.draft.picked.engine.descriptor().iam_region;
        match (self.draft.sign_in(), iam_region) {
            (SignInKind::None, _) => "",
            (SignInKind::Password, _) => "The password is kept in your Keychain.",
            (SignInKind::AwsIam, IamRegion::Used) => {
                "No password is stored. A new AWS token is made for each connection."
            }
            (SignInKind::AwsIam, IamRegion::Unused) => {
                "No password is stored. It connects directly over TLS."
            }
        }
    }
}

fn pick_folder(
    form: &Entity<ConnectionForm>,
    folder: Option<FolderId>,
    path: String,
) -> PopupMenuItem {
    let form = form.clone();
    PopupMenuItem::new(path).on_click(move |_, window, cx| {
        form.update(cx, |form, cx| {
            form.pick(|picked| Picked { folder, ..picked }, (window, cx));
        });
    })
}

impl View for Entity<ConnectionForm> {
    fn title(&self, cx: &App) -> SharedString {
        self.read(cx).name()
    }

    fn logo(&self, cx: &App) -> Icon {
        let form = self.read(cx);
        let logo = Logo::try_from(form.draft.picked.engine.descriptor().logo);
        match (form.subject, logo) {
            (Subject::Saved(_), Ok(logo)) => logo.into(),
            (Subject::New(_), _) | (Subject::Saved(_), Err(_)) => IconName::Plus.into(),
        }
    }

    fn environment(&self, _: &App) -> Option<Environment> {
        None
    }

    fn content(&self, _: &App) -> Content {
        Content::default()
    }

    fn focus(&self, window: &mut Window, cx: &mut App) {
        let form = self.read(cx);
        let input = match form.subject {
            Subject::New(_) => form.boxes.url.clone(),
            Subject::Saved(_) => form.boxes.texts.name.clone(),
        };
        input.update(cx, |input, cx| input.focus(window, cx));
    }

    fn lost_on_close(&self, cx: &App) -> Option<SharedString> {
        let is_changed = self.read(cx).is_changed(cx);
        is_changed.then(|| "What you filled in has not been saved.".into())
    }

    fn render(&self, _: &mut Window, _: &mut App) -> AnyElement {
        self.clone().into_any_element()
    }

    fn footer(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        None
    }

    fn details(&self, _: &mut Window, _: &mut App) -> Option<AnyElement> {
        None
    }
}
