use super::{super::*, activity};

fn hints_with(text: &str, samples: &Samples) -> Hints {
    find_hints(HintRequest {
        text,
        typed_at: None,
        catalog: &activity::catalog(),
        samples,
        database: activity::DATABASE,
    })
}

/// A part of a script, and the field it could be a slip of.
type Unseen<'a> = (&'a str, Option<&'a str>);

/// Scripts with the fields in them that nobody saw.
const UNSEEN: &[(&str, &[Unseen<'_>])] = &[
    ("db.users.find({ emial: 1 })", &[("emial", Some("email"))]),
    (
        "db.users.find({ 'plan.teir': 1 })",
        &[("plan.teir", Some("plan.tier"))],
    ),
    (
        "db.users.find({ tier: 'free' })",
        &[("tier", Some("plan.tier"))],
    ),
    ("db.users.find({ favourite: 1 })", &[("favourite", None)]),
    (
        "db.users.find({ $or: [{ nmae: 1 }, { name: 1 }] })",
        &[("nmae", Some("name"))],
    ),
    (
        "db.users.updateOne({ Emails: 1 }, { $set: { x: 1 } })",
        &[("Emails", Some("email"))],
    ),
    (
        "db.carts.find({ items: { $elemMatch: { skuu: 1 } } })",
        &[("skuu", Some("sku"))],
    ),
    (
        "db.carts.find({ 'items.0.sku': 1, 'items.skuu': 1 })",
        &[("items.skuu", Some("items.sku"))],
    ),
    (
        "db.carts.find().sort({ totl: -1 })",
        &[("totl", Some("total"))],
    ),
    ("db.carts.find({}, { totl: 1 })", &[("totl", Some("total"))]),
    ("db.carts.distinct('statsu')", &[("statsu", Some("status"))]),
    (
        "const user = db.users.findOne(); print(user.emial)",
        &[("emial", Some("email"))],
    ),
    (
        "const user = db.users.findOne(); print(user.plan.seat)",
        &[("seat", Some("seats"))],
    ),
    (
        "const user = db.users.findOne(); if (user.emial === 'x') print(1)",
        &[("emial", Some("email"))],
    ),
    (
        "const user = db.users.findOne(); print(user['emial'], user?.[\"plan\"][`seat`])",
        &[("emial", Some("email")), ("seat", Some("seats"))],
    ),
    (
        "db.carts.aggregate([{ $unwind: '$item' }])",
        &[("$item", Some("items"))],
    ),
    (
        "db.carts.aggregate([{ $group: { _id: '$statsu', sum: { $sum: '$total' } } }, { $sort: { total: 1, sun: 1 } }])",
        &[
            ("$statsu", Some("status")),
            ("total", None),
            ("sun", Some("sum")),
        ],
    ),
    (
        "db.carts.aggregate([{ $lookup: { from: 'users', localField: 'userid2', foreignField: 'id', as: 'user' } }])",
        &[("userid2", Some("userId")), ("id", Some("_id"))],
    ),
    // An upsert writes only what the filter compares with
    (
        "db.users.updateOne({ emial: { $gt: 1 } }, { $set: { name: 1 } }, { upsert: true })",
        &[("emial", Some("email"))],
    ),
    (
        "db.users.updateOne({ $or: [{ emial: 1 }, { name: 1 }] }, { $set: { name: 1 } }, { upsert: true })",
        &[("emial", Some("email"))],
    ),
    (
        "db.carts.updateOne({ items: { $elemMatch: { skuu: 1 } } }, { $set: { total: 1 } }, { upsert: true })",
        &[("skuu", Some("sku"))],
    ),
    (
        "db.users.replaceOne({ emial: 1 }, { name: 1 }, { upsert: true })",
        &[("emial", Some("email"))],
    ),
    (
        "const user = db.users.findOne(), key = 'emial'; print(user[key])",
        &[("key", Some("email"))],
    ),
    (
        "const user = db.users.findOne(), other = db.users.findOne(); user[key()] = 1; print(user.emial, other.emial)",
        &[("emial", Some("email"))],
    ),
    (
        "db.users.find({}, { emial: 0.0 })",
        &[("emial", Some("email"))],
    ),
    (
        "db.users.updateOne({ emial: 1 }, { $set: { name: 1 } }, { upsert: false })",
        &[("emial", Some("email"))],
    ),
    (
        "db.carts.aggregate([{ $match: { emial: 1 } }]);\nconst emial = 1; print(emial)",
        &[("emial", None)],
    ),
];

/// Everything here can be right.
const NOTHING_TO_SAY: &[&str] = &[
    super::table::MOCKUP_WITHOUT_CURSOR,
    "db.users.find({ email: 1, 'plan.tier': 1, $comment: 'x' })",
    "db.nowhere.find({ emial: 1 })",
    // It does not parse
    "db.users.find({ emial: 1 }",
    // The script may write it first
    "db.users.updateMany({}, { $set: { score: 1 } }); db.users.find({ score: 1 })",
    "db.users.insertOne({ nick: 1 }); db.users.find({ nick: 1 })",
    "const it = { nick: 1 }; db.users.insertOne(it); db.users.find({ nick: 1 })",
    "const nick = 1; db.users.insertOne({ nick }); db.users.find({ nick: 1 })",
    "const user = db.users.findOne(); user.seen = 1; print(user.seen)",
    "const user = db.users.findOne(); user['seen'] = 1; print(user.seen, user['seen'])",
    "const user = db.users.findOne(); user['seen'] += 1; print(user.seen)",
    "const user = db.users.findOne(); for (user.seen of [1, 2]) print(user.seen)",
    "db.runCommand({ update: 'users', updates: [{ u: { $set: { nick: 1 } } }] }); db.users.find({ nick: 1 })",
    "db = db.getSiblingDB('archive'); db.users.find({ emial: 1 })",
    "db.users.updateOne({ nick: 1 }, { $set: { name: 1 } }, { upsert: true })",
    "db.users.updateOne({ nick: { $eq: 1 } }, { $set: { name: 1 } }, { upsert: true })",
    "db.users.updateOne({ $and: [{ nick: 1 }] }, { $set: { name: 1 } }, { upsert: true })",
    "db.users.updateOne({ $and: [{ $and: [{ nick: 1 }] }] }, { $set: { name: 1 } }, options)",
    "const user = db.users.findOne(), key = 'score'; user[key] = 1; print(user.score)",
    "const user = db.users.findOne(); user[key] = 1; print(user.score, user.plan.score)",
    "const user = db.users.findOne(); user.plan[key] = 1; print(user.plan.score)",
    "db.users.findOneAndUpdate({ nick: 1 }, { $set: { name: 1 } }, { ...options })",
    "db.users.updateOne({ nick: 1 }, { $set: { name: 1 } }, { upsert: true }); db.users.find({ nick: 1 })",
    // New fields
    "db.users.updateMany({}, { $set: { score: 1 }, $inc: { n: 1 } })",
    "db.users.createIndex({ score: 1 })",
    "db.users.find({}, { $score: 1 })",
    "db.users.find().sort({ score: { $meta: 'textScore' } })",
    "db.users.aggregate([{ $project: { place: '$country' } }, { $match: { place: 1 } }])",
    // What comes with JavaScript
    "const user = db.users.findOne(); user.toString(); user.constructor; user.email.length",
    "const users = db.users.find().toArray(); users.length; users[0].email.trim()",
    "const user = db.users.findOne(); user['toString'](); user[name]; user[0]",
    // Not known well enough
    "db.getCollection('odd names').find({ 'byDay.7': 1 })",
    "db.users.find({ [name]: 1 })",
    "db.users.aggregate([{ $bucket: {} }, { $match: { emial: 1 } }])",
    "let user = db.users.findOne(); user = other(); print(user.emial)",
    "const user = db.users.findOne({}, {}, options); print(user.emial)",
    "db.users.aggregate([{ $match: { $expr: { $eq: ['$$NOW', '$$user.emial'] } } }])",
    "db.users.aggregate([{ $project: { a: { $literal: '$emial' } } }])",
    "db.carts.find({}, { 'items.$': 1 })",
];

#[test]
fn a_field_that_was_never_seen_has_a_hint_with_the_nearest_name() {
    let samples = activity::samples();
    for (text, expected) in UNSEEN {
        let found = hints_with(text, &samples).found;
        let found: Vec<_> = found
            .iter()
            .map(|hint| (&text[hint.range.clone()], hint.nearest.as_deref()))
            .collect();
        assert_eq!(found, *expected, "{text}");
    }
}

#[test]
fn nothing_is_said_about_what_can_be_right() {
    let samples = activity::samples();
    for text in NOTHING_TO_SAY {
        assert_eq!(hints_with(text, &samples).found, [], "{text}");
    }
}

#[test]
fn a_small_sample_says_nothing_about_what_is_not_in_it() {
    let text = "db.users.find({ emial: 1 })";
    assert_eq!(hints_with(text, &activity::samples_of(99)).found, []);
    assert_eq!(hints_with(text, &activity::samples_of(100)).found.len(), 1);
    // The parent is in too few of them
    for rare in [
        "db.carts.find({ 'shipping.methd': 1 })",
        "db.carts.aggregate([{ $replaceRoot: { newRoot: '$shipping' } }, { $project: { country: 1 } }, { $match: { methd: 1 } }])",
        "db.carts.find({ 'coupon.code': 1 })",
    ] {
        assert_eq!(
            hints_with(rare, &activity::samples_of(110)).found,
            [],
            "{rare}"
        );
    }
}

const JOINED: &str = "db.users.aggregate([{ $lookup: { from: 'carts', pipeline: [{ $count: 'n' }], as: 'u' } }, { $match: { 'u.nn': 1 } }])";

/// Scripts with a mistake that only a good sample can show.
const NEEDS_A_SAMPLE: &[&str] = &[
    "db.users.find({ 'email.typo': 1 })",
    "db.users.aggregate([{ $project: { email: 1 } }, { $match: { emial: 1 } }])",
    "db.users.aggregate([{ $project: { 'plan.tier': 1 } }, { $match: { 'plan.seats': 1 } }])",
    "db.users.aggregate([{ $group: { _id: '$email', n: { $sum: 1 } } }, { $sort: { nn: 1 } }])",
    "db.users.aggregate([{ $count: 'n' }, { $match: { 'n.typo': 1 } }])",
    JOINED,
];

#[test]
fn a_stage_does_not_make_a_small_sample_a_good_one() {
    for text in NEEDS_A_SAMPLE {
        let hints_from = |samples| hints_with(text, &samples).found;
        assert_eq!(hints_from(activity::samples()).len(), 1, "{text}");
        assert_eq!(hints_from(activity::samples_of(99)), [], "{text}");
        assert_eq!(hints_from(activity::samples_of(0)), [], "{text}");
        assert_eq!(hints_from(Samples::default()), [], "{text}");
    }
    let mut only_users = activity::samples();
    only_users.remove(&activity::collection("activity", "carts"));
    assert_eq!(hints_with(JOINED, &only_users).found, []);
}

#[test]
fn a_name_that_is_being_typed_has_no_hint() {
    let text = "db.users.find({ emial: 1 })";
    for (cursor, expected) in [(15, 1), (16, 0), (18, 0), (21, 0), (22, 1)] {
        let hints = find_hints(HintRequest {
            text,
            typed_at: Some(cursor),
            catalog: &activity::catalog(),
            samples: &activity::samples(),
            database: activity::DATABASE,
        });
        assert_eq!(hints.found.len(), expected, "{cursor}");
    }
}

#[test]
fn a_hint_asks_for_the_samples_it_would_need() {
    let hints = hints_with("db.users.find({ emial: 1 })", &Samples::default());
    assert_eq!(hints.found, []);
    let users = activity::collection("activity", "users");
    assert_eq!(hints.unsampled, [users]);
}
