use super::*;
use crate::connection_form::routing::{ReadFrom, ReaderUnavailable};

impl Opened<'_> {
    fn test_reader(&mut self) {
        self.form.update_in(self.cx, |form, window, cx| {
            form.test(Endpoint::Reader, (window, cx));
        });
        self.wait_for_the_end();
    }
}

#[test]
fn routing_postgres_round_trips_both_reader_types_and_fallback() {
    let mut draft = pasted(LOCAL);
    assert!(draft.reader().is_none());
    draft.picked.read_from = ReadFrom::Address;
    for text in ["", "ro:0", "one,two", "postgres://ro"] {
        draft.texts.reader = text.to_owned();
        assert_eq!(
            draft.gap(PasswordBox::Empty).unwrap().field,
            Field::ReaderHost
        );
    }
    draft.texts.reader = "[::1]:5434".to_owned();
    for from in [ReadFrom::Address, ReadFrom::Saved(ConnectionId::generate())] {
        for fallback in [ReaderUnavailable::UseWriter, ReaderUnavailable::Fail] {
            draft.picked.read_from = from;
            draft.picked.fallback = fallback;
            let connection = draft.connection();
            let reopened = Draft::of((&connection, draft.picked.engine.clone()), PathBuf::new());
            assert_eq!(reopened.picked.read_from, from);
            assert_eq!(reopened.picked.fallback, fallback);
            assert_eq!(reopened.connection(), connection);
            assert!(
                reopened
                    .import(&spec(ATLAS))
                    .connection()
                    .target
                    .reader
                    .is_none()
            );
        }
    }
}

#[test]
fn routing_mongo_keeps_the_url_preference_until_a_person_picks_one() {
    let mut draft = pasted("mongodb://localhost/activity?replicaSet=shop&readPreference=secondary");
    assert_eq!(
        draft.connection().target.read_preference(),
        Some("secondary")
    );
    draft.picked = draft.picked.with_preference("secondaryPreferred");
    let saved = draft.connection();
    assert_eq!(saved.target.read_preference(), Some("secondaryPreferred"));
    assert_eq!(saved.target.options.len(), 2);
    let reopened = Draft::of((&saved, draft.picked.engine.clone()), PathBuf::new());
    assert_eq!(reopened.connection().target, saved.target);
    let other = reopened.with_engine(spec(LOCAL).engine);
    assert!(other.connection().target.read_preference().is_none());
}

#[gpui::test]
fn routing_tests_each_saved_endpoint_with_its_own_password(cx: &mut TestAppContext) {
    let mut draft = pasted("postgres://app@writer.example.com/shop");
    let reader = pasted("postgres://reports@reader.example.com/shop").connection();
    draft.picked.read_from = ReadFrom::Saved(reader.id);
    let writer = draft.connection();
    let world = world(vec![writer.clone(), reader.clone()]);
    for (connection, password) in [(writer.id, "writer"), (reader.id, "reader")] {
        world
            .block_on(world.secrets.set(SavedPassword {
                connection,
                password: password.into(),
            }))
            .unwrap();
    }
    let mut it = open(world, Subject::Saved(writer.id), cx);
    it.test();
    assert!(it.has_passed());
    it.retype(Field::Password, "typed");
    it.test_reader();
    assert!(it.has_passed());
    assert_eq!(it.sent_passwords(), ["writer", "reader"]);
}

#[gpui::test]
fn routing_shared_reader_uses_the_saved_password_only_for_its_original_host(
    cx: &mut TestAppContext,
) {
    let mut draft = pasted("postgres://app@writer.example.com/shop");
    draft.picked.read_from = ReadFrom::Address;
    draft.texts.reader = "reader.example.com".to_owned();
    let writer = draft.connection();
    let world = world(vec![writer.clone()]);
    world
        .block_on(world.secrets.set(SavedPassword {
            connection: writer.id,
            password: "shared".into(),
        }))
        .unwrap();
    let mut it = open(world, Subject::Saved(writer.id), cx);
    it.test_reader();
    assert!(it.has_passed());
    it.retype(Field::ReaderHost, "changed.example.com");
    it.test_reader();
    assert_eq!(it.gap(), Some(Field::Password));
    assert_eq!(it.sent_passwords(), ["shared"]);
}

#[test]
fn routing_only_the_selected_reader_can_suggest_production() {
    let mut draft = pasted(LOCAL);
    draft.texts.reader = "prod-reader.example.com".to_owned();
    assert_eq!(draft.environment(), Environment::Development);
    draft.picked.read_from = ReadFrom::Address;
    assert_eq!(draft.environment(), Environment::Production);
    draft.picked.environment = Some(Environment::Staging);
    assert_eq!(draft.environment(), Environment::Staging);
}

