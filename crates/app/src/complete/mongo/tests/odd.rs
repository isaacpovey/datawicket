use super::{super::*, activity, table};
use crate::complete::Suggestion;

/// Broken, half typed, or plainly odd.
const TEXTS: &[&str] = &[
    "",
    "}])",
    "db",
    "db.",
    "db..find({{ status: })",
    "db.carts.find({ \"shipping.co, status: \"open\" })",
    "db.carts.find({ 'status: 1 }) // it's\ndb.users.find({ email: 1 })",
    "db.carts.find({ $or: [{ status: \"open\", total: { $gt: ] } })",
    "db.carts.aggregate([{ $match: { status: 'open' }, { $group: { _id: \"$shipping.country\", n: { $sum: } } }",
    "const user = db.users.findOne({ _id: 1 ); if (user.plan.tier { print(user.email }",
    "for (const cart of db.carts.find()) { cart.items[0].sku; `${cart.status} ${`x${cart.total",
    "db.carts.updateOne({ status: open }, { $set: { \"items.0.qty\": 1, 'coupon': 'a\\'b' } })",
    "/unclosed [ pattern\ndb.carts.find({ status: /op'en/ }) / 2 / db.users.count()",
    "db.käse.find({ größe: '😀‍', 日本: \"語\" }).sort({ größe: 1 })",
    "function (a, { b, ...c }, [d] = db.users.findOne()) => { a.b; c.d }\r\n\tdb['carts']?.find?.({ status })",
    "const user = db.users.findOne(); user.plan.tier; user.plxx.tier; user.plan.seats.toFixed(); user?.plan?.tier; user.plan['tier']; user.email.length",
    "db.fs.files.find(); db.fs.files; db.users.find().toArray()[0].plan\n  .tier",
    "db.carts.find({status: \"open now\", \"shipping address\": 1, shipping.method: 1, coupon: \"x\"})",
    "db.carts.find({status:status.x, total:new Date(), coupon:other(), tags:\"gift\", \"status\":\"open\"})",
    "db.getCollection(\"odd names\").find({ \"first-name\": \"a\", 'a.b': 1, })\0\u{feff}",
];

/// The names with dots between them that a text starts with. A name with parentheses is a method.
fn path_from(text: &str) -> &str {
    let is_word = |it: char| it.is_alphanumeric() || "_$".contains(it);
    let mut end = text.find(|it| !is_word(it)).unwrap_or(text.len());
    while let Some(next) = text[end..].strip_prefix('.') {
        let length = next.find(|it| !is_word(it)).unwrap_or(next.len());
        if length == 0 || next[length..].starts_with('(') {
            break;
        }
        end += 1 + length;
    }
    &text[..end]
}

/// What is wrong once a suggestion is accepted, if anything is.
fn mistake(text: &str, suggestion: &Suggestion) -> Option<&'static str> {
    let Suggestion { inserts, label, .. } = suggestion;
    let mut changed = text.to_owned();
    changed.replace_range(inserts.replaces.clone(), &inserts.text);
    let written = &changed[inserts.replaces.start..];
    let after = &written[inserts.text.len()..];
    let before = &changed[..inserts.replaces.start];
    let is_word = |it: char| it.is_alphanumeric() || "_$\"'".contains(it);
    let is_quoted = inserts.text.contains(['"', '\'']);
    let ends_text = inserts.text.ends_with(['"', '\'']);
    if ends_text && after.starts_with(|it| is_word(it) || "[(".contains(it)) {
        return Some("something goes on behind the text");
    }
    if is_quoted {
        return None;
    }
    if after.starts_with(is_word) || before.ends_with(|it: char| it.is_alphanumeric()) {
        return Some("a part of the old name is left");
    }
    let is_path = label.contains('.') && inserts.text == *label;
    let goes_on = after.starts_with('[') || after.starts_with("?.");
    if is_path && (goes_on || path_from(written) != *label) {
        return Some("the name goes on");
    }
    None
}

/// Whatever is accepted, the name at the cursor is the one that was shown, and only the name that
/// was there goes away.
#[test]
fn accepting_writes_what_was_shown_in_place_of_the_whole_name() {
    let (catalog, samples) = (activity::catalog(), activity::samples());
    let mockup = table::MOCKUP.replace('‸', "");
    for text in TEXTS.iter().copied().chain([mockup.as_str()]) {
        for cursor in (0..=text.len()).filter(|it| text.is_char_boundary(*it)) {
            let answer = complete(CompleteRequest {
                text,
                cursor,
                catalog: &catalog,
                samples: &samples,
                database: activity::DATABASE,
                usage: &Usage::default(),
            });
            for suggestion in answer.suggestions {
                let label = &suggestion.label;
                let mistake = mistake(text, &suggestion);
                assert_eq!(mistake, None, "{label} at {cursor} in {text}");
                let inserts = suggestion.inserts;
                let range = inserts.replaces;
                assert!(
                    range.start <= cursor && cursor <= range.end,
                    "{cursor} in {text}"
                );
                assert!(inserts.text.is_char_boundary(inserts.cursor));
                let gone = text.get(range).unwrap().trim_matches(['"', '\'']);
                let is_word = |it: char| it.is_alphanumeric() || "_$-".contains(it);
                let mut names = gone.split('.').map(str::trim);
                let is_name = names.all(|it| it.chars().all(is_word)) || gone == "odd names";
                assert!(is_name, "{gone:?} at {cursor} in {text}");
            }
        }
    }
}

/// An accepted suggestion leaves everything else as valid as it was.
#[test]
fn accepting_in_a_whole_script_leaves_a_whole_script() {
    let (catalog, samples) = (activity::catalog(), activity::samples());
    let text = table::MOCKUP.replace('‸', "");
    assert!(!Tree::parse(&text).unwrap().has_errors);
    for cursor in 0..=text.len() {
        // Without a word to replace, the rest of the line may need a comma first
        let is_word = |it: char| it.is_alphanumeric() || "$_\"".contains(it);
        if !text[..cursor].ends_with(is_word) && !text[cursor..].starts_with(is_word) {
            continue;
        }
        let answer = complete(CompleteRequest {
            text: &text,
            cursor,
            catalog: &catalog,
            samples: &samples,
            database: activity::DATABASE,
            usage: &Usage::default(),
        });
        for Suggestion { inserts, label, .. } in answer.suggestions {
            let mut changed = text.clone();
            changed.replace_range(inserts.replaces, &inserts.text);
            let tree = Tree::parse(&changed).unwrap();
            assert!(!tree.has_errors, "{label} at {cursor}: {changed}");
        }
    }
}
