use datawicket_core::catalog::{ObjectDetail, ObjectRef};
use gpui::{Pixels, px};

use super::{super::diagram::*, column, detail, orders, relation, table};

fn drawn(detail: &ObjectDetail) -> Diagram {
    diagram(detail, &detail.relations.iter().collect::<Vec<_>>()).unwrap()
}

fn find<'a>(diagram: &'a Diagram, object: &ObjectRef) -> &'a TableBox {
    let mut boxes = diagram.boxes.iter();
    boxes.find(|it| it.object == *object).unwrap()
}

/// The middle of a key's row, worked out from the outside.
fn row(diagram: &Diagram, table_name: &str, key: &str) -> End {
    let table = find(diagram, &table(table_name));
    let above = table.keys.iter().take_while(|it| it.shown != key).count();
    assert!(above < table.keys.len(), "{table_name} has no {key}");
    End {
        side: table.side,
        y: table.top + HEADER_HEIGHT + ROW_HEIGHT * above + ROW_HEIGHT / 2.,
    }
}

fn ends(diagram: &Diagram) -> Vec<(End, End)> {
    diagram.lines.iter().map(|it| (it.from, it.to)).collect()
}

fn overlaps<T: PartialOrd>((one_start, one_end): (T, T), (start, end): (T, T)) -> bool {
    one_start < end && start < one_end
}

/// Where lines may end at it.
fn rows_of(table: &TableBox) -> Vec<End> {
    let end = |above| End {
        side: table.side,
        y: table.top + HEADER_HEIGHT + ROW_HEIGHT * above + ROW_HEIGHT / 2.,
    };
    (0..table.keys.len()).map(end).collect()
}

fn check(diagram: &Diagram) {
    for (position, one) in diagram.boxes.iter().enumerate() {
        assert!(one.top >= px(0.));
        assert!(one.top + one.height() <= diagram.height);
        for other in &diagram.boxes[position + 1..] {
            let spans = [one, other].map(|it| (it.top, it.top + it.height()));
            let is_apart = one.side != other.side || !overlaps(spans[0], spans[1]);
            assert!(is_apart, "{} is on {}", one.name, other.name);
        }
    }
    for line in &diagram.lines {
        assert!(Side::Left.edge() < line.lane && line.lane < Side::Right.edge());
        for end in [line.from, line.to] {
            let is_at_a_row = diagram
                .boxes
                .iter()
                .any(|table| rows_of(table).contains(&end));
            assert!(is_at_a_row);
        }
    }
    check_lines_stay_apart(diagram);
}

/// Two lines may only run on top of each other on the way to a key they share.
fn check_lines_stay_apart(diagram: &Diagram) {
    for (position, one) in diagram.lines.iter().enumerate() {
        for other in &diagram.lines[position + 1..] {
            assert!(!run_on_each_other(one, other), "{one:?} {other:?}");
        }
    }
}

fn run_on_each_other(one: &Line, other: &Line) -> bool {
    let ends = [one.from, one.to].into_iter();
    let pairs = ends.flat_map(|end| [(end, other.from), (end, other.to)]);
    let across_each_other = |(end, its): (End, End)| {
        end != its && end.y == its.y && overlaps(across((end, one)), across((its, other)))
    };
    let has_same_lane = (one.lane - other.lane).abs() < f32::EPSILON;
    let along_each_other = has_same_lane && overlaps(along(one), along(other));
    pairs.into_iter().any(across_each_other) || one.from != other.from && along_each_other
}

/// The stretch from a key to the lane of its line, as shares of the width.
fn across((end, line): (End, &Line)) -> (f32, f32) {
    let edge = end.side.edge();
    (edge.min(line.lane), edge.max(line.lane))
}

fn along(line: &Line) -> (Pixels, Pixels) {
    let (from, to) = (line.from.y, line.to.y);
    (from.min(to), from.max(to))
}

#[test]
fn lines_join_the_keys_of_the_tables_in_the_mock_up() {
    let diagram = drawn(&orders());
    check(&diagram);
    let names: Vec<_> = diagram.boxes.iter().map(|it| it.name.as_ref()).collect();
    let expected = [
        "orders",
        "customers",
        "stores",
        "line_items",
        "shipments",
        "refunds",
    ];
    assert_eq!(names, expected);
    let row = |table, key| row(&diagram, table, key);
    let id = row("orders", "id");
    assert_eq!(
        ends(&diagram),
        [
            (row("orders", "customer_id"), row("customers", "id")),
            (row("orders", "store_id"), row("stores", "id")),
            (id, row("line_items", "order_id")),
            (id, row("shipments", "order_id")),
            (id, row("refunds", "order_id")),
        ]
    );
    assert_eq!(find(&diagram, &table("orders")).side, Side::Right);
    assert_eq!(find(&diagram, &table("customers")).side, Side::Left);
}

#[test]
fn a_table_with_nothing_linked_has_no_diagram() {
    let lonely = detail(table("orders"), vec![column("id")]);
    assert_eq!(diagram(&lonely, &[]), None);
}

#[test]
fn a_table_that_links_to_itself_is_drawn_once() {
    let employees = ObjectDetail {
        relations: vec![relation("employees.manager_id", "employees.id")],
        ..detail(
            table("employees"),
            ["id", "manager_id"].map(column).to_vec(),
        )
    };
    let diagram = drawn(&employees);
    check(&diagram);
    assert_eq!(diagram.boxes.len(), 1);
    let expected = (
        row(&diagram, "employees", "manager_id"),
        row(&diagram, "employees", "id"),
    );
    assert_eq!(ends(&diagram), [expected]);
}

