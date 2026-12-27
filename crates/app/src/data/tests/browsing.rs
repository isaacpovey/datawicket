use datawicket_core::{browse::Sort, engine::EngineError};

use super::*;
use crate::{structure::Remedy, test_world::OpenBrowser};

fn numbered(ids: impl IntoIterator<Item = i32>) -> Vec<Value> {
    ids.into_iter().map(Value::Int32).collect()
}

impl Opened<'_> {
    /// What is dropped before the server is asked could not be late.
    #[track_caller]
    fn wait_for_asks(&mut self, asks: usize) {
        let asked = &self.world.database.rows.asked;
        wait_until(self.cx, |_| asked.lock().unwrap().len() == asks);
    }
}

fn footer(view: &DataView, cx: &App) -> String {
    let shown = view.shown.as_ref().unwrap();
    view.count_words(shown, cx)
}

#[gpui::test]
fn rows_come_a_page_at_a_time_as_somebody_goes_down(cx: &mut TestAppContext) {
    let mut it = open_orders(450, cx);
    assert_eq!(it.ids(), numbered(1..=200));
    assert_eq!(it.read(footer), "1–200 of about 1,840");
    // Somebody else adds a row before the ones that come next, and one after them.
    it.store(|rows| {
        rows.insert(0, order(0));
        rows.push(order(451));
    });
    while it.read(|view, _| view.shown.as_ref().unwrap().next != Next::End) {
        it.go_to_end();
        it.wait_until_read();
    }
    assert_eq!(it.asks(), 3);
    assert_eq!(it.ids(), numbered(1..=451));
    assert_eq!(it.read(footer), "451 rows");
}

#[gpui::test]
fn only_the_first_page_of_something_without_a_key(cx: &mut TestAppContext) {
    let world = world(Environment::Development, 450);
    *world.database.rows.has_no_key.lock().unwrap() = true;
    let mut it = open_ready(world, table("orders"), cx);
    it.go_to_end();
    it.let_answers_come();
    assert_eq!(it.asks(), 1);
    assert!(it.read(footer).starts_with("Only the first 200."));
}

#[gpui::test]
fn a_late_page_never_ends_up_among_other_rows(cx: &mut TestAppContext) {
    for order in [[2, 1], [1, 2]] {
        let mut it = open_orders(450, cx);
        it.world.database.rows.holds.send_replace(true);
        it.go_to_end();
        it.wait_for_asks(2);
        it.filter("customer_id is Int32(3)");
        it.wait_for_asks(3);
        it.answer_in_order(order);
        assert_eq!(it.ids(), numbered((3..=443).step_by(10)), "{order:?}");
    }
}

#[gpui::test]
fn only_the_last_filter_counts(cx: &mut TestAppContext) {
    for order in [[2, 1], [1, 2]] {
        let mut it = open_orders(30, cx);
        it.world.database.rows.holds.send_replace(true);
        it.filter("customer_id is Int32(3)");
        it.wait_for_asks(2);
        it.filter("customer_id is Int32(4)");
        it.wait_for_asks(3);
        it.answer_in_order(order);
        assert_eq!(it.ids(), numbered([4, 14, 24]), "{order:?}");
    }
}

#[gpui::test]
fn a_failure_keeps_the_rows_and_says_that_they_are_old(cx: &mut TestAppContext) {
    let mut it = open_orders(450, cx);
    *it.world.database.rows.refuses.lock().unwrap() = Some(EngineError::Lost);
    it.press("cmd-r");
    it.wait_for(|view| view.trouble.is_some());
    assert_eq!(it.ids().len(), 200);
    assert!(it.read(footer).ends_with("from before"));
    // It does not go on asking by itself.
    let asks = it.asks();
    it.go_to_end();
    it.let_answers_come();
    assert_eq!(it.asks(), asks);
    it.act(|view, (window, cx)| view.put_right(&Remedy::LoadAgain, (window, cx)));
    it.wait_until_read();
    assert!(it.read(|view, _| view.trouble.is_none()));
}

