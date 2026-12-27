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
