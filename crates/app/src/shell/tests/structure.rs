use datawicket_core::{
    catalog::{
        CatalogObject, CompletionData, Field, ObjectDetail, ObjectKind, ObjectRef, PathKind,
        Relation, RelationSource,
    },
    connection::{Connection, EngineId},
};

use super::{
    connections::{Opened, open, open_on, table},
    *,
};
use crate::test_world::connection;

fn function() -> CatalogObject {
    CatalogObject {
        object: ObjectRef {
            kind: ObjectKind::Function,
            path: ["shop", "public", "refund(order_id bigint)"]
                .map(str::to_owned)
                .to_vec(),
        },
        estimated_rows: None,
        size_bytes: None,
    }
}

impl Opened<'_> {
    /// The objects that have a tab, and which tab is in front.
    pub fn structures(&mut self) -> (Vec<String>, usize) {
        self.shell.read_with(self.cx, |shell, cx| {
            let names = shell.tabs.iter().filter_map(|tab| match &tab.purpose {
                Purpose::Object(tab) => tab.read(cx).subject().1.path.last().cloned(),
                Purpose::Work(_) | Purpose::Form(_) | Purpose::Page(_) => None,
            });
            (names.collect(), shell.tabs.active_position())
        })
    }

    #[track_caller]
    pub fn wait_for_structures(&mut self, expected: (&[&str], usize)) {
        let names = expected.0.iter().map(|it| (*it).to_owned()).collect();
        self.wait_for(Self::structures, &(names, expected.1));
    }
}

/// "shop" with its tables listed in the sidebar.
fn open_shop(cx: &mut TestAppContext) -> Opened<'_> {
    let mut it = open("shop", cx);
    *it.database.catalog.lock().unwrap() = vec![table("customers"), table("orders"), function()];
    it.cx.simulate_keystrokes("down enter");
    it.wait_for_rows(&["shop*", "- customers", "- orders"]);
    it
}

#[gpui::test]
fn a_table_has_one_tab_that_is_gone_after_a_restart(cx: &mut TestAppContext) {
    let mut it = open_shop(cx);
    it.cx.simulate_keystrokes("alt-enter");
    it.wait_for_structures((&[], 0));
    it.cx
        .simulate_keystrokes("down alt-enter cmd-0 down alt-enter");
    it.wait_for_structures((&["customers", "orders"], 1));
    // The linked tables are beside it.
    assert!(it.layout.borrow().details.is_shown());

    it.cx.simulate_keystrokes("cmd-0 up alt-enter");
    it.wait_for_structures((&["customers", "orders"], 0));
    assert_eq!(it.layout.borrow().tabs.len(), 0);
}

#[gpui::test]
fn the_search_opens_a_structure_and_the_source_of_a_function(cx: &mut TestAppContext) {
    let mut it = open("shop", cx);
    *it.database.names.lock().unwrap() = Some(CompletionData {
        own_functions: vec![function().object],
        objects: vec![datawicket_core::catalog::CompletionObject {
            object: table("refunds").object,
            fields: vec![],
            sampled_documents: None,
        }],
        ..CompletionData::default()
    });
    let shop = it.connection("shop");
    it.open_session(shop);
    it.search("refund");
    let function = "refund(order_id bigint)";
    it.wait_for_found(&["refunds*", function]);
    it.cx.simulate_keystrokes("alt-enter");
    it.wait_for_structures((&["refunds"], 0));

    it.search("refund");
    it.wait_for_found(&["refunds*", function]);
    // A function has nothing but its source.
    it.cx.simulate_keystrokes("down alt-enter");
    it.wait_for_structures((&["refunds"], 0));
    it.cx.simulate_keystrokes("enter");
    it.wait_for_structures((&["refunds", function], 1));
}

#[gpui::test]
fn the_source_of_a_function_leaves_the_panel_as_it_was(cx: &mut TestAppContext) {
    let mut it = open("shop", cx);
    *it.database.names.lock().unwrap() = Some(CompletionData {
        own_functions: vec![function().object],
        ..CompletionData::default()
    });
    let shop = it.connection("shop");
    it.open_session(shop);
    let function = "refund(order_id bigint)";
    it.search("refund");
    it.wait_for_found(&["refund(order_id bigint)*"]);
    it.cx.simulate_keystrokes("enter");
    it.wait_for_structures((&[function], 0));
    let is_shown = |it: &Opened<'_>| it.shell.read_with(it.cx, |it, _| it.details.is_shown());
    assert!(!is_shown(&it));
}