#[gpui::test]
fn a_sign_in_to_aws_can_be_cancelled_and_started_again(cx: &mut TestAppContext) {
    let world = world(Environment::Development, 30);
    *world.database.refuses.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: "reader".to_owned(),
    });
    let mut it = open(world, table("orders"), cx);
    it.wait_for(|view| view.trouble.is_some());
    let offer = it.read(|view, _| view.trouble.clone().unwrap().remedy.unwrap());
    let sign_in = |view: &mut DataView, (window, cx): InWindow<'_, '_>| {
        view.put_right(&offer, (window, cx));
    };

    let browser = OpenBrowser::default();
    let signs_in = it.read(|view, _| view.services.sign_in_to_aws.clone());
    it.act(|view, _| view.services.sign_in_to_aws = browser.sign_in());
    it.act(sign_in);
    assert_eq!(browser.waiting(), 1);
    it.press("cmd-.");
    assert!(it.read(|view, _| view.signing_in.is_none()));
    wait_until(it.cx, |_| browser.waiting() == 0);

    it.act(|view, _| view.services.sign_in_to_aws = signs_in);
    it.act(sign_in);
    it.wait_for(|view| view.shown.is_some());
    assert!(it.read(|view, _| view.trouble.is_none() && view.signing_in.is_none()));
}

#[gpui::test]
fn a_failed_sign_in_to_aws_is_not_hidden_by_an_earlier_question(cx: &mut TestAppContext) {
    let world = world(Environment::Development, 30);
    *world.database.refuses.lock().unwrap() = Some(EngineError::AwsSessionExpired {
        profile: "reader".to_owned(),
    });
    let mut it = open(world, table("orders"), cx);
    it.wait_for(|view| view.trouble.is_some());
    for ask in [
        DataView::refresh,
        DataView::open_as_query,
        |view: &mut DataView, context: InWindow<'_, '_>| view.look_for(vec![], context),
    ] {
        let failed = Err("nobody signed in".to_owned());
        it.act(|view, (window, cx)| {
            ask(view, (window, cx));
            view.finish_signing_in(failed, (window, cx));
        });
        // Time for the answer to come.
        std::thread::sleep(std::time::Duration::from_millis(50));
        it.cx.run_until_parked();
        let remedy = it.read(|view, _| view.trouble.clone().unwrap().remedy);
        assert_eq!(remedy, Some(Remedy::LoadAgain));
    }
}

#[gpui::test]
fn a_filter_that_fails_can_be_changed(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    *it.world.database.rows.refuses.lock().unwrap() = Some(EngineError::Driver("no".to_owned()));
    it.filter("customer_id is Int32(3)");
    it.wait_for(|view| view.trouble.is_some());
    assert_eq!(it.ids().len(), 30);
    it.filter("");
    it.wait_until_read();
    assert_eq!(it.asked_with().last(), Some(&None));
    assert_eq!(it.ids().len(), 30);
}

#[gpui::test]
fn a_header_sorts_and_a_large_table_asks_first(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    let sort = |descending| Sort {
        path: vec!["id".to_owned()],
        descending,
    };
    it.act(|view, (window, cx)| view.sort_by_column(0, (window, cx)));
    it.wait_until_read();
    it.act(|view, (window, cx)| view.sort_by_column(0, (window, cx)));
    it.wait_until_read();
    assert_eq!(it.ids()[0], Value::Int32(30));
    let sorts = it.world.database.rows.asked.lock().unwrap().clone();
    let sorts: Vec<_> = sorts.into_iter().map(|it| it.sort).collect();
    assert_eq!(sorts, [None, Some(sort(false)), Some(sort(true))]);

    let mut large = orders();
    large.estimated_rows = Some(48_000_000);
    *it.world.database.details.lock().unwrap() = vec![large];
    it.press("cmd-r");
    it.wait_for(|view| view.detail().unwrap().estimated_rows == Some(48_000_000));
    let asks = it.asks();
    it.act(|view, (window, cx)| view.sort_by_column(3, (window, cx)));
    it.refuse();
    assert_eq!(it.asks(), asks);
    it.act(|view, (window, cx)| view.sort_by_column(3, (window, cx)));
    it.agree();
    it.wait_until_read();
    assert_eq!(it.asks(), asks + 1);
}

