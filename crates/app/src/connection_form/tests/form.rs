//! The form in a window, used with the keyboard.

mod routing;

use std::sync::Arc;

use datawicket_core::{
    connection::{Connection, SignIn},
    engine::EngineError,
};
use datawicket_secrets::{SavedPassword, Secrets};
use gpui::{
    AppContext, ClipboardItem, Entity, Focusable, Keystroke, TestAppContext, VisualTestContext,
};
use gpui_component::Root;
use tokio::runtime::Runtime;

use super::*;
use crate::{
    actions,
    connection_form::{
        ConnectionForm, Subject, draft::Picked, first_draft, running::Endpoint, steps::Outcome,
        trouble::Remedy,
    },
    shell::View,
    sidebar::SavedConnections,
    test_world::{FakeDatabase, World, press_and_release, slow_secrets::SlowSecrets, wait_until},
};

const AWS_KEYS: &str = "
[bastion]
aws_access_key_id = made-up
aws_secret_access_key = made-up
[shop-prod-reader]
aws_access_key_id = made-up
aws_secret_access_key = made-up
";

pub struct Opened<'a> {
    pub form: Entity<ConnectionForm>,
    database: Arc<FakeDatabase>,
    pub cx: &'a mut VisualTestContext,
}

fn world(saved: Vec<Connection>) -> World {
    let world = World::with_urls(saved);
    std::fs::write(world.folder.path().join("config"), "").unwrap();
    std::fs::write(world.folder.path().join("credentials"), AWS_KEYS).unwrap();
    world
}

pub fn open(world: World, subject: Subject, cx: &mut TestAppContext) -> Opened<'_> {
    cx.update(|cx| {
        datawicket_ui::init(cx).unwrap();
        actions::init(cx);
    });
    let services = world.services(cx);
    let database = Arc::clone(&world.database);
    cx.on_quit(move || drop(world));
    let mut form = None;
    let (_, cx) = cx.add_window_view(|window, cx| {
        let draft = first_draft(subject, &services, cx).unwrap();
        let content = cx.new(|cx| ConnectionForm::new((subject, draft, services), window, cx));
        content.focus(window, cx);
        form = Some(content.clone());
        Root::new(content, window, cx)
    });
    cx.update(|window, _| window.activate_window());
    Opened {
        form: form.unwrap(),
        database,
        cx,
    }
}

impl Opened<'_> {
    fn paste(&mut self, text: &str) {
        self.cx
            .write_to_clipboard(ClipboardItem::new_string(text.to_owned()));
        self.cx.simulate_keystrokes("cmd-v");
    }

    pub fn read<T>(&mut self, read: impl FnOnce(&ConnectionForm, &gpui::App) -> T) -> T {
        self.form.read_with(self.cx, read)
    }

    fn url(&mut self) -> String {
        self.read(|form, cx| form.boxes.url.read(cx).value().to_string())
    }

    fn gap(&mut self) -> Option<Field> {
        self.read(|form, _| form.gap.as_ref().map(|gap| gap.field))
    }

    /// Over what is there.
    fn retype(&mut self, field: Field, text: &str) {
        self.tab_to(field);
        self.cx.simulate_keystrokes("cmd-a");
        self.cx.simulate_input(text);
    }

    fn sent_passwords(&self) -> Vec<String> {
        self.database.passwords.lock().unwrap().clone()
    }

    fn password(&mut self) -> String {
        self.read(|form, cx| form.boxes.password.read(cx).value().to_string())
    }

    /// With Tab alone. The keyboard has to get there within one round.
    #[track_caller]
    fn tab_to(&mut self, field: Field) {
        for _ in 0..40 {
            let is_there = self.cx.update(|window, cx| {
                let form = self.form.read(cx);
                match form.boxes.input_for(field) {
                    Some(input) => input.focus_handle(cx).is_focused(window),
                    None => field == Field::Profile && form.profile_focus.is_focused(window),
                }
            });
            if is_there {
                return;
            }
            self.cx.simulate_keystrokes("tab");
        }
        panic!("the keyboard never got to {field:?}");
    }

    #[track_caller]
    pub fn test(&mut self) {
        self.form.update_in(self.cx, |form, window, cx| {
            form.test(Endpoint::Writer, (window, cx))
        });
        self.wait_for_the_end();
    }

    #[track_caller]
    pub fn wait_for_the_end(&mut self) {
        let form = self.form.clone();
        wait_until(self.cx, |cx| form.read_with(cx, |it, _| it.work.is_none()));
    }

    pub fn has_passed(&mut self) -> bool {
        self.read(|form, _| {
            let outcome = form.test.as_ref().map(|test| &test.steps.outcome);
            matches!(outcome, Some(Outcome::Passed))
        })
    }
}

