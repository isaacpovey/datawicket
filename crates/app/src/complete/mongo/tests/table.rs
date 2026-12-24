/// Line 11 of the script in the mock-up.
pub const MOCKUP: &str = r#"// Open carts, December
const since = ISODate("2026-12-01");
const stale = db.carts
  .find({ status: "open", updatedAt: { $lt: since } })
  .sort({ total: -1 })
  .limit(50)
  .toArray();

for (const cart of stale) {
  const user = db.users.findOne({ _id: cart.userId });
  if (user.pl‸) print(user.email, cart.total);
}
"#;

pub const MOCKUP_WITHOUT_CURSOR: &str = r#"// Open carts, December
const since = ISODate("2026-12-01");
const stale = db.carts
  .find({ status: "open", updatedAt: { $lt: since } })
  .sort({ total: -1 })
  .limit(50)
  .toArray();

for (const cart of stale) {
  const user = db.users.findOne({ _id: cart.userId });
  if (user.plan) print(user.email, cart.total);
}
"#;

/// A script with a cursor, and what comes first there.
pub const FIRST_SUGGESTIONS: &[(&str, &[&str])] = &[
    // Databases and collections
    (
        "db.‸",
        &[
            "carts",
            "fs.files",
            "odd names",
            "stats",
            r#"the "5%" \ list"#,
            "users",
            "getCollection",
        ],
    ),
    ("db.ca‸", &["carts"]),
    ("db.us‸.find()", &["users"]),
    ("db.run‸", &["runCommand"]),
    ("db\n  .us‸", &["users"]),
    ("const all = db.us‸", &["users"]),
    ("if (db.us‸", &["users"]),
    ("db.fs.‸", &["files", "find", "findOne"]),
    ("db.getSiblingDB('archive').‸", &["orders", "getCollection"]),
    ("db.getSiblingDB('‸')", &["activity", "archive"]),
    ("db.getCollection('u‸", &["users"]),
    ("db.getSiblingDB('archive').getCollection('‸", &["orders"]),
    ("db['us‸", &["users"]),
    // Methods
    ("db.carts.‸", &["find", "findOne", "aggregate"]),
    ("db.carts.fi‸", &["find", "findOne"]),
    ("db.carts.upd‸({})", &["updateOne", "updateMany"]),
    ("db.getCollection('odd names').f‸", &["find", "findOne"]),
    ("db.carts.find().‸", &["sort", "limit", "skip"]),
    ("db.carts.find({ status: 'open' }).so‸", &["sort"]),
    ("db.carts.find().sort({ total: -1 }).toA‸", &["toArray"]),
    ("db.carts.find().for‸", &["forEach"]),
    ("db.carts.aggregate([{ $match: {} }]).‸", &["sort", "limit"]),
    // Filters
    (
        "db.carts.find({ ‸ })",
        &["_id", "userId", "status", "total", "items", "items.sku"],
    ),
    ("db.carts.find({ st‸ })", &["status"]),
    ("db.carts.find({ st‸", &["status"]),
    ("db.carts.find({st‸", &["status"]),
    ("db.carts.find({ status: 'open', to‸", &["total"]),
    (
        "db.carts.find({ status: 'open', to‸, coupon: 1 })",
        &["total"],
    ),
    (
        "db.carts.find({ \"shipping.‸",
        &["shipping.method", "shipping.country"],
    ),
    (
        "db.carts.find({ 'shipping.‸' })",
        &["shipping.method", "shipping.country"],
    ),
    (
        "db.carts.find({ shipping.‸",
        &["shipping.method", "shipping.country"],
    ),
    (
        "db.carts.find({ status: 1, shipping.me‸ })",
        &["shipping.method"],
    ),
    ("db.carts.find({ \"items.s‸", &["items.sku"]),
    ("db.carts.find({ meth‸", &["shipping.method"]),
    ("db.carts.find({ $o‸ })", &["$or"]),
    ("db.carts.find({ $or: [{ st‸", &["status"]),
    (
        "db.carts.find({ $or: [{ status: 'open' }, { st‸ }] })",
        &["status"],
    ),
    ("db.users.findOne({ em‸", &["email"]),
    ("db.carts.countDocuments({ st‸", &["status"]),
    ("db.carts.deleteMany({ st‸", &["status"]),
    (
        "db.carts.updateOne({ st‸ }, { $set: { total: 1 } })",
        &["status"],
    ),
    ("db.getSiblingDB('archive').orders.find({ p‸", &["paid"]),
    ("db.fs.files.find({ le‸", &["length"]),
    (
        "db.carts.find({ total: { $gt: 1 }, // the total\n st‸",
        &["status"],
    ),
    // Operators
    ("db.carts.find({ total: { ‸", &["$eq", "$ne", "$gt"]),
    ("db.carts.find({ total: { $g‸ } })", &["$gt", "$gte"]),
    ("db.carts.find({ total: { $not: { $l‸", &["$lt", "$lte"]),
    (
        "db.carts.find({ items: { $elemMatch: { ‸",
        &["sku", "qty", "price"],
    ),
    ("db.carts.updateOne({}, { ‸", &["$set", "$unset", "$inc"]),
    ("db.carts.updateOne({}, { $s‸", &["$set", "$setOnInsert"]),
    (
        "db.carts.updateMany({ status: 'open' }, { $set: { st‸",
        &["status"],
    ),
    (
        "db.carts.find({ items: { $elemMatch: { $‸",
        &["$or", "$and", "$nor"],
    ),
    (
        "db.carts.updateOne({}, { $push: { items: { ‸",
        &["sku", "qty", "price"],
    ),
    ("db.carts.updateOne({}, { $push: { items: { $e‸", &["$each"]),
    ("db.carts.updateOne({}, { $pull: { items: { q‸", &["qty"]),
    ("db.carts.aggregate([{ ‸", &["$match", "$group", "$project"]),
    ("db.carts.aggregate([{ $m‸ }])", &["$match", "$merge"]),
    ("db.carts.updateOne({}, [{ ‸", &["$set", "$unset"]),
    (
        "db.carts.aggregate([{ $match: { status: 'open' } }, { $g‸",
        &["$group"],
    ),
    ("db.carts.aggregate([{ $group: { ‸", &["_id"]),
    (
        "db.carts.aggregate([{ $group: { _id: '$status', sum: { $s‸",
        &["$sum", "$stdDevPop"],
    ),
    (
        "db.carts.aggregate([{ $project: { a: { $mu‸",
        &["$multiply"],
    ),
    (
        "db.carts.aggregate([{ $lookup: { ‸",
        &["from", "localField", "foreignField"],
    ),
    ("db.carts.aggregate([{ $unwind: { ‸", &["path"]),
    // Values
    (
        "db.carts.find({ status: ‸",
        &["\"open\"", "\"converted\"", "\"abandoned\""],
    ),
    (
        "db.carts.find({ status: \"‸\" })",
        &["open", "converted", "abandoned"],
    ),
    ("db.carts.find({ status: 'a‸", &["abandoned"]),
    ("db.carts.find({ status: ab‸ })", &["\"abandoned\""]),
    (
        "db.carts.find({ status: { $in: [\"open\", \"‸",
        &["open", "converted", "abandoned"],
    ),
    (
        "db.carts.find({ status: { $ne: ‸",
        &["\"open\"", "\"converted\"", "\"abandoned\""],
    ),
    (
        "db.carts.find({ 'shipping.method': ‸",
        &["\"standard\"", "\"express\""],
    ),
    ("db.carts.find({ tags: '‸", &["gift", "new"]),
    (
        "db.carts.updateOne({}, { $set: { status: '‸",
        &["open", "converted", "abandoned"],
    ),
    (
        "db.carts.insertOne({ status: '‸",
        &["open", "converted", "abandoned"],
    ),
    (
        "db.getCollection('odd names').find({ level: ‸",
        &["1", "2", "3"],
    ),
    ("db.getCollection('odd names').find({ isVip: ‸", &["true"]),
    // Other places for fields
    ("db.carts.find().sort({ to‸", &["total"]),
    ("db.carts.find({}, { st‸", &["status"]),
    ("db.carts.find().project({ st‸", &["status"]),
    ("db.carts.distinct('st‸", &["status"]),
    ("db.carts.distinct(‸)", &["_id", "userId", "status"]),
    ("db.carts.createIndex({ st‸", &["status"]),
    ("db.carts.insertOne({ st‸", &["status"]),
    ("db.carts.insertMany([{ shipping: { co‸", &["country"]),
    (
        "db.carts.findOneAndUpdate({}, {}, { sort: { to‸",
        &["total"],
    ),
    ("db.carts.aggregate([{ $group: { _id: \"$st‸", &["$status"]),
    (
        "db.carts.aggregate([{ $group: { _id: ‸",
        &["$_id", "$userId", "$status"],
    ),
    ("db.carts.aggregate([{ $unwind: '$it‸", &["$items"]),
    (
        "db.carts.aggregate([{ $lookup: { from: '‸",
        &["carts", "fs.files"],
    ),
    (
        "db.carts.aggregate([{ $lookup: { from: 'users', localField: 'us‸",
        &["userId"],
    ),
    (
        "db.carts.aggregate([{ $lookup: { from: 'users', foreignField: 'em‸",
        &["email"],
    ),
    (
        "db.carts.aggregate([{ $lookup: { from: 'users', pipeline: [{ $match: { em‸",
        &["email"],
    ),
    ("db.carts.updateOne({}, [{ $set: { st‸", &["status"]),
    // Broken code around it
    ("const x = ; db.carts.find({ st‸", &["status"]),
    ("db.carts.find({ st‸ \nconst y = 'a\n}}}))", &["status"]),
    ("const pattern = /[/'\"]/; db.carts.find({ st‸", &["status"]),
    ("const half = 4 / 2; db.carts.find({ st‸", &["status"]),
    ("print(`${db.carts.find({ st‸", &["status"]),
    ("print(`it's ${1}`); db.carts.find({ st‸", &["status"]),
];

