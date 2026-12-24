//! Halves of names, quotes and comments, with the cursor at every place in them.

use super::{super::*, shop};

const ODD: &[&str] = &[
    r#"select $$select "ord$$"#,
    r#"select $$select 'pa$$, "Tot from billing.invoices"#,
    r#"do $a$ select $b$ select "ord $c$ "st $b$ from orders $a$"#,
    r#"do $a$ select $b$ select "ord $a$ o $b$"#,
    "select $$ord",
    "select $tag$ $ta",
    r#"select * from "ord"#,
    r#"select * from """ o where o."" = ''''"#,
    "select * from orders where status = 'pa and note = 'x'",
    r"select * from orders where status = e'it\'s",
    "select /* /* ord */ or */ st -- or\nfrom orders /* or",
    "select -- \"ord\n\"ord -- \"",
    r#"select "straße".größe, 'é‽', € from "Größe" ö join orders on ö."#,
    "with a as (select st from (orders o join",
    r#")) o. . ..st from orders o)(;;'";"#,
    "insert into orders (id, st) values ('pa",
];

#[test]
fn a_cursor_anywhere_replaces_only_what_is_around_it() {
    let catalog = Catalog::new(shop::data());
    for text in ODD {
        for cursor in 0..=text.len() + 1 {
            let found = complete(CompleteRequest {
                text,
                cursor,
                catalog: &catalog,
                usage: &Usage::default(),
            });
            for Suggestion { inserts, .. } in found {
                let range = inserts.replaces;
                let holds_cursor = range.start <= cursor && cursor <= range.end;
                assert!(holds_cursor, "{cursor} in {text}");
                assert!(text.get(range).is_some(), "{cursor} in {text}");
            }
            named_at(NameRequest {
                text,
                offset: cursor,
                catalog: &catalog,
            });
        }
    }
}