#[test]
fn a_table_that_links_to_itself_shares_its_key_with_others() {
    let employees = ObjectDetail {
        relations: vec![
            relation("employees.manager_id", "employees.id"),
            relation("badges.employee_id", "employees.id"),
        ],
        ..detail(
            table("employees"),
            ["id", "manager_id"].map(column).to_vec(),
        )
    };
    let diagram = drawn(&employees);
    check(&diagram);
    assert_eq!(diagram.lines.len(), 2);
}

#[test]
fn two_keys_to_different_columns_of_one_table_end_apart() {
    let orders = ObjectDetail {
        relations: vec![
            relation("orders.customer_id", "customers.id"),
            relation("orders.customer_mail", "customers.mail"),
        ],
        ..detail(
            table("orders"),
            ["id", "customer_id", "customer_mail"].map(column).to_vec(),
        )
    };
    let diagram = drawn(&orders);
    check(&diagram);
    assert_eq!(diagram.boxes.len(), 2);
    let row = |table, key| row(&diagram, table, key);
    let expected = [
        (row("orders", "customer_id"), row("customers", "id")),
        (row("orders", "customer_mail"), row("customers", "mail")),
    ];
    assert_eq!(ends(&diagram), expected);
}

#[test]
fn columns_that_look_the_same_keep_their_own_lines() {
    let orders = ObjectDetail {
        relations: vec![
            relation("orders.a b", "customers.id"),
            relation("orders.a\tb", "stores.id"),
        ],
        ..detail(table("orders"), ["a b", "a\tb"].map(column).to_vec())
    };
    let diagram = drawn(&orders);
    check(&diagram);
    let [one, other] = diagram.lines.as_slice() else {
        panic!("{:?}", diagram.lines);
    };
    assert_ne!(one.from, other.from);
}

#[test]
fn every_column_of_a_key_has_its_own_line() {
    let shipments = ObjectDetail {
        relations: vec![relation("shipments.region,number", "parcels.area,code")],
        ..detail(
            table("shipments"),
            ["number", "region"].map(column).to_vec(),
        )
    };
    let diagram = drawn(&shipments);
    check(&diagram);
    let row = |table, key| row(&diagram, table, key);
    let expected = [
        (row("shipments", "region"), row("parcels", "area")),
        (row("shipments", "number"), row("parcels", "code")),
    ];
    assert_eq!(ends(&diagram), expected);
}

#[test]
fn two_links_between_the_same_tables_share_a_box() {
    let orders = ObjectDetail {
        relations: vec![
            relation("orders.billing_id", "addresses.id"),
            relation("orders.shipping_id", "addresses.id"),
            relation("addresses.first_order_id", "orders.id"),
        ],
        ..detail(
            table("orders"),
            ["id", "billing_id", "shipping_id"].map(column).to_vec(),
        )
    };
    let diagram = drawn(&orders);
    check(&diagram);
    assert_eq!(diagram.boxes.len(), 2);
    assert_eq!(diagram.lines.len(), 3);
    let addresses = find(&diagram, &table("addresses"));
    let keys: Vec<_> = addresses.keys.iter().map(|it| it.shown.as_ref()).collect();
    assert_eq!(keys, ["id", "first_order_id"]);
}

#[test]
fn a_table_in_another_schema_says_so() {
    let mut orders = orders();
    orders.relations[0].to.path[1] = "crm".to_owned();
    let diagram = drawn(&orders);
    assert_eq!(diagram.boxes[1].name, "crm.customers");
    assert_eq!(diagram.boxes[2].name, "stores");
}

/// 300 columns, of which the first ones link to other tables, and the rest are linked to.
fn wide(needed: usize, others: usize) -> ObjectDetail {
    let columns = (0..300).map(|at| column(&format!("c{at}"))).collect();
    let up = (0..needed).map(|at| relation(&format!("wide.c{at}"), &format!("needed{at}.id")));
    let down =
        (0..others).map(|at| relation(&format!("other{at}.wide_id"), &format!("wide.c{}", at % 3)));
    ObjectDetail {
        relations: up.chain(down).collect(),
        ..detail(table("wide"), columns)
    }
}

#[test]
fn no_boxes_overlap_whatever_is_linked() {
    for needed in 0..=16 {
        for others in 0..=16 {
            let wide = wide(needed, others);
            if needed + others > 0 {
                let diagram = drawn(&wide);
                check(&diagram);
                assert_eq!(diagram.lines.len(), (needed + others).min(12));
            }
        }
    }
}

/// Where one line runs across the other.
fn crosses(one: &Line, other: &Line) -> bool {
    let is_between =
        |y: Pixels, line: &Line| line.from.y.min(line.to.y) < y && y < line.from.y.max(line.to.y);
    let reaches = |end: End, lane: f32| match end.side {
        Side::Left => lane < one.lane,
        Side::Right => lane > one.lane,
    };
    [one.from, one.to]
        .into_iter()
        .any(|end| reaches(end, other.lane) && is_between(end.y, other))
}

#[test]
fn lines_to_the_tables_it_needs_never_cross() {
    for needed in 1..=16 {
        let lines = drawn(&wide(needed, 0)).lines;
        for one in &lines {
            assert!(!lines.iter().any(|other| crosses(one, other)), "{needed}");
        }
    }
}

#[test]
fn tables_after_the_twelfth_are_counted() {
    for (linked, left_out) in [(12, 0), (13, 1), (40, 28)] {
        let diagram = drawn(&wide(linked, 0));
        assert_eq!(diagram.boxes.len(), 13);
        assert_eq!(diagram.left_out, left_out);
    }
}
