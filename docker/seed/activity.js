const DAY = 24 * 60 * 60 * 1000;
const NOW = ISODate("2026-12-23T08:41:00Z").getTime();
const DECEMBER = ISODate("2026-12-01T00:00:00Z");
const COUNTRIES = ["DE", "US", "FR", "JP", "NL", "CA", "ES", "BR", "SE", "IT"];

// mulberry32, so every run makes the same documents
let state = 20261223;
const random = () => {
  state = (state + 0x6d2b79f5) | 0;
  let mixed = Math.imul(state ^ (state >>> 15), 1 | state);
  mixed = (mixed + Math.imul(mixed ^ (mixed >>> 7), 61 | mixed)) ^ mixed;
  return ((mixed ^ (mixed >>> 14)) >>> 0) / 2 ** 32;
};
const chance = (share) => random() < share;
const integer = (from, to) => from + Math.floor(random() * (to - from + 1));
const pick = (options) => options[integer(0, options.length - 1)];
const money = (amount) => Math.round(amount * 100) / 100;
const daysAgo = (days) => new Date(NOW - Math.floor(random() * days * DAY));

const hex = (number, length) => number.toString(16).padStart(length, "0");
const objectId = (createdAt, sequence) =>
  ObjectId(hex(Math.floor(createdAt.getTime() / 1000), 8) + "c7d9f3a1a9" + hex(sequence, 6));

const insertDocuments = (collection, documents) => {
  for (let start = 0; start < documents.length; start += 5000) {
    db.getCollection(collection).insertMany(documents.slice(start, start + 5000));
  }
};

// The user and cart in 02-mongo-playground.webp and 05-collection-schema.webp
const MOCKUP_USER = ObjectId("64b1f09a7c3d5e001f8822e7");
const MOCKUP_CART = ObjectId("675f02c4e1b0c7d9f3a1a91c");

const users = Array.from({ length: 8400 }, (_, index) => {
  const createdAt = daysAgo(900);
  const paid = chance(0.61 / 0.98);
  return {
    _id: index === 0 ? MOCKUP_USER : objectId(createdAt, index),
    email: `user${index + 1}@example.com`,
    name: `${pick(["Ada", "Bruno", "Chloe", "Daan", "Elena", "Felix"])} ${pick(["Berg", "Costa", "Dubois", "Ito", "Novak"])}`,
    country: pick(COUNTRIES),
    ...((index === 0 || chance(0.98)) && {
      plan: paid
        ? { tier: pick(["team", "business"]), seats: integer(2, 60), renewsAt: new Date(NOW + integer(1, 365) * DAY) }
        : { tier: "free" },
    }),
    createdAt,
  };
});
insertDocuments("users", users);

const item = () => ({
  sku: `${pick(["KT", "LM", "CH", "RG"])}-${integer(1001, 3100)}-${pick(["BLK", "WHI", "GRE", "BLU", "RED"])}`,
  qty: pick([1, 1, 1, 2, 2, 6]),
  price: Double(money(5 + random() * 125)),
});

const shipping = () => ({
  country: pick(COUNTRIES),
  ...(chance(0.71 / 0.84) && { method: pick(["standard", "standard", "express"]) }),
});

const cart = (index) => {
  const updatedAt = daysAgo(120);
  const items = Array.from({ length: chance(0.9) ? integer(1, 6) : integer(7, 38) }, item);
  const total = money(items.reduce((sum, { qty, price }) => sum + qty * price, 0));
  const storedAsText = chance(0.03);
  const status = pick(["open", "converted", "converted", "abandoned"]);
  // Keeps the mock-up's cart at the top of "Stale carts", which sorts by total
  const outranksMockup = updatedAt < DECEMBER && (storedAsText || total >= 2184.5);
  return {
    _id: objectId(updatedAt, index),
    userId: pick(users)._id,
    status: status === "open" && outranksMockup ? "abandoned" : status,
    total: storedAsText ? total.toLocaleString("en-US", { minimumFractionDigits: 2 }) : Double(total),
    items,
    ...(chance(0.84) && { shipping: shipping() }),
    ...(chance(0.12) && { coupon: "WINTER10" }),
    updatedAt,
  };
};

const mockupCarts = [
  {
    _id: MOCKUP_CART,
    userId: MOCKUP_USER,
    status: "open",
    total: Double(2184.5),
    items: [
      { sku: "KT-2201-BLK", qty: 6, price: Double(129.99) },
      { sku: "CH-1310-WHI", qty: 4, price: Double(210.5) },
      { sku: "LM-1022-GRE", qty: 2, price: Double(120) },
      { sku: "RG-2904-BLU", qty: 1, price: Double(199) },
      { sku: "LM-1450-RED", qty: 1, price: Double(75.56) },
      { sku: "KT-1187-WHI", qty: 1, price: Double(48) },
    ],
    shipping: { country: "DE", method: "express" },
    updatedAt: ISODate("2026-11-28T09:14:03Z"),
  },
  {
    _id: objectId(DECEMBER, 0),
    userId: MOCKUP_USER,
    status: "converted",
    total: Double(18420),
    items: [{ sku: "CH-2050-BLK", qty: 40, price: Double(460.5) }],
    shipping: { country: "DE", method: "standard" },
    updatedAt: DECEMBER,
  },
  {
    _id: objectId(DECEMBER, 1),
    userId: MOCKUP_USER,
    status: "converted",
    total: Double(0),
    items: [{ sku: "LM-1022-GRE", qty: 1, price: Double(0) }],
    shipping: { country: "DE", method: "standard" },
    updatedAt: DECEMBER,
  },
];
insertDocuments("carts", [...mockupCarts, ...Array.from({ length: 20997 }, (_, index) => cart(index + 2))]);
db.carts.createIndexes([{ userId: 1 }, { status: 1, updatedAt: -1 }]);

const sessions = Array.from({ length: 18000 }, (_, index) => {
  const startedAt = daysAgo(60);
  return {
    _id: objectId(startedAt, index),
    userId: pick(users)._id,
    device: { os: pick(["macOS", "iOS", "Android", "Windows"]), browser: { name: pick(["Safari", "Chrome", "Firefox"]), version: integer(120, 150) } },
    startedAt,
    ...(chance(0.9) && { endedAt: new Date(startedAt.getTime() + integer(10, 3600) * 1000) }),
  };
});
insertDocuments("sessions", sessions);
db.sessions.createIndex({ userId: 1, startedAt: -1 });

const EVENT_PROPERTIES = {
  page_view: () => ({ path: pick(["/", "/sale", "/lamps", "/rugs", "/checkout"]), referrer: pick([null, "https://example.com/"]) }),
  search: () => ({ query: pick(["lamp", "rug", "red chair"]), results: integer(0, 200) }),
  add_to_cart: () => ({ item: item() }),
};

insertDocuments(
  "events",
  Array.from({ length: 60000 }, (_, index) => {
    const session = pick(sessions);
    const at = new Date(session.startedAt.getTime() + integer(0, 600) * 1000);
    const type = pick(["page_view", "page_view", "page_view", "search", "add_to_cart"]);
    return { _id: objectId(at, index), sessionId: session._id, userId: session.userId, type, at, properties: EVENT_PROPERTIES[type]() };
  }),
);
db.events.createIndex({ type: 1, at: -1 });