#[gpui::test]
fn a_value_makes_a_filter_within_the_one_there_is(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.select(2, &[1]);
    it.act(|view, (window, cx)| view.filter_by_value(Test::Is, (window, cx)));
    it.wait_for(|view| view.wanted.filter.is_some());
    it.wait_until_read();
    assert_eq!(it.ids(), numbered([3, 13, 23]));
    it.select(1, &[0]);
    it.act(|view, (window, cx)| view.filter_by_value(Test::IsNot, (window, cx)));
    it.wait_for(|view| view.wanted.filter.as_ref().unwrap().contains("not"));
    it.wait_until_read();
    assert_eq!(it.ids(), numbered([3, 23]));
    let filter = "customer_id is Int32(3) and id not Int32(13)".to_owned();
    assert_eq!(it.read(|view, cx| view.filter.typed(cx)), Some(filter));
}

fn total(view: &DataView, _: &App) -> Total {
    view.shown.as_ref().unwrap().total
}

#[gpui::test]
fn an_exact_count_belongs_to_the_rows_on_screen(cx: &mut TestAppContext) {
    let mut it = open_orders(450, cx);
    it.act(|view, (_, cx)| view.count_exactly(cx));
    it.let_answers_come();
    assert_eq!(it.read(footer), "1–200 of 450");
    // There are as many in another order.
    it.act(|view, (window, cx)| view.sort_by_column(0, (window, cx)));
    it.wait_until_read();
    assert_eq!(it.read(footer), "1–200 of 450");

    it.world.database.rows.holds.send_replace(true);
    it.world.database.rows.holds_counts.send_replace(true);
    it.filter("status is Text(\"pending\")");
    // Counts what is still on screen.
    it.act(|view, (_, cx)| view.count_exactly(cx));
    let counted = |it: &Opened<'_>| it.world.database.rows.counted.lock().unwrap().clone();
    let filters = [None, None];
    wait_until(it.cx, |_| {
        it.world.database.rows.counted.lock().unwrap().len() == 2
    });
    assert_eq!(counted(&it), filters);
    it.world.database.rows.holds.send_replace(false);
    it.wait_until_read();
    assert_eq!(it.read(footer), "1–200 of more");
    it.world.database.rows.holds_counts.send_replace(false);
    it.let_answers_come();
    assert_eq!(it.read(footer), "1–200 of more");
}

#[gpui::test]
fn a_count_from_before_a_save_or_a_refresh_is_dropped(cx: &mut TestAppContext) {
    let mut it = open_orders(450, cx);
    let count = |it: &mut Opened<'_>| {
        it.act(|view, (_, cx)| view.count_exactly(cx));
        it.wait_for(|view| view.shown.as_ref().unwrap().counting.is_none());
        assert_eq!(it.read(total), Total::Exactly(450));
    };
    count(&mut it);
    it.press("cmd-r");
    it.let_answers_come();
    assert_eq!(it.read(total), Total::About(1_840));

    count(&mut it);
    it.world.database.rows.holds_counts.send_replace(true);
    it.act(|view, (_, cx)| view.count_exactly(cx));
    let counted = &it.world.database.rows.counted;
    wait_until(it.cx, |_| counted.lock().unwrap().len() == 3);
    it.select(0, &[0]);
    it.press("cmd-backspace");
    it.save();
    it.wait_until_saved();
    assert_eq!(it.read(total), Total::About(1_840));
    it.world.database.rows.holds_counts.send_replace(false);
    it.let_answers_come();
    assert_eq!(it.read(total), Total::About(1_840));
}