pub const VARIABLES: &[(&str, &[&str])] = &[
    (
        "const user = db.users.findOne(); user.‸",
        &["_id", "email", "name", "country", "plan"],
    ),
    (
        "const user = db.users.findOne(); user.plan.‸",
        &["tier", "seats", "renewsAt"],
    ),
    ("const user = db.users.findOne()\nuser.ti‸", &["plan.tier"]),
    ("const user = db.users.findOne(); user['em‸", &["email"]),
    ("const user = db.users.findOne(); user?.em‸", &["email"]),
    ("let user = db.users.findOne(); user.em‸", &["email"]),
    ("db.users.findOne().em‸", &["email"]),
    (
        "const users = db.users.find().toArray(); users[0].em‸",
        &["email"],
    ),
    (
        "const user = db.users.find().toArray()[5]; user.em‸",
        &["email"],
    ),
    (
        "const café = 0; db.users.find().toArray()[café].em‸",
        &["email"],
    ),
    ("db.users.find().toArray()[é].em‸", &["email"]),
    (
        "const user = db.users.find().sort({ name: 1 }).next(); user.em‸",
        &["email"],
    ),
    (
        "const all = db.users.find(); const user = all.next(); user.em‸",
        &["email"],
    ),
    ("db.users.find().forEach(user => user.em‸", &["email"]),
    (
        "db.users.find().forEach((user) => { print(user.em‸) })",
        &["email"],
    ),
    (
        "db.users.find().forEach(function (user) { print(user.em‸",
        &["email"],
    ),
    ("db.users.find().map(user => user.em‸)", &["email"]),
    (
        "db.users.find().toArray().filter(user => user.em‸)",
        &["email"],
    ),
    (
        "const plans = db.users.find().map(it => it.plan); for (const plan of plans) plan.‸",
        &["tier"],
    ),
    ("for (const user of db.users.find()) { user.em‸", &["email"]),
    ("for (const user of db.users.find()) user.em‸", &["email"]),
    (
        "for (const user of db.users.find().toArray()) {\n  if (user.em‸",
        &["email"],
    ),
    (
        "const cart = db.carts.findOne(); for (const item of cart.items) item.‸",
        &["sku", "qty"],
    ),
    (
        "const cart = db.carts.findOne(); cart.items[0].‸",
        &["sku", "qty", "price"],
    ),
    ("const users = db.users; users.find({ em‸", &["email"]),
    (
        "const other = db.getSiblingDB('archive'); other.orders.find({ p‸",
        &["paid"],
    ),
    (
        "const name = 'x'; { const user = db.users.findOne(); { user.em‸",
        &["email"],
    ),
    (
        "const it = db.carts.findOne(); db.users.find().forEach(it => it.em‸",
        &["email"],
    ),
    (
        "const a = db.users.findOne({}, { email: 1 }); a.‸",
        &["_id", "email"],
    ),
    (
        "const a = db.carts.aggregate([{ $count: 'all' }]).next(); a.‸",
        &["all"],
    ),
    (
        "const stages = [{ $count: 'all' }]; const a = db.carts.aggregate(stages).next(); a.‸",
        &["all"],
    ),
    (
        "const user = await db.users.findOne(); user.em‸",
        &["email"],
    ),
];