#[gpui::test]
fn a_pasted_password_goes_to_its_own_field(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste("postgres://app:hunter2@localhost/shop");
    assert_eq!(it.url(), "postgres://app@localhost/shop");
    assert_eq!(it.password(), "hunter2");
    it.cx.simulate_keystrokes("cmd-z");
    assert!(!it.url().contains("hunter2"));
}

#[gpui::test]
fn a_typed_url_is_read_when_the_keyboard_leaves_it(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.cx
        .simulate_input("mongodb://app:hunter2@localhost/activity");
    assert_eq!(it.password(), "");
    it.cx.simulate_keystrokes("tab");
    assert_eq!(it.url(), "mongodb://app@localhost/activity");
    assert_eq!(it.password(), "hunter2");
    let engine = it.read(|form, _| form.draft.connection().engine);
    assert_eq!(engine.0, "mongo");
}

#[gpui::test]
fn the_keyboard_reaches_every_field(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste(RDS);
    it.form.update_in(it.cx, |form, window, cx| {
        for choice in [
            (Field::Route, Choice::Route(RouteKind::AwsSsm)),
            (Field::SignIn, Choice::SignIn(SignInKind::AwsIam)),
        ] {
            form.choose(choice, (window, cx));
        }
    });
    for field in [
        Field::Profile,
        Field::Region,
        Field::Instance,
        Field::Database,
    ] {
        it.tab_to(field);
    }
    it.tab_to(Field::Profile);
    press_and_release(it.cx, "enter");
    it.cx.simulate_keystrokes("down down enter");
    let profile = it.read(|form, _| form.draft.picked.profile.clone());
    assert_eq!(profile.as_deref(), Some("shop-prod-reader"));
}

#[gpui::test]
fn the_bastion_can_have_its_own_aws_profile(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste(RDS);
    it.form.update_in(it.cx, |form, window, cx| {
        for choice in [
            (Field::Route, Choice::Route(RouteKind::AwsSsm)),
            (Field::SignIn, Choice::SignIn(SignInKind::AwsIam)),
        ] {
            form.choose(choice, (window, cx));
        }
        let profile = Some("shop-prod-reader".to_owned());
        form.pick(|picked| Picked { profile, ..picked }, (window, cx));
    });
    let profiles = |it: &mut Opened<'_>| {
        let connection = it.read(|form, _| form.draft.connection());
        match (connection.sign_in, connection.route) {
            (
                SignIn::AwsIam { profile, .. },
                Route::AwsSsm {
                    profile: of_tunnel, ..
                },
            ) => [profile, of_tunnel],
            other => panic!("{other:?}"),
        }
    };
    assert_eq!(profiles(&mut it), ["shop-prod-reader", "shop-prod-reader"]);
    it.tab_to(Field::Region);
    // The picker next to the label of the bastion.
    it.cx.simulate_keystrokes("tab");
    press_and_release(it.cx, "enter");
    it.cx.simulate_keystrokes("down down enter");
    assert_eq!(profiles(&mut it), ["shop-prod-reader", "bastion"]);
}

#[gpui::test]
fn a_test_uses_what_is_typed_and_saves_nothing(cx: &mut TestAppContext) {
    let world = world(vec![]);
    let secrets = Arc::clone(&world.secrets);
    let mut it = open(world, Subject::New(None), cx);
    it.paste("postgres://app:hunter2@localhost/shop");
    it.test();
    assert!(it.has_passed());
    assert_eq!(it.sent_passwords(), ["hunter2"]);
    let (id, known) = it.read(|form, cx| {
        let known = form.services.known.read(cx);
        (form.draft.origin.id, known.tree.connections.len())
    });
    assert_eq!(known, 0);
    let saved = Runtime::new().unwrap().block_on(secrets.get(id)).unwrap();
    assert!(saved.is_none());

    it.tab_to(Field::Password);
    it.cx.simulate_input("2");
    assert!(it.read(|form, _| form.test.is_none()));
}

#[gpui::test]
fn the_keyboard_stays_on_the_button_that_tests(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste("postgres://app:hunter2@localhost/shop");
    let button = it.read(|form, _| form.test_focus.clone());
    it.cx.update(|window, cx| button.focus(window, cx));
    press_and_release(it.cx, "enter");
    it.wait_for_the_end();
    assert!(it.has_passed());
    assert!(it.cx.update(|window, _| button.is_focused(window)));
}

