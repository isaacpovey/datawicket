use std::sync::Arc;

use datawicket_core::{connection::Connection, engine::Engine};
use gpui::{Context, Window};
use secrecy::ExposeSecret;

use super::{
    ConnectionForm, UrlBox, address,
    boxes::{forget, secret, write},
    choices::{Choice, Field, Gap, PasswordBox},
    draft::{Draft, Picked, followed_region},
};
use crate::sidebar::has_same_destination;

impl ConnectionForm {
    /// A pasted URL is complete. One that is typed is read once the person is done with it.
    pub(super) fn url_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let is_empty = self.boxes.url.read(cx).value().is_empty();
        if self.url.is_pasted || is_empty {
            self.take_url(window, cx);
        }
    }

    /// Fills in the fields from the URL and moves its password to the password field.
    pub(super) fn take_url(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let text = self.boxes.url.read(cx).value();
        if text == self.url.read {
            return;
        }
        let Some(address) = address::read(&text, &self.services.engines) else {
            self.url = UrlBox::default();
            cx.notify();
            return;
        };
        write(&self.boxes.url, &address.text, (window, cx));
        if let Ok(spec) = &address.spec {
            self.show(self.draft.import(spec), (window, cx));
        }
        if let Some(password) = &address.password {
            write(&self.boxes.password, password.expose_secret(), (window, cx));
        }
        let is_shown = !address.text.is_empty();
        self.gap = None;
        self.url = UrlBox {
            read: address.text.into(),
            fault: address.spec.as_ref().err().cloned(),
            spec: address.spec.ok().filter(|_| is_shown),
            is_pasted: false,
        };
        cx.notify();
    }

    pub(super) fn text_typed(&mut self, window: &mut Window, cx: &mut Context<Self>) {
        let texts = self
            .boxes
            .texts
            .map(|text| text.read(cx).value().to_string());
        if texts != self.draft.texts {
            let typed = Draft {
                texts,
                ..self.draft.clone()
            };
            self.gap = None;
            self.show(typed, (window, cx));
        }
    }

    /// Says why when the choice does not go with the others.
    pub(super) fn choose(
        &mut self,
        (field, choice): (Field, Choice),
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.gap = self.draft.why_not(choice).map(|clash| Gap {
            field,
            advice: clash.to_string(),
        });
        if self.gap.is_none() {
            self.show(self.draft.with(choice), (window, cx));
        }
        cx.notify();
    }

    pub(super) fn choose_engine(
        &mut self,
        engine: &Arc<dyn Engine>,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        self.gap = None;
        self.show(self.draft.with_engine(Arc::clone(engine)), (window, cx));
    }

    pub(super) fn pick(
        &mut self,
        change: impl FnOnce(Picked) -> Picked,
        (window, cx): (&mut Window, &mut Context<Self>),
    ) {
        let changed = Draft {
            picked: change(self.draft.picked.clone()),
            ..self.draft.clone()
        };
        self.gap = None;
        self.show(changed, (window, cx));
    }

    fn show(&mut self, now: Draft, (window, cx): (&mut Window, &mut Context<Self>)) {
        // The form is about to close, and the change would be lost with it.
        if self.is_saving {
            return;
        }
        if !has_same_destination(&self.draft.connection(), &now.connection()) {
            forget(&self.boxes.password, (window, cx));
        }
        let region = followed_region(&self.draft, &now);
        self.draft = now;
        if let Some(region) = region {
            self.draft.texts.region = region;
        }
        self.boxes.show(&self.draft.texts, (window, cx));
        self.show_hints(window, cx);
        self.forget_test(cx);
    }

    /// What stands in a field while it is empty.
    pub(super) fn show_hints(&self, window: &mut Window, cx: &mut Context<Self>) {
        let port = self.draft.picked.engine.descriptor().default_port;
        let password = match self.has_saved_password() {
            true => "Saved in your Keychain",
            false => "",
        };
        let hints = [
            (
                &self.boxes.texts.name,
                self.draft.suggested_name().unwrap_or_default(),
            ),
            (&self.boxes.texts.hosts, format!("db.example.com:{port}")),
            (
                &self.boxes.texts.reader,
                format!("reader.example.com:{port}"),
            ),
            (&self.boxes.texts.tunnel_region, "The same".to_owned()),
            (&self.boxes.texts.instance, "i-0a12bc34de56f7890".to_owned()),
            (
                &self.boxes.texts.ssh_host,
                "Host, or its name in your SSH config".to_owned(),
            ),
            (
                &self.boxes.texts.ssh_user,
                "From your SSH config".to_owned(),
            ),
            (
                &self.boxes.texts.ssh_key,
                "From your SSH config or agent".to_owned(),
            ),
            (
                &self.boxes.texts.root_certificate,
                "Path, if the authority is your own".to_owned(),
            ),
            (&self.boxes.password, password.to_owned()),
        ];
        for (input, hint) in hints {
            input.update(cx, |input, cx| input.set_placeholder(hint, window, cx));
        }
    }

    /// The connection to test or save. Goes to what is missing first, when something is.
    pub(super) fn finished(
        &mut self,
        window: &mut Window,
        cx: &mut Context<Self>,
    ) -> Option<Connection> {
        self.take_url(window, cx);
        if self.url.fault.is_some() {
            let url = &self.boxes.url;
            url.update(cx, |input, cx| input.focus(window, cx));
            return None;
        }
        let password = match secret(&self.boxes.password, cx) {
            Some(_) => PasswordBox::Filled,
            None if self.has_saved_password() => PasswordBox::Saved,
            None => PasswordBox::Empty,
        };
        self.gap = self.draft.gap(password).or_else(|| self.invalid_pair(cx));
        cx.notify();
        let Some(gap) = &self.gap else {
            return Some(self.draft.connection());
        };
        match (self.boxes.input_for(gap.field), gap.field) {
            (Some(input), _) => input.update(cx, |input, cx| input.focus(window, cx)),
            (None, Field::Profile) => self.profile_focus.focus(window, cx),
            (None, _) => {}
        }
        None
    }
}