#[gpui::test]
fn a_shared_reader_cannot_break_its_writers_but_can_change_password(cx: &mut TestAppContext) {
    let reader = pasted("postgres://reports@reader.example.com/shop").connection();
    let mut writer = pasted(LOCAL);
    writer.picked.read_from = ReadFrom::Saved(reader.id);
    let mut other = writer.connection();
    other.id = ConnectionId::generate();
    other.name = "Other writer".into();
    let world = world(vec![reader.clone(), writer.connection(), other]);
    let secrets = Arc::clone(&world.secrets);
    let mut it = open(world, Subject::Saved(reader.id), cx);
    it.retype(Field::Database, "orders");
    it.retype(Field::Password, "updated");
    it.cx.simulate_keystrokes("cmd-enter");
    assert!(it.read(|form, _| form.trouble.is_some() && !form.is_saving));
    it.retype(Field::Database, "shop");
    it.cx.simulate_keystrokes("cmd-enter");
    let form = it.form.clone();
    wait_until(it.cx, |cx| form.read_with(cx, |form, _| !form.is_saving));
    assert!(it.read(|form, _| form.trouble.is_none()));
    let password = Runtime::new()
        .unwrap()
        .block_on(secrets.get(reader.id))
        .unwrap();
    assert!(password.is_some());
}

#[test]
fn read_only_is_saved_for_both_engines_and_survives_url_changes() {
    for url in [LOCAL, ATLAS] {
        let mut draft = pasted(url);
        assert!(!draft.connection().read_only);
        draft.picked.access = crate::console::Access::ReadOnly;
        let saved = draft.connection();
        assert!(saved.read_only);
        let reopened = Draft::of((&saved, draft.picked.engine), PathBuf::new());
        assert!(reopened.connection().read_only);
        assert!(reopened.import(&spec(RDS)).connection().read_only);
    }
}

#[gpui::test]
fn a_reader_already_incompatible_with_a_writer_can_be_renamed(cx: &mut TestAppContext) {
    let reader = pasted(LOCAL).connection();
    let mut writer = pasted(LOCAL);
    writer.picked.read_from = ReadFrom::Saved(reader.id);
    writer.picked.environment = Some(Environment::Production);
    let world = world(vec![reader.clone(), writer.connection()]);
    let store = world.saved().store;
    let mut it = open(world, Subject::Saved(reader.id), cx);
    it.form.update_in(it.cx, |form, window, cx| {
        form.boxes
            .texts
            .name
            .update(cx, |input, cx| input.focus(window, cx));
    });
    it.cx.simulate_keystrokes("cmd-a");
    it.cx.simulate_input("Shop reader");
    assert_eq!(
        it.read(|form, _| form.draft.connection().name),
        "Shop reader"
    );
    it.cx.simulate_keystrokes("cmd-enter");
    let form = it.form.clone();
    wait_until(it.cx, |cx| form.read_with(cx, |form, _| !form.is_saving));
    let saved = Runtime::new()
        .unwrap()
        .block_on(store.load(reader.id))
        .unwrap();
    assert_eq!(saved.name, "Shop reader");
}

#[gpui::test]
fn a_writer_linked_while_editing_blocks_the_save_and_keeps_the_old_password(
    cx: &mut TestAppContext,
) {
    use secrecy::ExposeSecret;

    let reader = pasted("postgres://reports@reader.example.com/shop").connection();
    let world = world(vec![reader.clone()]);
    let saved = world.saved();
    world
        .block_on(saved.secrets.set(SavedPassword {
            connection: reader.id,
            password: "original".into(),
        }))
        .unwrap();
    let mut it = open(world, Subject::Saved(reader.id), cx);
    it.retype(Field::Database, "orders");
    it.retype(Field::Password, "edited");
    let mut writer = pasted(LOCAL);
    writer.picked.read_from = ReadFrom::Saved(reader.id);
    let runtime = Runtime::new().unwrap();
    // Save before the sidebar can notify the form of the new writer.
    it.form.update_in(it.cx, |form, window, cx| {
        runtime
            .block_on(saved.store.create(writer.connection()))
            .unwrap();
        form.save(window, cx);
        assert!(form.is_saving);
    });
    let form = it.form.clone();
    wait_until(it.cx, |cx| form.read_with(cx, |form, _| !form.is_saving));
    assert!(it.read(|form, _| form.trouble.is_some()));
    assert_eq!(it.password(), "edited");
    let old = runtime
        .block_on(saved.secrets.get(reader.id))
        .unwrap()
        .unwrap();
    assert_eq!(old.expose_secret(), "original");
    let current = runtime.block_on(saved.store.load(reader.id)).unwrap();
    assert_eq!(current.target, reader.target);
}
