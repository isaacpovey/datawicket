use datawicket_core::connection::{EngineId, SignInKind};
use datawicket_ui::{ActiveTokens, FIELD_HEIGHT, FIELD_RADIUS, PickerChip, SegmentedControl};
use gpui::{
    AnyElement, Context, Div, Entity, FontFeatures, InteractiveElement, IntoElement, ParentElement,
    SharedString, Styled, div, px,
};
use gpui_component::{
    ActiveTheme,
    input::{Input, InputState},
    menu::{DropdownMenu, PopupMenu, PopupMenuItem},
};

use super::{
    ConnectionForm,
    choices::{Choice, Field, route_label, sign_in_label, tls_label},
    draft::{Picked, TlsKind},
};

/// How wide one letter of a value is.
const LETTER_WIDTH: f32 = 7.5;

/// Which part of the connection an AWS profile is for.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum ProfileFor {
    SignIn,
    Tunnel,
}

impl ProfileFor {
    fn set(self, name: Option<String>, picked: Picked) -> Picked {
        match self {
            Self::SignIn => Picked {
                profile: name,
                ..picked
            },
            Self::Tunnel => Picked {
                tunnel_profile: name,
                ..picked
            },
        }
    }
}

fn label_of(field: Field) -> &'static str {
    match field {
        Field::Engine => "Type",
        Field::Hosts => "Host",
        Field::Reader => "Reader",
        Field::ReaderHost => "Reader host",
        Field::User => "User",
        Field::Tls => "TLS certificate",
        Field::RootCertificate => "Root certificate",
        Field::SignIn => "Sign in with",
        Field::Route => "Reach it through",
        Field::Password => "Password",
        Field::Profile => "AWS profile",
        Field::Region => "Region",
        Field::TunnelRegion => "Bastion region",
        Field::Instance => "Bastion instance",
        Field::SshHost => "SSH host",
        Field::SshUser => "SSH user",
        Field::SshKey => "SSH key",
        Field::Database => "Database",
    }
}

impl ConnectionForm {
    pub(super) fn text_box(
        &self,
        (input, label): (&Entity<InputState>, &'static str),
        cx: &Context<Self>,
    ) -> Input {
        Input::new(input)
            .aria_label(label)
            .readonly(self.is_saving)
            .min_h(FIELD_HEIGHT)
            .px(px(10.))
            .rounded(FIELD_RADIUS)
            .bg(cx.tokens().background)
            .font_family(cx.theme().mono_font_family.clone())
            .font_features(FontFeatures::disable_ligatures())
            .text_size(px(12.5))
    }

    pub(super) fn field(&self, field: Field, cx: &mut Context<Self>) -> Div {
        let content = match field {
            Field::Engine => self.engines(cx).into_any_element(),
            Field::Tls => {
                let kinds = [TlsKind::Verified, TlsKind::Unverified, TlsKind::Off];
                let choices = kinds.map(|kind| (Choice::Tls(kind), tls_label(kind)));
                let selected = Choice::Tls(self.draft.picked.tls);
                self.choices((field, selected, choices), cx)
            }
            Field::SignIn => {
                let kinds = self.draft.picked.engine.descriptor().sign_ins;
                let choices = kinds
                    .iter()
                    .map(|kind| (Choice::SignIn(*kind), sign_in_label(*kind)));
                let selected = Choice::SignIn(self.draft.sign_in());
                self.choices((field, selected, choices), cx)
            }
            Field::Route => {
                let routes = self.draft.routes().into_iter();
                let choices = routes.map(|kind| (Choice::Route(kind), route_label(kind)));
                let selected = Choice::Route(self.draft.picked.route);
                self.choices((field, selected, choices), cx)
            }
            Field::Profile => self.profile(cx),
            Field::Region => self.region(cx),
            Field::Reader => self.reader_menu(cx),
            Field::ReaderHost
            | Field::Hosts
            | Field::User
            | Field::RootCertificate
            | Field::Password
            | Field::TunnelRegion
            | Field::Instance
            | Field::SshHost
            | Field::SshUser
            | Field::SshKey
            | Field::Database => {
                let input = self.boxes.input_for(field);
                let input = input.map(|input| self.text_box((input, self.label(field)), cx));
                div().w_full().children(input).into_any_element()
            }
        };
        self.labelled(field, cx).child(content)
    }

    fn labelled(&self, field: Field, cx: &mut Context<Self>) -> Div {
        let gap = self.gap.as_ref().filter(|gap| gap.field == field);
        let advice = gap.map(|gap| advice(&gap.advice, cx));
        let has_two_profiles =
            field == Field::Instance && self.draft.sign_in() == SignInKind::AwsIam && gap.is_none();
        let other_profile = has_two_profiles.then(|| self.tunnel_profile(cx));
        labelled(self.label(field), advice.or(other_profile), cx)
    }

    fn label(&self, field: Field) -> &'static str {
        if field == Field::Hosts && self.draft.has_reader() {
            "Writer host"
        } else {
            label_of(field)
        }
    }

    fn engines(&self, cx: &Context<Self>) -> SegmentedControl<EngineId> {
        let form = cx.entity();
        let engines = self.services.engines.clone();
        let selected = self.draft.picked.engine.descriptor().id.clone();
        let control = engines
            .engines()
            .iter()
            .map(|engine| engine.descriptor())
            .fold(
                SegmentedControl::new("type", selected),
                |control, engine| control.segment(engine.id.clone(), engine.name),
            );
        control.on_select(move |id, window, cx| {
            if let Some(engine) = engines.find(id) {
                form.update(cx, |form, cx| form.choose_engine(engine, (window, cx)));
            }
        })
    }