#[gpui::test]
fn a_view_opens_from_the_menu_of_its_row(cx: &mut TestAppContext) {
    let mut it = open("shop", cx);
    let mut totals = table("order_totals");
    totals.object.kind = ObjectKind::View;
    *it.database.catalog.lock().unwrap() = vec![totals.clone()];
    *it.database.details.lock().unwrap() = vec![detail(totals.object, vec![])];
    it.cx.simulate_keystrokes("down enter");
    it.wait_for_rows(&["shop*", "- order_totals"]);
    for keys in ["down", "shift-f10", "down", "down", "enter"] {
        it.cx.simulate_keystrokes(keys);
        it.cx.run_until_parked();
    }
    it.wait_for_structures((&["order_totals"], 0));
}

#[gpui::test]
fn a_click_on_a_linked_table_opens_it(cx: &mut TestAppContext) {
    let mut it = open_shop(cx);
    *it.database.details.lock().unwrap() = vec![detail(
        table("orders").object,
        vec![to_customers("customer_id")],
    )];
    it.cx.simulate_keystrokes("down down alt-enter");
    it.wait_for_structures((&["orders"], 0));
    let is_described = |it: &mut Opened<'_>| it.database.described.lock().unwrap().len();
    it.wait_for(is_described, &1);
    it.cx.run_until_parked();
    let click = |it: &mut Opened<'_>| {
        let width = it.cx.update(|window, _| window.viewport_size().width);
        // The box of "customers" is the first one in the panel.
        let customers = point(width - px(290.), px(110.));
        it.cx.simulate_click(customers, Modifiers::none());
        it.structures()
    };
    it.wait_for(
        click,
        &(vec!["orders".to_owned(), "customers".to_owned()], 1),
    );
}

pub(super) fn to_customers(field: &str) -> Relation {
    Relation {
        name: "orders_customer_id_fkey".to_owned(),
        source: RelationSource::Declared,
        from: table("orders").object,
        from_fields: vec![field.to_owned()],
        to: table("customers").object,
        to_fields: vec!["id".to_owned()],
    }
}

fn detail(object: ObjectRef, relations: Vec<Relation>) -> ObjectDetail {
    ObjectDetail {
        object,
        estimated_rows: None,
        size_bytes: None,
        comment: None,
        fields: vec![],
        indexes: Some(vec![]),
        relations,
        constraints: vec![],
        sampled_documents: None,
    }
}

/// Of rows that can be changed.
pub(super) fn with_key(object: ObjectRef) -> ObjectDetail {
    let field = |name: &str| Field {
        path: vec![name.to_owned()],
        types: vec![],
        nullable: true,
        default: None,
        in_primary_key: name == "id",
        presence: 1.,
        path_kind: PathKind::OneField,
        mixed: None,
        examples: vec![],
        range: None,
        allowed_values: vec![],
        comment: None,
    };
    ObjectDetail {
        fields: ["id", "note"].map(field).to_vec(),
        ..detail(object, vec![])
    }
}

fn on(engine: &str, name: &str) -> Connection {
    Connection {
        name: name.to_owned(),
        engine: EngineId(engine.to_owned()),
        ..connection(Environment::Development)
    }
}

#[gpui::test]
fn a_new_query_goes_where_the_page_is_from(cx: &mut TestAppContext) {
    let world = World::with_urls(vec![
        on("mongo", "activity"),
        Connection {
            position: 1,
            ..on("postgres", "shop")
        },
    ]);
    let carts = CatalogObject {
        object: ObjectRef {
            kind: ObjectKind::Collection,
            path: ["activity", "carts"].map(str::to_owned).to_vec(),
        },
        estimated_rows: None,
        size_bytes: None,
    };
    *world.database.catalog.lock().unwrap() = vec![carts.clone()];
    *world.database.details.lock().unwrap() = vec![ObjectDetail {
        sampled_documents: Some(0),
        ..detail(carts.object, vec![])
    }];
    let mut it = open_on(world, "", cx);
    let activity = it.connection("activity");
    it.cx.simulate_keystrokes("down enter");
    it.wait_for_rows(&["activity*", "- carts", "shop"]);
    it.cx.simulate_keystrokes("down alt-enter");
    it.wait_for_structures((&["carts"], 0));
    it.cx.simulate_keystrokes("cmd-t");
    assert_eq!(it.consoles(), [(String::new(), Some(activity))]);
}