#[gpui::test]
fn a_count_that_failed_can_be_asked_again(cx: &mut TestAppContext) {
    let mut it = open_orders(450, cx);
    let refusal = EngineError::Driver("no".to_owned());
    *it.world.database.rows.refuses_count.lock().unwrap() = Some(refusal);
    it.act(|view, (_, cx)| view.count_exactly(cx));
    it.let_answers_come();
    assert!(it.read(|view, _| view.notice.is_some()));
    assert_eq!(it.read(total), Total::About(1_840));
    it.act(|view, (_, cx)| view.count_exactly(cx));
    it.let_answers_come();
    assert_eq!(it.read(total), Total::Exactly(450));
}

#[gpui::test]
fn what_leads_on_starts_from_the_rows_on_screen(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.filter("customer_id is Int32(3)");
    it.wait_until_read();
    it.world.database.rows.holds.send_replace(true);
    it.filter("customer_id is Int32(4)");
    it.act(|view, (window, cx)| view.open_as_query((window, cx)));
    let asked = Rc::clone(&it.asked);
    wait_until(it.cx, |_| !asked.borrow().is_empty());
    let [DataEvent::OpenQuery(source)] = &asked.borrow()[..] else {
        panic!("it opens a query");
    };
    assert!(source.contains("Int32(3)"));
    it.select(0, &[0]);
    it.act(|view, (window, cx)| view.filter_by_value(Test::IsNot, (window, cx)));
    it.world.database.rows.holds.send_replace(false);
    it.let_answers_come();
    let filter = "customer_id is Int32(3) and id not Int32(3)";
    assert_eq!(it.asked_with().last(), Some(&Some(filter.to_owned())));
}

#[gpui::test]
fn a_key_leads_to_the_row_it_points_to(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.select(4, &[1]);
    it.act(|view, (_, cx)| view.open_linked(cx));
    let customer = Condition {
        path: vec!["id".to_owned()],
        test: Test::Is(Value::Int32(5)),
    };
    let expected = DataEvent::OpenRows(table("customers"), vec![customer.clone()]);
    assert_eq!(it.asked.borrow()[..], [expected]);
    it.select(4, &[2]);
    it.act(|view, (_, cx)| view.open_linked(cx));
    assert_eq!(it.asked.borrow().len(), 1);

    // Counted once for each row, however often it is drawn.
    for _ in 0..2 {
        it.act(|view, (window, cx)| {
            view.details((window, cx));
        });
    }
    it.wait_for(|view| view.linked.links[0].count != linked::Count::Asking);
    assert_eq!(it.world.database.rows.counted.lock().unwrap().len(), 1);
    it.select(5, &[1]);
    it.act(|view, (window, cx)| {
        view.details((window, cx));
    });
    assert_ne!(
        it.read(|view, _| view.linked.links[0].link.conditions.clone()),
        [customer]
    );
}

#[gpui::test]
fn a_linked_row_is_the_first_thing_that_is_read(cx: &mut TestAppContext) {
    let one = Condition {
        path: vec!["id".to_owned()],
        test: Test::Is(Value::Int32(7)),
    };
    let world = world(Environment::Development, 30);
    let mut it = open_where(world, (table("orders"), vec![one]), cx);
    it.wait_for(|view| view.shown.is_some());
    assert_eq!(it.ids(), numbered([7]));
    assert_eq!(it.asked_with(), [Some("id is Int32(7)".to_owned())]);
}

#[gpui::test]
fn what_is_shown_opens_as_a_query(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.act(|view, (window, cx)| view.open_as_query((window, cx)));
    let asked = Rc::clone(&it.asked);
    wait_until(it.cx, |_| !asked.borrow().is_empty());
    assert!(matches!(asked.borrow()[..], [DataEvent::OpenQuery(_)]));
}