/// Every field that is there after the stages.
pub const STAGES: &[(&str, &[&str])] = &[
    (
        "db.carts.aggregate([{ $group: { _id: '$status', sum: { $sum: '$total' } } }, { $sort: { ‸",
        &["_id", "sum"],
    ),
    (
        "db.carts.aggregate([{ $project: { status: 1, city: '$shipping.country' } }, { $sort: { ‸",
        &["_id", "status", "city"],
    ),
    (
        "db.carts.aggregate([{ $project: { _id: 0, 'shipping.country': 1 } }, { $sort: { ‸",
        &["shipping", "shipping.country"],
    ),
    (
        "db.users.aggregate([{ $project: { _id: 0, plan: 0 } }, { $sort: { ‸",
        &["email", "name", "country", "createdAt"],
    ),
    (
        "db.users.aggregate([{ $project: { plan: { seats: 0 }, name: 0 } }, { $sort: { ‸",
        &["_id", "email", "country", "plan", "plan.tier", "plan.renewsAt", "createdAt"],
    ),
    (
        "db.users.aggregate([{ $project: { plan: { seats: 0.0, tier: -0 }, name: 0 } }, { $sort: { ‸",
        &["_id", "email", "country", "plan", "plan.renewsAt", "createdAt"],
    ),
    (
        "db.users.aggregate([{ $project: { _id: 0.0, plan: { seats: 2 } } }, { $sort: { ‸",
        &["plan", "plan.seats"],
    ),
    (
        "db.users.aggregate([{ $project: { _id: 0, plan: { seats: 1 } } }, { $sort: { ‸",
        &["plan", "plan.seats"],
    ),
    (
        "const no = 0; db.users.aggregate([{ $project: { plan: no, name: no } }, { $sort: { ‸",
        &["_id", "email", "country", "createdAt"],
    ),
    (
        "db.users.aggregate([{ $unset: ['plan.seats', 'name'] }, { $sort: { ‸",
        &["_id", "email", "country", "plan", "plan.tier", "plan.renewsAt", "createdAt"],
    ),
    (
        "db.users.aggregate([{ $project: { a: '$plan' } }, { $addFields: { b: '$a.tier' } }, { $sort: { ‸",
        &["_id", "a", "a.tier", "a.seats", "a.renewsAt", "b"],
    ),
    (
        "db.carts.aggregate([
           { $match: { status: 'open' } },
           { $unwind: '$items' },
           { $lookup: { from: 'users', localField: 'userId', foreignField: '_id', as: 'user' } },
           { $group: { _id: '$user.plan.tier', skus: { $addToSet: '$items.sku' }, first: { $first: '$items' } } },
           { $match: { ‸ } },
         ])",
        &["_id", "skus", "first", "first.sku", "first.qty", "first.price", "$or", "$and", "$nor",
          "$expr", "$text", "$where", "$jsonSchema", "$sampleRate", "$comment"],
    ),
    (
        "db.users.aggregate([{ $project: { plan: 1 } }, { $replaceRoot: { newRoot: '$plan' } }, { $sort: { ‸",
        &["tier", "seats", "renewsAt"],
    ),
    (
        "db.carts.aggregate([{ $sortByCount: '$status' }, { $project: { ‸",
        &["_id", "count"],
    ),
    (
        "db.carts.aggregate([{ $facet: { all: [{ $count: 'n' }] } }, { $project: { ‸",
        &["all", "all.n"],
    ),
    (
        "db.carts.aggregate([{ $group: { _id: null, n: { $sum: 1 } } }]).sort({ ‸",
        &["_id", "n"],
    ),
    // Only what the stage adds is known
    (
        "db.nowhere.aggregate([{ $lookup: { from: 'users', as: 'user' } }, { $project: { user: 1 } }, { $unwind: '$user' }, { $replaceRoot: { newRoot: '$user.plan' } }, { $sort: { ‸",
        &["tier", "seats", "renewsAt"],
    ),
    (
        "db.nowhere.aggregate([{ $lookup: { from: 'elsewhere', as: 'user' } }, { $sort: { ‸",
        &["user"],
    ),
    (
        "db.nowhere.aggregate([{ $addFields: { n: 1 } }, { $sort: { ‸",
        &["n"],
    ),
    // Nobody knows what these leave
    ("db.carts.aggregate([{ $bucket: {} }, { $sort: { ‸", &[]),
    ("db.carts.aggregate([...before, { $sort: { ‸", &[]),
    ("db.carts.aggregate([{ $project: { ...fields } }, { $sort: { ‸", &[]),
];