#[gpui::test]
fn what_is_missing_gets_the_keyboard(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.cx.simulate_keystrokes("cmd-enter");
    assert_eq!(it.gap(), Some(Field::Hosts));
    it.cx.simulate_input("localhost");
    assert_eq!(it.gap(), None);
    let host = it.read(|form, _| form.draft.texts.hosts.clone());
    assert_eq!(host, "localhost");
}

#[gpui::test]
fn after_signing_in_to_aws_the_test_goes_on(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste(ATLAS);
    it.form.update_in(it.cx, |form, window, cx| {
        let profile = Some("shop-prod-reader".to_owned());
        form.pick(|picked| Picked { profile, ..picked }, (window, cx));
    });
    let expired = EngineError::AwsSessionExpired {
        profile: "shop-prod-reader".to_owned(),
    };
    *it.database.refuses.lock().unwrap() = Some(expired);
    it.test();
    let remedy = it.read(|form, _| form.trouble.clone().and_then(|it| it.remedy));
    let profile = "shop-prod-reader".to_owned();
    assert_eq!(remedy, Some(Remedy::SignInToAws { profile }));

    it.form.update_in(it.cx, |form, window, cx| {
        form.apply(remedy.unwrap(), (window, cx));
    });
    let form = it.form.clone();
    wait_until(it.cx, |cx| {
        form.read_with(cx, |form, _| form.work.is_none() && form.trouble.is_none())
    });
    assert!(it.has_passed());
    assert_eq!(
        *it.database.signed_in_to.lock().unwrap(),
        ["shop-prod-reader"]
    );
}

/// The form of a saved connection to `localhost` with a saved password.
fn open_saved(cx: &mut TestAppContext) -> Opened<'_> {
    let saved = pasted("postgres://app:hunter2@localhost/shop").connection();
    let world = world(vec![saved.clone()]);
    let password = SavedPassword {
        connection: saved.id,
        password: "hunter2".into(),
    };
    world.block_on(world.secrets.set(password)).unwrap();
    open(world, Subject::Saved(saved.id), cx)
}

#[gpui::test]
fn testing_a_saved_connection_uses_its_saved_password(cx: &mut TestAppContext) {
    let mut it = open_saved(cx);
    assert_eq!(it.password(), "");
    it.test();
    assert!(it.has_passed());
    assert_eq!(it.sent_passwords(), ["hunter2"]);
}

#[gpui::test]
fn a_password_does_not_go_along_to_another_url(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste("postgres://app:hunter2@localhost/shop");
    it.cx.simulate_keystrokes("cmd-a");
    it.paste("postgres://app@localhost/orders");
    assert_eq!(it.password(), "hunter2");
    it.cx.simulate_keystrokes("cmd-a");
    it.paste("postgres://app@db.example.com/shop?sslmode=disable");
    assert_eq!(it.password(), "");
    it.test();
    assert_eq!(it.gap(), Some(Field::Password));
    it.cx.simulate_keystrokes("cmd-z");
    assert_eq!(it.password(), "");
    assert!(it.sent_passwords().is_empty());
}

#[gpui::test]
fn a_typed_password_is_cleared_when_the_host_or_user_changes(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    for (field, text) in [
        (Field::Hosts, "db.example.com"),
        (Field::Hosts, "db.example.com:5433"),
        (Field::User, "admin"),
    ] {
        it.retype(Field::User, "app");
        it.retype(Field::Password, "hunter2");
        it.retype(Field::Database, "shop");
        assert_eq!(it.password(), "hunter2");
        it.retype(field, text);
        assert_eq!(it.password(), "", "{text}");
    }
}

#[gpui::test]
fn a_saved_password_is_not_used_for_another_host(cx: &mut TestAppContext) {
    let mut it = open_saved(cx);
    it.retype(Field::Hosts, "db.example.com");
    it.test();
    assert_eq!(it.gap(), Some(Field::Password));
    assert!(it.sent_passwords().is_empty());
    it.retype(Field::Hosts, "localhost");
    it.test();
    assert!(it.has_passed());
    assert_eq!(it.sent_passwords(), ["hunter2"]);
}

