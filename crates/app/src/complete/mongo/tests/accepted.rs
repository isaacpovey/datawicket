/// The script before and after the first suggestion is accepted.
pub const ACCEPTED: &[(&str, &str)] = &[
    ("db.us‸", "db.users‸"),
    ("db.us‸x.find()", "db.users‸.find()"),
    ("db.odd‸", "db.getCollection(\"odd names\")‸"),
    ("db.sta‸", "db.getCollection(\"stats\")‸"),
    ("db.fs‸", "db.fs.files‸"),
    ("db.f‸s.files", "db.fs.files‸"),
    ("db.f‸s.files.find()", "db.fs.files‸.find()"),
    ("db.‸users.find()", "db.carts‸.find()"),
    (
        "const it = db.users.findOne(); it.tier‸.trim()",
        "const it = db.users.findOne(); it.plan.tier‸.trim()",
    ),
    (
        "const it = db.users.findOne(); it.plan.t‸ier",
        "const it = db.users.findOne(); it.plan.tier‸",
    ),
    ("db.‸users.find", "db.carts‸.find"),
    (
        "db.carts.find({ status: op‸en.x })",
        "db.carts.find({ status: \"open\"‸ })",
    ),
    ("db.carts.find({‸status: 1})", "db.carts.find({_id‸: 1})"),
    ("db.carts.fin‸", "db.carts.find(‸)"),
    ("db.carts.fin‸({ a: 1 })", "db.carts.find‸({ a: 1 })"),
    ("db.carts.find().toA‸", "db.carts.find().toArray()‸"),
    ("db.getCollection('od‸", "db.getCollection('odd names'‸"),
    ("db.getCollection(od‸)", "db.getCollection(\"odd names\"‸)"),
    ("db.carts.find({ st‸ })", "db.carts.find({ status‸ })"),
    (
        "db.carts.find({ st‸: 'open' })",
        "db.carts.find({ status‸: 'open' })",
    ),
    (
        "db.carts.find({ meth‸ })",
        "db.carts.find({ \"shipping.method\"‸ })",
    ),
    (
        "db.carts.find({ shipping.me‸: 1 })",
        "db.carts.find({ \"shipping.method\"‸: 1 })",
    ),
    (
        "db.carts.find({ \"shipping.me‸\" })",
        "db.carts.find({ \"shipping.method\"‸ })",
    ),
    (
        "db.carts.find({ 'shipping.me‸' })",
        "db.carts.find({ 'shipping.method'‸ })",
    ),
    (
        "db.carts.find({ \"shipping.me‸",
        "db.carts.find({ \"shipping.method\"‸",
    ),
    (
        "db.carts.find({ \"ship‸ping.method\": 1 })",
        "db.carts.find({ \"shipping\"‸: 1 })",
    ),
    (
        "db.carts.find({ \"ship‸ping.typo\": 1 })",
        "db.carts.find({ \"shipping\"‸: 1 })",
    ),
    (
        "db.carts.find({ \"shipping.me‸thod.first-one\": 1 })",
        "db.carts.find({ \"shipping.method\"‸: 1 })",
    ),
    (
        "db.carts.find({ shipping.me‸thod.typo: 1 })",
        "db.carts.find({ \"shipping.method\"‸: 1 })",
    ),
    (
        "db.carts.find({ st‸...rest })",
        "db.carts.find({ status‸...rest })",
    ),
    (
        "db.getCollection('odd names').find({ \"__pr‸\": 1 })",
        "db.getCollection('odd names').find({ [\"__proto__\"]‸: 1 })",
    ),
    (
        "db.getCollection('odd names').find({ '__pr‸oto__': 1 })",
        "db.getCollection('odd names').find({ [\"__proto__\"]‸: 1 })",
    ),
    (
        "db.getCollection('odd names').find({ '__pr‸",
        "db.getCollection('odd names').find({ [\"__proto__\"]‸",
    ),
    (
        "db.getCollection('odd names').find({ __pr‸ })",
        "db.getCollection('odd names').find({ [\"__proto__\"]‸ })",
    ),
    (
        "db.carts.find({ total: { $gt‸ } })",
        "db.carts.find({ total: { $gt‸ } })",
    ),
    (
        "db.carts.find({ status: ‸ })",
        "db.carts.find({ status: \"open\"‸ })",
    ),
    (
        "db.carts.find({ status: ab‸ })",
        "db.carts.find({ status: \"abandoned\"‸ })",
    ),
    (
        "db.carts.find({ status: 'ab‸' })",
        "db.carts.find({ status: 'abandoned'‸ })",
    ),
    (
        "db.carts.find({ coupon: 'it‸' })",
        "db.carts.find({ coupon: 'it\\n5%'‸ })",
    ),
    (
        "db.carts.find({ coupon: \"‸\" })",
        "db.carts.find({ coupon: \"it's\\\"5%\"‸ })",
    ),
    (
        "db.carts.find({ coupon: ‸ })",
        "db.carts.find({ coupon: \"it's\\\"5%\"‸ })",
    ),
    (
        "db.carts.aggregate([{ $unwind: '$it‸' }])",
        "db.carts.aggregate([{ $unwind: '$items'‸ }])",
    ),
    (
        "db.carts.aggregate([{ $unwind: ite‸ }])",
        "db.carts.aggregate([{ $unwind: \"$items\"‸ }])",
    ),
    ("db.carts.distinct(st‸)", "db.carts.distinct(\"status\"‸)"),
    (
        "const it = db.getCollection('odd names').findOne(); it.zz‸",
        "const it = db.getCollection('odd names').findOne(); it.deep[\"z-z\"]‸",
    ),
    (
        "const it = db.getCollection('odd names').findOne(); it.ab‸;",
        "const it = db.getCollection('odd names').findOne(); it[\"a.b\"]‸;",
    ),
    (
        "const it = db.getCollection('odd names').findOne(); it?.ab‸",
        "const it = db.getCollection('odd names').findOne(); it?.[\"a.b\"]‸",
    ),
    (
        "const it = db.getCollection('odd names').findOne(); it['ab‸']",
        "const it = db.getCollection('odd names').findOne(); it['a.b'‸]",
    ),
    (
        "db.getCollection('odd names').find({ 'first-‸' })",
        "db.getCollection('odd names').find({ 'first-name'‸ })",
    ),
];