pub const NOTHING: &[&str] = &[
    "‸",
    "us‸",
    "const us‸",
    "db.carts.find({ status: 'open' }) // st‸",
    "/* db.carts.‸ */",
    "`db.carts.‸`",
    "/db.carts.‸/",
    "'db.carts.‸'",
    "db.nowhere.find({ st‸",
    "nothing.‸",
    "const user = 5; user.‸",
    "user.‸; const user = db.users.findOne()",
    "let user = db.users.findOne(); user = 5; user.‸",
    "db = db.getSiblingDB('archive'); db.‸",
    "db = db.getSiblingDB('archive'); db.orders.find({ ‸",
    // Something of the old text would be left
    "db.carts.find({status: \"op‸en now\"})",
    "db.carts.find({\"ship‸ping address\": 1})",
    "db.carts.find({ status: ‸\"open\" })",
    "db.carts.find({ status: ‸new Date() })",
    // Nobody can say where this name ends
    "db.carts.find({ \"ship‸ping.co, status: \"open\" })",
    "const { plan } = db.users.findOne(); plan.‸",
    "const user = db.users.findOne(); function f(user) { user.‸",
    "const user = db.users.findOne(); db.carts.find().forEach((cart, user) => user.‸",
    "for (const key in db.users.findOne()) key.‸",
    "const user = user.‸",
    "db.users.find().toArray().‸",
    "db.users.find().forEach(user => 5, user => user.‸",
    "db.carts.find({ total: ‸",
    "db.carts.find({ total: 12‸",
    "db.carts.find({ status: ISODate('‸",
    "db.carts.find({ [‸",
    "db.carts.find({ status: { $exists: ‸",
    "db.users.findOneAndUpdate({}, {}, { includeResultMetadata: true }).‸",
    "db.users.findOne({}, {}, { projection: { a: 1 } }).‸",
    "print('‸",
    "db.carts.find({ coupon: 'it's‸",
    "const it = db.carts.findOne(); it.total-‸",
    "db.carts.find({ total-‸ })",
    "print({ ‸",
    "1.‸",
    "...‸",
    "db.stats.‸x.y.z()",
];

