use std::{
    fmt::Write,
    sync::Arc,
    time::{Duration, Instant},
};

use datawicket_core::catalog::{CompletionData, CompletionObject};

use super::{super::*, activity};

const COLLECTIONS: usize = 500;
const FIELDS: usize = 200;
const LINES: usize = 500;

/// The budget is 50 ms in an optimised build. This is far more than it takes without optimisation,
/// so that only work that grows faster than the script or the database fails on a slow machine.
const ALLOWED: Duration = Duration::from_millis(500);
/// Something else may keep the machine busy during one of them.
const ATTEMPTS: usize = 3;
/// What a thread for work in the background has on macOS.
const STACK_BYTES: usize = 512 * 1024;

/// Every collection was sampled, and has many fields.
fn large_database() -> (Catalog, Samples) {
    let fields = (0..FIELDS).map(|number| match number % 10 {
        0 => format!("part_{number} object 1"),
        _ => format!(
            "part_{}/field_{number} string 0.5 a b",
            number - number % 10
        ),
    });
    let fields: Vec<_> = fields.map(|it| activity::field(&it)).collect();
    let objects = (0..COLLECTIONS).map(|number| CompletionObject {
        object: activity::collection(activity::DATABASE, &format!("orders_{number}")),
        fields: fields.clone(),
        sampled_documents: Some(1_000),
    });
    let objects: Vec<_> = objects.collect();
    let samples = objects
        .iter()
        .map(|it| (it.object.clone(), Shape::of(it).map(Arc::new)));
    let samples = samples.collect();
    let data = CompletionData {
        objects,
        ..CompletionData::default()
    };
    (Catalog::new(data), samples)
}

fn long_script() -> String {
    let mut script = String::new();
    for line in 0..LINES {
        writeln!(
            script,
            "const order{line} = db.orders_{line}.findOne({{ part_0: {line} }}); print(order{line}.part_0);"
        )
        .unwrap();
    }
    script
}

fn fastest(
    (text, database): (&str, &str),
    (catalog, samples): (&Catalog, &Samples),
) -> (Duration, Answer) {
    let request = CompleteRequest {
        text,
        cursor: text.len(),
        catalog,
        samples,
        database,
        usage: &Usage::default(),
    };
    let time = || {
        let started = Instant::now();
        complete(request);
        started.elapsed()
    };
    let took = std::iter::repeat_with(time).take(ATTEMPTS).min().unwrap();
    (took, complete(request))
}

#[test]
fn suggestions_come_in_time_for_a_large_database_and_a_long_script() {
    let (catalog, samples) = large_database();
    let script = long_script();
    for typed in [
        "db.",
        "db.ord",
        "db.orders_7.",
        "db.orders_7.find({ ",
        "db.orders_7.find({ fi",
        "order499.fi",
        "db.orders_1.aggregate([{ $match: { part_0: 1 } }, { $group: { _id: '$part_0' } }, { $lookup: { from: 'orders_2', as: 'other' } }, { $match: { oth",
    ] {
        let text = format!("{script}{typed}");
        let (took, answer) = fastest((&text, activity::DATABASE), (&catalog, &samples));
        assert!(!answer.suggestions.is_empty(), "{typed}");
        assert!(took < ALLOWED, "{took:?} for {typed}");
    }
}

/// On a thread like the one it has in the app.
fn check_odd(texts: Vec<String>) {
    let checks = std::thread::Builder::new()
        .stack_size(STACK_BYTES)
        .spawn(move || {
            let (catalog, samples) = (activity::catalog(), activity::samples());
            for text in texts {
                let (took, _) = fastest((&text, activity::DATABASE), (&catalog, &samples));
                let start: String = text.chars().take(60).collect();
                assert!(took < 20 * ALLOWED, "{took:?} for {start}");
            }
        });
    checks.unwrap().join().unwrap();
}

#[test]
fn a_script_made_to_be_slow_is_not() {
    const TIMES: usize = 20_000;
    check_odd(vec![
        "(".repeat(TIMES),
        "[".repeat(TIMES),
        "{".repeat(TIMES),
        "({a:".repeat(TIMES),
        "`${".repeat(TIMES),
        "a=>".repeat(TIMES),
        "a.".repeat(TIMES),
        "a(".repeat(TIMES),
        "db.users.find()".to_owned() + &".sort({})".repeat(TIMES) + ".",
        "[".repeat(TIMES * 5) + &")".repeat(TIMES * 5),
        "/".repeat(TIMES),
        "'".repeat(TIMES),
        "db.carts.aggregate([".to_owned() + &"{ $match: {} },".repeat(TIMES / 2) + "{ $match: { ",
        "x\n".repeat(TIMES * 6) + "db.users.find({ ",
    ]);
}

#[test]
fn a_long_name_does_not_fill_the_memory() {
    let long = "a".repeat(200_000);
    let stage = |name: &str| format!("{{ $addFields: {{ {name}: '$$ROOT', b: '$$ROOT' }} }},");
    let stages = stage(&long) + &stage("c").repeat(12);
    let text = format!("db.users.aggregate([{stages} {{ $match: {{ ");
    let (_, answer) = fastest(
        (&text, activity::DATABASE),
        (&activity::catalog(), &activity::samples()),
    );
    let sizes = answer.suggestions.iter().map(|it| it.label.len());
    assert!(sizes.sum::<usize>() < 2 * 1024 * 1024);
}

#[test]
fn hints_come_in_time_for_a_call_with_many_arguments() {
    let text = format!("db.users.find({}1)", "1,".repeat(100_000));
    let (catalog, samples) = (activity::catalog(), activity::samples());
    let started = Instant::now();
    find_hints(HintRequest {
        text: &text,
        typed_at: None,
        catalog: &catalog,
        samples: &samples,
        database: activity::DATABASE,
    });
    assert!(started.elapsed() < 20 * ALLOWED);
}

#[test]
fn names_that_lead_to_one_another_end_somewhere() {
    let chain = |first: &str, next: fn(usize) -> String, last: &str| {
        let mut script = first.to_owned();
        for number in 1..2_000 {
            write!(script, "const a{number} = {};", next(number - 1)).unwrap();
        }
        script + last
    };
    check_odd(vec![
        chain(
            "const a0 = db.users.findOne();",
            |it| format!("a{it}"),
            "a1999.",
        ),
        chain(
            "const a0 = [{ $sort: {} }];",
            |it| format!("[{{ $facet: {{ a: a{it}, b: a{it} }} }}]"),
            "db.users.aggregate(a1999).next().",
        ),
        chain(
            "const a0 = '$email';",
            |it| format!("{{ a: a{it}, b: a{it} }}"),
            "db.users.aggregate([{ $project: a1999 }]).next().",
        ),
        "db.users.aggregate([".to_owned()
            + &"{ $project: { a: '$$ROOT', b: '$$ROOT' } },".repeat(150)
            + "{ $match: { ",
    ]);
}