#[gpui::test]
fn what_is_shown_goes_away_when_it_is_from_another_server(cx: &mut TestAppContext) {
    let mut it = open_orders(30, cx);
    it.world.database.rows.holds.send_replace(true);
    it.press("cmd-r");
    it.change_connection(|it| it.target.database = Some("archive".to_owned()));
    it.wait_for(|view| view.trouble.is_some());
    it.world.database.rows.holds.send_replace(false);
    it.let_answers_come();
    assert!(it.read(|view, _| view.shown.is_none()));
    let asks = it.asks();
    it.filter("id is Int32(1)");
    it.let_answers_come();
    assert_eq!(it.asks(), asks);
    it.act(|view, (window, cx)| view.put_right(&Remedy::Reconnect, (window, cx)));
    it.wait_for(|view| view.shown.is_some());
    assert_eq!(it.asks(), asks + 1);
}

#[gpui::test]
fn the_filter_box_suggests_columns_and_runs_with_return(cx: &mut TestAppContext) {
    let world = world(Environment::Development, 30);
    *world.database.names.lock().unwrap() = Some(crate::complete::sql::tests::shop::data());
    let mut it = open_ready(world, table("orders"), cx);
    it.press("cmd-f");
    let typed = |it: &mut Opened<'_>| it.read(|view, cx| view.filter.typed(cx));
    for _ in 0..200 {
        // The names may still be on their way.
        it.press("cmd-a backspace");
        it.cx.simulate_input("sta");
        it.let_answers_come();
        it.press("tab");
        if typed(&mut it).as_deref() == Some("status") {
            break;
        }
        it.press("cmd-f");
    }
    assert_eq!(typed(&mut it).as_deref(), Some("status"));
    assert_eq!(it.asked_with(), [None]);
    it.act(|view, (window, cx)| view.filter.show("id is Int32(3)", (window, cx)));
    it.press("enter");
    it.wait_until_read();
    assert_eq!(it.ids(), numbered([3]));
}

#[gpui::test]
fn rows_that_nobody_sorted_have_the_order_that_the_server_says(cx: &mut TestAppContext) {
    let mut names = vec![];
    for is_sorted in [true, false] {
        let world = world(Environment::Development, 3);
        if !is_sorted {
            *world.database.rows.order_at_first.lock().unwrap() = None;
        }
        let mut it = open_ready(world, table("orders"), cx);
        names.push(it.read(|view, _| view.order_at_first()));
        it.act(|view, (window, cx)| view.open_as_query((window, cx)));
        let asked = Rc::clone(&it.asked);
        wait_until(it.cx, |_| !asked.borrow().is_empty());
        let [DataEvent::OpenQuery(source)] = &asked.borrow()[..] else {
            panic!("it opens a query");
        };
        assert_eq!(source.contains("order by id"), is_sorted);
    }
    assert_ne!(names[0], names[1]);
}

#[gpui::test]
fn routing_grid_reloads_on_a_route_change_and_keeps_pending_edits(cx: &mut TestAppContext) {
    use datawicket_core::connection::{HostPort, Reader, ReaderSource};
    let world = world(Environment::Development, 2);
    let mut saved = world.connections[0].clone();
    saved.target.reader = Some(Reader {
        source: ReaderSource::Address(HostPort {
            host: "reader.example.com".to_owned(),
            port: 5432,
        }),
        fallback: true,
    });
    world.save(saved);
    let mut it = open_ready(world, table("orders"), cx);
    it.store(|rows| rows.push(order(3)));
    it.act(DataView::toggle_reads);
    it.wait_for(|view| view.shown.is_some() && view.detail().is_some());
    assert_eq!(it.ids(), numbered(1..=3));
    assert_eq!(it.read(|view, _| view.reads), ReadRoute::Writer);

    it.type_in((0, &[3]), "call first");
    it.act(DataView::toggle_reads);
    assert_eq!(it.read(|view, _| view.reads), ReadRoute::Writer);
    assert!(it.read(|view, _| view.has_unsaved()));
}