#[gpui::test]
fn a_url_that_cannot_be_used_changes_nothing_and_has_to_go_first(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste("postgres://app:hunter2@localhost/shop");
    it.cx.simulate_keystrokes("cmd-a");
    it.paste("postgres://admin:sesame@one.example.com,two.example.com/shop");
    assert_eq!(it.password(), "hunter2");
    assert!(!it.url().contains("sesame"));
    it.test();
    it.cx.simulate_keystrokes("cmd-enter");
    it.cx.run_until_parked();
    assert!(it.read(|form, _| form.test.is_none() && !form.is_saving));
    assert!(it.sent_passwords().is_empty());
    let input = it.read(|form, _| form.boxes.url.clone());
    assert!(
        it.cx
            .update(|window, cx| input.focus_handle(cx).is_focused(window))
    );

    it.cx.simulate_keystrokes("cmd-a backspace");
    it.test();
    assert!(it.has_passed());
}

#[gpui::test]
fn a_region_can_be_typed_for_any_host(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste("postgres://app@db.example.com/shop");
    it.form.update_in(it.cx, |form, window, cx| {
        let with_iam = (Field::SignIn, Choice::SignIn(SignInKind::AwsIam));
        form.choose(with_iam, (window, cx));
    });
    it.tab_to(Field::Region);
    it.cx.simulate_input("eu-west-1");
    assert_eq!(
        it.read(|form, _| form.draft.region()).as_deref(),
        Some("eu-west-1")
    );
}

#[gpui::test]
fn nothing_changes_while_a_save_runs(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste(LOCAL);
    it.tab_to(Field::Database);
    let form = it.form.clone();
    // In one go, so that the save cannot end before.
    it.cx.update(|window, cx| {
        form.update(cx, |form, cx| form.save(window, cx));
        assert!(form.read(cx).is_saving);
        let typed = Keystroke::parse("x").unwrap().with_simulated_ime();
        window.dispatch_keystroke(typed, cx);
        let database = &form.read(cx).boxes.texts.database;
        assert_eq!(database.read(cx).value(), "shop");
        form.update(cx, |form, cx| {
            let production = Some(Environment::Production);
            let change = |picked| Picked {
                environment: production,
                ..picked
            };
            form.pick(change, (window, cx));
        });
        let environment = form.read(cx).draft.environment();
        assert_eq!(environment, Environment::Development);
    });
}

#[gpui::test]
fn a_form_that_could_not_be_saved_can_be_changed_again(cx: &mut TestAppContext) {
    let mut it = open_saved(cx);
    let store = it.read(|form, _| form.services.saved.store.clone());
    let id = it.read(|form, _| form.original.id);
    let deleted = Runtime::new().unwrap().block_on(store.delete(id));
    deleted.unwrap();
    it.cx.simulate_keystrokes("cmd-enter");
    let form = it.form.clone();
    wait_until(it.cx, |cx| {
        form.read_with(cx, |form, _| form.trouble.is_some())
    });
    it.retype(Field::Database, "orders");
    assert_eq!(
        it.read(|form, _| form.draft.texts.database.clone()),
        "orders"
    );
}

#[gpui::test]
fn no_password_stays_in_a_box_after_a_save_or_a_closed_form(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste("postgres://app:hunter2@localhost/shop");
    it.cx.simulate_keystrokes("cmd-enter");
    let is_saving = |cx: &mut VisualTestContext| it.form.read_with(cx, |form, _| form.is_saving);
    wait_until(it.cx, |cx| !is_saving(cx));
    assert_eq!(it.password(), "");

    it.tab_to(Field::Password);
    it.cx.simulate_input("hunter2");
    let input = it.read(|form, _| form.boxes.password.clone());
    let Opened { form, cx, .. } = it;
    drop(form);
    cx.update(|window, cx| {
        let nothing = cx.new(|_| gpui::Empty);
        window.replace_root(cx, |window, cx| Root::new(nothing, window, cx));
    });
    cx.run_until_parked();
    assert_eq!(input.read_with(cx, |input, _| input.value()), "");
}

#[gpui::test]
fn quitting_can_wait_for_a_save(cx: &mut TestAppContext) {
    let mut it = open(world(vec![]), Subject::New(None), cx);
    it.paste("postgres://app:hunter2@localhost/shop");
    let store = it.read(|form, _| form.services.saved.store.clone());
    let changes = SavedConnections::new(store, Arc::new(SlowSecrets::default()));
    it.form.update_in(it.cx, |form, window, cx| {
        form.services.saved = changes.clone();
        form.save(window, cx);
    });
    let saved = Runtime::new().unwrap().block_on(async {
        changes.finish().await;
        changes.store.load_tree().await.unwrap()
    });
    assert_eq!(saved.connections.len(), 1);
}
