use datawicket_core::connection::{Reader, ReaderSource};

use super::*;
use crate::{
    data::resolving::Resolution,
    structure::Remedy,
    test_world::{connection, fake_rows::FakeRows},
};

pub(super) fn freeze_replica(world: &World) -> Arc<FakeRows> {
    let rows = &world.database.rows;
    let replica = Arc::new(FakeRows::default());
    *replica.rows.lock().unwrap() = rows.rows.lock().unwrap().clone();
    *replica.columns.lock().unwrap() = rows.columns.lock().unwrap().clone();
    *world.database.replica.lock().unwrap() = Some(Arc::clone(&replica));
    replica
}

fn paired(rows: i32, cx: &mut TestAppContext) -> (Opened<'_>, Connection, Arc<FakeRows>) {
    let world = world(Environment::Development, rows);
    let mut reader = connection(Environment::Development);
    reader.name = "shop reader".to_owned();
    reader.target.hosts[0].host = "replica".to_owned();
    world
        .block_on(world.saved().store.create(reader.clone()))
        .unwrap();
    let mut writer = world.connections[0].clone();
    writer.target.reader = Some(Reader {
        source: ReaderSource::Saved(reader.id),
        fallback: false,
    });
    world.save(writer);
    let replica = freeze_replica(&world);
    (open_ready(world, table("orders"), cx), reader, replica)
}

#[gpui::test]
fn changing_a_saved_reader_invalidates_the_page_and_its_continuation(cx: &mut TestAppContext) {
    let (mut it, mut reader, replica) = paired(450, cx);
    assert_eq!(it.ids().len(), 200);
    let old = it.read(|view, _| view.place());
    reader.name = "renamed".to_owned();
    it.world.save(reader.clone());
    it.let_answers_come();
    replica.holds.send_replace(true);
    it.go_to_end();
    wait_until(it.cx, |_| replica.asked.lock().unwrap().len() == 2);
    reader.target.hosts[0].host = "other".to_owned();
    it.world.save(reader);
    it.wait_for(|view| view.whereabouts == Whereabouts::Moved);
    replica.holds.send_replace(false);
    it.let_answers_come();
    assert!(it.read(|view, _| view.shown.is_none() && view.detail().is_none()));
    assert!(matches!(
        it.world.block_on(old.detail()),
        Err(ask::AskError::Moved)
    ));
    it.store(|rows| *rows = vec![order(501)]);
    it.act(|view, args| view.put_right(&Remedy::Reconnect, args));
    it.wait_until_read();
    assert_eq!(it.ids(), [Value::Int32(501)]);
    assert!(
        it.world.database.rows.asked.lock().unwrap()[0]
            .after
            .is_none()
    );
}

#[gpui::test]
fn a_draft_can_only_resume_paging_on_its_original_reader(cx: &mut TestAppContext) {
    let (mut it, reader, replica) = paired(450, cx);
    it.type_in((0, &[3]), "mine");
    let mut other = reader.clone();
    other.target.hosts[0].host = "other".to_owned();
    it.world.save(other);
    it.wait_for(|view| view.whereabouts == Whereabouts::Moved);
    it.act(DataView::read_more);
    it.save();
    it.let_answers_come();
    assert_eq!(it.rows()[0][3], text("mine"));
    assert!(it.saved().is_empty());
    assert_eq!(it.asks(), 0);
    assert_eq!(replica.asked.lock().unwrap().len(), 1);

    it.world.save(reader);
    it.wait_for(|view| view.whereabouts == Whereabouts::Here);
    for count in [400, 450] {
        it.act(DataView::read_more);
        it.wait_until_read();
        assert_eq!(it.ids(), (1..=count).map(Value::Int32).collect::<Vec<_>>());
    }
    assert_eq!(it.rows()[0][3], text("mine"));
    assert_eq!(it.changes(), 1);
}

