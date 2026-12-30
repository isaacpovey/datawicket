use crate::mcp::unknown::{Place, name_at, place};

#[test]
fn a_byte_offset_becomes_a_line_and_a_column() {
    let source = "select 'é',\n  nme\nfrom orders";
    for (offset, expected) in [
        (0, Some((1, 1))),
        (source.find(',').unwrap(), Some((1, 11))),
        (source.find("nme").unwrap(), Some((2, 3))),
        (source.len(), Some((3, 12))),
        // Inside a character, and outside the source.
        (source.find('é').unwrap() + 1, None),
        (source.len() + 1, None),
    ] {
        let expected = expected.map(|(line, column)| Place { line, column });
        assert_eq!(place((source, offset)), expected, "{offset}");
    }
}

#[test]
fn the_unknown_name_is_read_from_the_source() {
    for (source, expected) in [
        ("orders where", vec!["orders"]),
        ("Public.Orders)", vec!["public", "orders"]),
        (r#""Order ""lines""".id"#, vec![r#"Order "lines""#, "id"]),
        ("[Order [lines]]].id", vec!["Order [lines]", "id"]),
        ("[never closed", vec![]),
        ("prénom, x", vec!["prénom"]),
        ("o.", vec!["o"]),
        (r#""never closed"#, vec![]),
        ("(select 1)", vec![]),
        ("", vec![]),
    ] {
        assert_eq!(name_at((source, 0)), expected, "{source}");
    }
    assert!(name_at(("é", 1)).is_empty());
}
