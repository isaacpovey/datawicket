use datawicket_js::{
    ScanOutcome::{self, MayExceed, ProvenSafe},
    static_scan,
};

const CHANGES: &[&str] = &["insertOne", "deleteMany", "drop", "$out", "$merge"];

fn assert_scans(outcome: ScanOutcome, sources: &[&str]) {
    for source in sources {
        assert_eq!(static_scan(source, CHANGES), outcome, "{source}");
    }
}

#[test]
fn scripts_that_only_read_are_proven_safe() {
    assert_scans(
        ProvenSafe,
        &[
            "",
            "db.users.find({}); db.orders.aggregate([]);",
            "const requiresApproval = true; db.users.find({});",
            "const nums = [1, 2, 3]; db.users.find({ id: { $in: nums } });",
            "db.users.find({ dropped: true, dropDate: null })",
            "db['order lines'].find(); db[\"users\"].find(); rows[0].name",
            "const c = [a, [b]];",
            "rows.map(row => [row.name, row.age])",
            "db.users.find({ name: 'it\\'s', path: 'C:\\\\temp' })",
            "f(\n  [1],\n  [2]\n)",
            "for (const row of db.users.find()) print(row)",
            "const day = 24 * 60\n",
        ],
    );
}

#[test]
fn a_listed_name_anywhere_may_exceed() {
    assert_scans(
        MayExceed,
        &[
            "db.users.insertOne({ name: 'a' });",
            "if (shouldWrite) { db.users.deleteMany({}); }",
            "db.orders.aggregate([{ $merge: { into: 'archive' } }]);",
            "db.orders.aggregate([{ \"$out\": 'archive' }]);",
            "db.orders.aggregate([{ '$facet': { 'a': [{ '$merge': 'archive' }] } }]);",
            "const { deleteMany } = db.users; deleteMany.call(db.users, {})",
            "const { deleteMany: remove } = db.users",
            "const run = db.users.deleteMany; run.apply(db.users, [{}])",
            "db.users.deleteMany.bind(db.users)({})",
            "db.users?.deleteMany({})",
            "db.users\n  .\n  deleteMany({})",
            "db.users./* why */deleteMany({})",
            "db.users['deleteMany']({})",
            "db.users[`deleteMany`]({})",
            "db.users['dele\\teMany']({})",
            "// deleteMany",
        ],
    );
}

#[test]
fn a_name_that_is_hidden_may_exceed() {
    assert_scans(
        MayExceed,
        &[
            "const m = 'delete' + 'Many'; db.users[m]({});",
            "db.users['delete' + 'Many']({})",
            "db.users[`delete${'Many'}`]({})",
            "db.users ['delete' + 'Many']({})",
            "db.users\n['delete' + 'Many']({})",
            "db.users\u{feff}['delete' + 'Many']({})",
            "db.users?.['delete' + 'Many']({})",
            "db.users/* = */['delete' + 'Many']({})",
            "db.users // =\n['delete' + 'Many']({})",
            "db.users // =\u{2028}['delete' + 'Many']({})",
            "db.users <!-- =\n['delete' + 'Many']({})",
            "db.users // 'a',\n\n['delete' + 'Many']({})",
            "(db.users)['delete' + 'Many']({})",
            "f(db)[0]['delete' + 'Many']({})",
            "const { ['delete' + 'Many']: run } = db.users",
            "const { ['delete' + 'Many'] : run } = db.users",
            "const { ['delete' + 'Many']/**/: run } = db.users",
            "const { ['delete' + 'Many'] <!-- x\n : run } = db.users",
            "const { ['delete' + 'Many']\n--> x\n : run } = db.users",
            "JSON.parse(text, function (key, value) { value.call(db.users, {}) })",
            "Object.setPrototypeOf(found, db.users)",
            "db.orders.aggregate([{ ['$mer' + 'ge']: 'archive' }]);",
            "db.orders.aggregate([{ '$match': {}, [key]: 'archive' }]);",
            "db.users.delete\\u004dany({})",
            "db.users.\\u{64}eleteMany({})",
            "db.users['\\x64eleteMany']({})",
            "db.users['\\144eleteMany']({})",
            "db.users['delete\\\nMany']({})",
        ],
    );
}

#[test]
fn turning_text_into_code_may_exceed() {
    assert_scans(
        MayExceed,
        &[
            "eval('db.users.delete' + 'Many({})')",
            "(0, eval)(text)",
            "new Function(text)()",
            "(() => {}).constructor(text)()",
            "Reflect.get(db.users, name)",
            "Object.getPrototypeOf(db.users)",
            "db.users.__proto__",
            "Object.getOwnPropertyDescriptors(x)",
            "with (db.users) { f() }",
            "import('x')",
        ],
    );
}