/// What must not be in the list.
pub const WRONG: &[(&str, &[&str])] = &[
    ("db.‸", &["watch", "stats()", "version", "createView"]),
    (
        "db.carts.‸",
        &["count", "insert", "update", "remove", "save"],
    ),
    ("db.carts.find().‸", &["size", "itcount"]),
    // Not the collection but the method with its name
    ("db['‸']", &["stats"]),
    // Operators of other places
    ("db.carts.find({ $‸", &["$gt", "$set", "$match", "$sum"]),
    (
        "db.carts.find({ total: { $‸",
        &["$or", "$expr", "$set", "$sum", "$cond"],
    ),
    (
        "db.carts.find({ items: { $elemMatch: { $‸",
        &["$where", "$text", "$expr", "$sampleRate"],
    ),
    (
        "db.carts.find({ items: { $elemMatch: { $or: [{ $‸",
        &["$where", "$text", "$expr", "$sampleRate"],
    ),
    (
        "db.carts.updateOne({}, { $pull: { items: { $‸",
        &["$where", "$text", "$expr", "$jsonSchema"],
    ),
    ("db.carts.updateOne({}, { $‸", &["$match", "$gt", "$sum"]),
    (
        "db.carts.updateOne({}, [{ $‸",
        &["$match", "$group", "$inc", "$push"],
    ),
    (
        "db.carts.aggregate([{ $‸",
        &["$gt", "$inc", "$sum", "$expr"],
    ),
    (
        "db.carts.aggregate([{ $group: { a: { $‸",
        &["$match", "$cond", "$gt", "$expr"],
    ),
    (
        "db.carts.aggregate([{ $project: { a: { $‸",
        &["$expr", "$match", "$set", "$exists", "$elemMatch"],
    ),
    (
        "db.carts.find({ $expr: { $‸",
        &["$expr", "$exists", "$elemMatch"],
    ),
    (
        "db.getCollection('odd names').find({ ‸",
        &["a.b", "$price", "deep.x.y", "byDay.*"],
    ),
    (
        "db.getCollection('odd names').aggregate([{ $sort: { a: '$‸",
        &["$a.b", "$$price"],
    ),
    ("const user = db.users.findOne(); user.‸", &["$or", "find"]),
    ("const cart = db.carts.findOne(); cart.‸", &["items.sku"]),
    ("db.carts.find({ status: '‸", &["status", "$eq"]),
];

pub const DETAILS: &[(&str, &str)] = &[
    ("db.carts.find({ total‸", "double | string, 100%"),
    ("db.carts.find({ shipping.meth‸", "string, 71%"),
    ("db.carts.find({ coupon‸", "string, <1%"),
    ("db.carts.find({ items‸", "array of object, 100%"),
    ("db.carts.find({ items.qty‸", "int, 100%"),
    (
        "db.carts.aggregate([{ $unwind: '$items' }, { $match: { items‸",
        "object",
    ),
    (
        "db.carts.aggregate([{ $group: { n: { $sum: 1 } } }, { $match: { n‸",
        "int",
    ),
    (
        "db.carts.aggregate([{ $project: { a: '$items.sku' } }, { $match: { a‸",
        "array of string",
    ),
    ("db.carts.insertO‸", "(document, options)"),
    ("db.carts.updateO‸", "(filter, update, options)"),
    ("db.users‸", "collection"),
];
