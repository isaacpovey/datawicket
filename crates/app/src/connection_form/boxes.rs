use gpui::{App, AppContext, Context, Entity, Subscription, Window};
use gpui_component::input::{InputEvent, InputState};
use secrecy::SecretString;

use super::{ConnectionForm, choices::Field, draft::Texts};

/// Where people type.
pub struct Boxes {
    pub url: Entity<InputState>,
    pub password: Entity<InputState>,
    /// Of an SSH key.
    pub passphrase: Entity<InputState>,
    pub texts: Texts<Entity<InputState>>,
}

impl Boxes {
    pub fn new(
        texts: &Texts<String>,
        window: &mut Window,
        cx: &mut Context<ConnectionForm>,
    ) -> Self {
        let mut secret = || cx.new(|cx| InputState::new(window, cx).masked(true));
        let (password, passphrase) = (secret(), secret());
        Self {
            url: cx.new(|cx| InputState::new(window, cx).placeholder("Connection URL")),
            password,
            passphrase,
            texts: texts.map(|text| cx.new(|cx| InputState::new(window, cx).default_value(text))),
        }
    }

    pub fn follow(
        &self,
        window: &mut Window,
        cx: &mut Context<ConnectionForm>,
    ) -> Vec<Subscription> {
        let url = cx.subscribe_in(
            &self.url,
            window,
            |form, _, event, window, cx| match event {
                InputEvent::Change => form.url_typed(window, cx),
                InputEvent::Blur | InputEvent::PressEnter { .. } => form.take_url(window, cx),
                InputEvent::Focus => {}
            },
        );
        let password =
            cx.subscribe_in(
                &self.password,
                window,
                |form, _, event, window, cx| match event {
                    InputEvent::Change => {
                        form.gap = None;
                        form.forget_test(cx);
                    }
                    // It is all that the form was opened for.
                    InputEvent::PressEnter { .. } if form.return_saves() => form.save(window, cx),
                    InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
                },
            );
        let passphrase = cx.subscribe_in(&self.passphrase, window, |form, _, event, window, cx| {
            if matches!(event, InputEvent::PressEnter { .. }) {
                form.unlock_key(window, cx);
            }
        });
        let texts = self.texts.iter().map(|text| {
            cx.subscribe_in(text, window, |form, _, event, window, cx| match event {
                InputEvent::Change => form.text_typed(window, cx),
                InputEvent::PressEnter { .. } | InputEvent::Focus | InputEvent::Blur => {}
            })
        });
        texts.chain([url, password, passphrase]).collect()
    }

    pub fn input_for(&self, field: Field) -> Option<&Entity<InputState>> {
        match field {
            Field::Hosts => Some(&self.texts.hosts),
            Field::ReaderHost => Some(&self.texts.reader),
            Field::Reader => None,
            Field::User => Some(&self.texts.user),
            Field::RootCertificate => Some(&self.texts.root_certificate),
            Field::Password => Some(&self.password),
            Field::Region => Some(&self.texts.region),
            Field::TunnelRegion => Some(&self.texts.tunnel_region),
            Field::Instance => Some(&self.texts.instance),
            Field::SshHost => Some(&self.texts.ssh_host),
            Field::SshUser => Some(&self.texts.ssh_user),
            Field::SshKey => Some(&self.texts.ssh_key),
            Field::Database => Some(&self.texts.database),
            Field::Engine | Field::Tls | Field::SignIn | Field::Route | Field::Profile => None,
        }
    }

    /// The component keeps what is typed as plain text for as long as it is in the box.
    pub fn forget_secrets(&self, (window, cx): (&mut Window, &mut App)) {
        // A typed URL can still have its password in it.
        for input in [&self.url, &self.password, &self.passphrase] {
            forget(input, (window, cx));
        }
    }

    pub fn show(&self, texts: &Texts<String>, (window, cx): (&mut Window, &mut App)) {
        for (input, text) in self.texts.iter().zip(texts.iter()) {
            write(input, text, (window, cx));
        }
    }
}

/// Leaves the cursor where it is when nothing changes.
pub fn write(input: &Entity<InputState>, text: &str, (window, cx): (&mut Window, &mut App)) {
    if input.read(cx).value() != text {
        input.update(cx, |input, cx| input.set_value(text.to_owned(), window, cx));
    }
}

/// Undo cannot bring it back either, even when the box is empty already.
pub fn forget(secret: &Entity<InputState>, (window, cx): (&mut Window, &mut App)) {
    secret.update(cx, |input, cx| input.set_value("", window, cx));
}

/// `None` when nothing is typed.
pub fn secret(input: &Entity<InputState>, cx: &App) -> Option<SecretString> {
    let text = input.read(cx).value();
    (!text.is_empty()).then(|| SecretString::from(text.to_string()))
}