#[gpui::test]
fn conflicts_and_saved_values_come_from_the_writer(cx: &mut TestAppContext) {
    let (mut it, _, replica) = paired(3, cx);
    it.type_in((0, &[3]), "mine");
    it.store(|rows| rows[0][3] = text("theirs"));
    it.save();
    it.wait_until_saved();
    let conflict = it.read(|view, _| view.conflict.clone()).unwrap();
    let clash = &conflict.found.clashes()[0];
    assert_eq!(clash.now, Some(text("theirs")));
    assert_eq!(clash.mine, Some(text("mine")));
    it.act(|view, args| view.resolve(Resolution::Mine, args));
    it.save();
    it.wait_until_saved();
    assert_eq!(it.rows()[0][3], text("mine"));
    assert_eq!(it.rows(), it.stored());
    assert_eq!(replica.rows.lock().unwrap()[0][3], Value::Null);
}

#[gpui::test]
fn a_deleted_row_stays_gone_when_the_replica_is_behind(cx: &mut TestAppContext) {
    let (mut it, _, _) = paired(3, cx);
    it.type_in((0, &[3]), "mine");
    it.store(|rows| {
        rows.remove(0);
    });
    it.save();
    it.wait_until_saved();
    assert_eq!(
        it.read(|view, _| view.conflict.clone().unwrap().found),
        conflict::Found::Gone
    );
    *it.world.database.rows.refuses.lock().unwrap() =
        Some(datawicket_core::engine::EngineError::Lost);
    it.act(|view, args| view.resolve(Resolution::Theirs, args));
    it.wait_until_read();
    assert!(it.read(|view, _| view.trouble.is_some()));
    it.act(|view, args| view.put_right(&Remedy::LoadAgain, args));
    it.wait_until_read();
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn retrying_a_failed_save_refresh_cannot_show_replica_values(cx: &mut TestAppContext) {
    let (mut it, _, _) = paired(3, cx);
    it.type_in((0, &[3]), "mine");
    *it.world.database.rows.refuses.lock().unwrap() =
        Some(datawicket_core::engine::EngineError::Lost);
    it.save();
    it.wait_until_saved();
    assert!(it.read(|view, _| view.trouble.is_some()));
    it.act(|view, args| view.put_right(&Remedy::LoadAgain, args));
    it.wait_until_read();
    assert_eq!(it.rows(), it.stored());
    assert_eq!(it.saved().len(), 1);
}

#[gpui::test]
fn pages_after_a_save_stay_on_the_writer_until_a_new_query(cx: &mut TestAppContext) {
    let (mut it, _, replica) = paired(210, cx);
    it.store(|rows| rows[209][3] = text("updated on writer"));
    it.type_in((0, &[3]), "mine");
    it.save();
    it.wait_until_saved();
    it.go_to_end();
    it.wait_until_read();
    assert_eq!(it.rows(), it.stored());
    assert_eq!(replica.asked.lock().unwrap().len(), 1);
    it.filter("id is Int32(210)");
    it.wait_until_read();
    assert_eq!(it.rows(), vec![order(210)]);
}

#[gpui::test]
fn restoring_the_original_connection_finishes_a_pending_writer_refresh(cx: &mut TestAppContext) {
    let (mut it, _, replica) = paired(210, cx);
    let writer = it.read(|view, _| view.connection.writer.clone());
    it.store(|rows| rows[209][3] = text("updated on writer"));
    it.type_in((0, &[3]), "mine");
    it.world.database.rows.holds_saves.send_replace(true);
    it.save();
    let rows = &it.world.database.rows;
    wait_until(it.cx, |_| !rows.saved.lock().unwrap().is_empty());
    it.world.save(Connection {
        environment: Environment::Staging,
        ..writer.clone()
    });
    it.wait_for(|view| view.whereabouts == Whereabouts::Moved);
    it.world.database.rows.holds_saves.send_replace(false);
    it.wait_until_saved();
    assert_eq!(it.asks(), 0);

    it.world.save(writer);
    it.wait_for(|view| view.whereabouts == Whereabouts::Here);
    it.wait_until_read();
    it.act(DataView::read_more);
    it.wait_until_read();
    assert_eq!(it.saved().len(), 1);
    assert_eq!(replica.asked.lock().unwrap().len(), 1);
    assert_eq!(it.rows(), it.stored());
}

#[gpui::test]
fn refresh_checks_the_writer_after_a_partial_or_uncertain_save(cx: &mut TestAppContext) {
    use datawicket_core::engine::EngineError;
    for error in [
        EngineError::Lost,
        EngineError::PartlySaved {
            saved: 1,
            error: Box::new(EngineError::Unsupported("unsupported edit".to_owned())),
        },
    ] {
        let (mut it, _, replica) = paired(3, cx);
        it.type_in((0, &[3]), "one");
        it.type_in((1, &[3]), "two");
        it.store(|rows| rows[0][3] = text("one"));
        *it.world.database.rows.refuses_save.lock().unwrap() = Some(error);
        it.save();
        it.wait_until_saved();
        assert!(it.changes() > 0);
        it.act(DataView::refresh);
        it.agree();
        it.wait_until_read();
        assert_eq!(it.rows(), it.stored());
        assert_eq!(it.saved().len(), 2);
        assert_eq!(replica.asked.lock().unwrap().len(), 1);
    }
}

#[gpui::test]
fn a_draft_after_a_failed_save_refresh_keeps_paging_on_the_writer(cx: &mut TestAppContext) {
    let (mut it, reader, replica) = paired(410, cx);
    it.store(|rows| {
        rows[209][3] = text("new");
        rows[409][3] = text("last");
    });
    it.type_in((0, &[3]), "saved");
    *it.world.database.rows.refuses.lock().unwrap() =
        Some(datawicket_core::engine::EngineError::Lost);
    it.save();
    it.wait_until_saved();
    assert!(it.read(|view, _| view.trouble.is_some()));
    it.store(|rows| rows.push(order(411)));
    let place = it.read(|view, _| view.place());
    assert_eq!(it.world.block_on(place.count(None)).unwrap(), 411);
    it.type_in((1, &[3]), "draft");
    it.act(|view, args| view.put_right(&Remedy::LoadAgain, args));
    it.wait_until_read();
    assert_eq!(it.rows()[1][3], text("draft"));
    assert_eq!(it.rows()[209][3], text("new"));
    let mut other = reader.clone();
    other.target.hosts[0].host = "moved".to_owned();
    it.world.save(other);
    it.wait_for(|view| view.whereabouts == Whereabouts::Moved);
    it.world.save(reader);
    it.wait_for(|view| view.whereabouts == Whereabouts::Here);
    it.act(DataView::read_more);
    it.wait_until_read();
    assert_eq!(it.rows()[1][3], text("draft"));
    assert_eq!(it.rows()[409][3], text("last"));
    assert_eq!(it.saved().len(), 1);
    assert_eq!(replica.asked.lock().unwrap().len(), 1);
}

#[gpui::test]
fn reconnecting_after_a_reader_change_checks_the_save_on_the_writer(cx: &mut TestAppContext) {
    let (mut it, mut reader, replica) = paired(3, cx);
    it.type_in((0, &[3]), "mine");
    it.world.database.rows.holds_saves.send_replace(true);
    it.save();
    let rows = &it.world.database.rows;
    wait_until(it.cx, |_| !rows.saved.lock().unwrap().is_empty());
    reader.target.hosts[0].port += 1;
    it.world.save(reader);
    it.wait_for(|view| view.whereabouts == Whereabouts::Moved);
    it.world.database.rows.holds_saves.send_replace(false);
    it.wait_until_saved();
    assert_eq!(it.stored()[0][3], text("mine"));
    it.act(|view, args| view.put_right(&Remedy::Reconnect, args));
    it.wait_until_read();
    assert_eq!(it.rows(), it.stored());
    assert_eq!(it.saved().len(), 1);
    assert_eq!(replica.asked.lock().unwrap().len(), 1);
}