    fn choices(
        &self,
        (field, selected, choices): (
            Field,
            Choice,
            impl IntoIterator<Item = (Choice, &'static str)>,
        ),
        cx: &Context<Self>,
    ) -> AnyElement {
        let form = cx.entity();
        let control = SegmentedControl::new(label_of(field), selected);
        choices
            .into_iter()
            .fold(control, |control, (choice, label)| {
                control
                    .segment(choice, label)
                    .unless(self.draft.why_not(choice).map(|clash| clash.to_string()))
            })
            .on_select(move |choice, window, cx| {
                form.update(cx, |form, cx| form.choose((field, *choice), (window, cx)));
            })
            .into_any_element()
    }

    fn profile(&self, cx: &Context<Self>) -> AnyElement {
        let name = match &self.draft.picked.profile {
            Some(name) => div().child(SharedString::from(name.clone())),
            None => div().text_color(cx.tokens().dim).child("Choose a profile"),
        };
        let form = cx.entity();
        let picker = PickerChip::new(label_of(Field::Profile), name.flex_1().min_w_0().truncate())
            .as_field()
            .track_focus(&self.profile_focus)
            .dropdown_menu(move |menu, _, cx| profile_menu((&form, ProfileFor::SignIn), menu, cx));
        full_width(picker).into_any_element()
    }

    /// The tunnel uses the profile that signs in, unless changed here.
    fn tunnel_profile(&self, cx: &Context<Self>) -> AnyElement {
        let name = match &self.draft.picked.tunnel_profile {
            Some(name) => SharedString::from(name.clone()),
            None => "Same AWS profile".into(),
        };
        let form = cx.entity();
        PickerChip::new(
            "AWS profile of the bastion",
            div().min_w_0().truncate().child(name),
        )
        // The chip is taller than the line of the label.
        .my(px(-2.))
        .dropdown_menu(move |menu, _, cx| {
            let form = &form;
            let same = pick_profile((form, ProfileFor::Tunnel), None, "Same AWS profile");
            profile_menu((form, ProfileFor::Tunnel), menu.item(same), cx)
        })
        .into_any_element()
    }

    /// Says when it came from the host, right behind the region itself.
    fn region(&self, cx: &Context<Self>) -> AnyElement {
        let texts = &self.draft.texts;
        let is_from_host =
            !texts.region.is_empty() && self.draft.region_of_host().as_ref() == Some(&texts.region);
        let label = label_of(Field::Region);
        let input = self.text_box((&self.boxes.texts.region, label), cx);
        if !is_from_host {
            return div().w_full().child(input).into_any_element();
        }
        let letters = u16::try_from(texts.region.chars().count()).unwrap_or(u16::MAX);
        let room = px(f32::from(letters) * LETTER_WIDTH + 16.);
        div()
            .w_full()
            .relative()
            .child(input)
            .child(
                div()
                    .absolute()
                    .left(px(3.) + room)
                    .top(px(6.))
                    .text_color(cx.tokens().dim)
                    .child("from host"),
            )
            .into_any_element()
    }
}

/// What opens a menu is only as wide as its value in a row or a block.
pub fn full_width(picker: impl IntoElement) -> Div {
    div().w_full().flex().flex_col().child(picker)
}

/// `beside` goes next to the label, so that nothing below it moves unless it takes two lines.
pub fn labelled(
    label: &'static str,
    beside: Option<AnyElement>,
    cx: &Context<ConnectionForm>,
) -> Div {
    let label = div().flex_none().text_color(cx.tokens().muted).child(label);
    div()
        .min_w_0()
        .flex()
        .flex_col()
        .items_start()
        .gap(px(6.))
        .child(
            div()
                .w_full()
                .min_h(px(20.))
                .flex()
                .items_center()
                .justify_between()
                .gap(px(8.))
                .child(label)
                .children(beside),
        )
}

fn advice(text: &str, cx: &Context<ConnectionForm>) -> AnyElement {
    div()
        .min_w_0()
        .text_size(px(12.))
        .text_color(cx.tokens().red)
        .child(text.to_owned())
        .into_any_element()
}

fn profile_menu(
    (form, purpose): (&Entity<ConnectionForm>, ProfileFor),
    menu: PopupMenu,
    cx: &Context<PopupMenu>,
) -> PopupMenu {
    match &form.read(cx).profiles {
        Ok(profiles) if profiles.is_empty() => {
            menu.item(PopupMenuItem::new("There are no profiles in ~/.aws").disabled(true))
        }
        Ok(profiles) => profiles.iter().fold(menu, |menu, profile| {
            let name = Some(profile.name.clone());
            menu.item(pick_profile((form, purpose), name, &profile.name))
        }),
        Err(_) => {
            menu.item(PopupMenuItem::new("The files in ~/.aws have a mistake").disabled(true))
        }
    }
}

fn pick_profile(
    (form, purpose): (&Entity<ConnectionForm>, ProfileFor),
    name: Option<String>,
    label: &str,
) -> PopupMenuItem {
    let form = form.clone();
    PopupMenuItem::new(label.to_owned()).on_click(move |_, window, cx| {
        let name = name.clone();
        form.update(cx, |form, cx| {
            form.pick(|picked| purpose.set(name, picked), (window, cx));
        });
    })
}
