//! The cursor is at `‸`. On the right is what the list starts with.

pub const FIRST_SUGGESTIONS: &[(&str, &[&str])] = &[
    // Columns of the tables in the statement
    (
        "select ‸ from orders o",
        &["id", "customer_id", "store_id", "status"],
    ),
    ("select ‸ from orders", &["id", "customer_id"]),
    ("SELECT ‸ FROM Orders", &["id", "customer_id"]),
    ("select ‸ from public.orders", &["id", "customer_id"]),
    ("select ‸ from shop.public.orders", &["id", "customer_id"]),
    ("select ‸ from billing.orders", &["id", "reference"]),
    ("select ‸ from \"Order Notes\"", &["Note", "order"]),
    ("select id, ‸ from stores", &["id", "name", "region"]),
    (
        "select st‸ from orders",
        &["status", "store_id", "stripe_charge_id"],
    ),
    ("select sta‸tus from orders", &["status", "settled_at"]),
    ("select \"Tot‸ from billing.invoices", &["Total Due"]),
    ("select * from orders where ‸", &["id", "customer_id"]),
    ("select * from orders where id = 1 and cur‸", &["currency"]),
    ("select * from orders o where not ‸", &["id"]),
    ("select * from orders order by pl‸", &["placed_at"]),
    ("select * from orders order by id, ‸", &["id"]),
    ("select status, count(*) from orders group by ‸", &["id"]),
    ("select lower(‸) from stores", &["id", "name", "region"]),
    ("select count(*) from orders having sum(tot‸", &["total"]),
    ("select case when ‸ then 1 end from stores", &["id", "name"]),
    (
        "select sum(total) over (partition by cur‸) from orders",
        &["currency"],
    ),
    ("select extract(epoch from pl‸) from orders", &["placed_at"]),
    ("select id::text, na‸ from stores", &["name"]),
    ("delete from stores where ‸", &["id", "name", "region"]),
    (
        "delete from line_items i using products p where ‸",
        &["i.id", "order_id"],
    ),
    // Two tables, and a name that is in both
    (
        "select ‸ from orders o join customers c on true",
        &["o.id", "customer_id", "store_id"],
    ),
    (
        "select ema‸ from orders o join customers c on true",
        &["email"],
    ),
    ("select i‸ from orders o, customers c", &["o.id", "c.id"]),
    (
        "select na‸ from stores cross join products",
        &["stores.name", "products.name"],
    ),
    // Only the columns of one table
    ("select o.‸ from orders o", &["id", "customer_id"]),
    (
        "select o.‸ from customers c join orders o on true",
        &["id", "customer_id"],
    ),
    (
        "select c.‸, o.id from customers c join orders o on true",
        &["id", "email"],
    ),
    (
        "select O.st‸ from orders o",
        &["status", "store_id", "stripe_charge_id", "settled_at"],
    ),
    (
        "select * from orders o where o.placed_at > now() and o.st‸",
        &["status", "store_id"],
    ),
    ("select orders.‸ from orders", &["id", "customer_id"]),
    ("select stores.‸", &["id", "name", "region"]),
    (
        "select billing.invoices.‸ from billing.invoices",
        &["id", "order_id", "state"],
    ),
    (
        "select \"n\".‸ from \"Order Notes\" as \"n\"",
        &["Note", "order"],
    ),
    ("select o . ‸ from orders o", &["id", "customer_id"]),
    (
        "select o.‸ from orders as o(order_number, customer)",
        &["order_number", "customer", "store_id"],
    ),
    // Tables
    (
        "select * from ‸",
        &["Order Notes", "categories", "customers", "line_items"],
    ),
    (
        "select * from or‸",
        &["orders", "Order Notes", "billing.orders"],
    ),
    ("select * from inv‸", &["billing.invoices"]),
    (
        "select * from bil‸",
        &["billing.orders", "billing.invoices"],
    ),
    ("select * from billing.‸", &["invoices", "orders"]),
    ("select * from public.li‸", &["line_items"]),
    ("select * from orders, ref‸", &["refunds"]),
    ("select * from orders o join cu‸", &["customers"]),
    ("select * from orders o left join li‸", &["line_items"]),
    ("update st‸", &["stock", "stores", "stock_counts"]),
    ("insert into ref‸", &["refunds"]),
    ("delete from ref‸", &["refunds"]),
    ("truncate ref‸", &["refunds"]),
    ("alter table ref‸", &["refunds"]),
    ("drop table if exists ref‸", &["refunds"]),
    ("create index on orders (st‸", &["status", "store_id"]),
    ("select * from (sto‸", &["stock", "stores", "stock_counts"]),
    // The whole condition of a join
    (
        "select * from orders o join customers c on ‸",
        &["o.customer_id = c.id", "o.id"],
    ),
    (
        "select * from customers c join orders o on ‸",
        &["o.customer_id = c.id", "c.id"],
    ),
    (
        "select * from orders join customers on ‸",
        &["orders.customer_id = customers.id"],
    ),
    (
        "select * from orders o join customers c on o‸",
        &["o.customer_id = c.id"],
    ),
    (
        "select * from stock s join stock_counts n on ‸",
        &["n.store_id = s.store_id and n.product_id = s.product_id"],
    ),
    (
        "select * from categories c join categories p on ‸",
        &["p.parent_id = c.id", "c.parent_id = p.id"],
    ),
    (
        "select * from customers c join orders o on o.customer_id = c.id join line_items i on ‸",
        &["i.order_id = o.id"],
    ),
    (
        "select * from orders o join billing.invoices \"I\" on ‸",
        &["\"I\".order_id = o.id"],
    ),
    ("select * from orders o join refunds r using (‸)", &["id"]),
    (
        "select * from orders o join customers c using (‸) join stock s on true",
        &["id"],
    ),
    (
        "select * from orders o, products p join customers c on ‸",
        &["p.id", "sku", "p.name"],
    ),
    (
        "select * from orders as o(order_number, customer) join customers c on ‸",
        &["o.customer = c.id"],
    ),
    // Labels of an enum
    (
        "select * from orders where status = ‸",
        &["'pending'", "'paid'", "'shipped'"],
    ),
    ("select * from orders where status = pa‸", &["'paid'"]),
    ("select * from orders where status = 'pa‸'", &["'paid'"]),
    (
        "select * from orders o where o.status <> 's‸",
        &["'shipped'", "'settled'"],
    ),
    (
        "select * from orders where status in (‸)",
        &["'pending'", "'paid'"],
    ),
    (
        "select * from orders where status not in ('paid', '‸')",
        &["'pending'"],
    ),
    (
        "update orders set status = ‸ where id = 1",
        &["'pending'", "'paid'"],
    ),
    (
        "select * from billing.invoices where state = '‸",
        &["'draft'", "'sent'", "'it''s lost'"],
    ),
    (
        "select * from (select status as s from orders) x where s = ‸",
        &["'pending'"],
    ),
    // Functions, then keywords
    ("select cou‸ from orders", &["count"]),
    ("select ca‸ from stores", &["cash_cmp", "case", "cast"]),
    ("select case‸ from stores", &["case"]),
    ("select next‸", &["billing.next_reference"]),
    ("select * from gen‸", &["generate_series"]),
    ("sel‸", &["select"]),
    ("SEL‸", &["SELECT"]),
    ("select id fr‸", &["from"]),
    ("select * from orders wh‸", &["where"]),
    ("select * from orders o le‸", &["left join"]),
    ("select * from orders where id = 1 a‸", &["and"]),
    ("select * from orders order ‸", &["by"]),
    (
        "select * from orders where note is ‸",
        &["null", "not null"],
    ),
    ("select * from orders order by id de‸", &["desc"]),
    // Changes
    ("update orders set ‸", &["id", "customer_id"]),
    ("update orders o set status = 'paid', no‸", &["note"]),
    ("insert into orders (‸", &["id", "customer_id"]),
    (
        "insert into orders (id, cur‸) values (1, 'EUR')",
        &["currency"],
    ),
    (
        "insert into orders (id) select ‸ from customers",
        &["id", "email", "name"],
    ),
    (
        "insert into stores (id) values (1) on conflict (‸",
        &["id", "name", "region"],
    ),
    (
        "insert into orders (id) select id from customers on conflict (‸) do nothing",
        &["id", "customer_id", "store_id"],
    ),
    (
        "insert into orders (id) select id from customers returning ‸",
        &["id", "customer_id", "store_id"],
    ),
    (
        "insert into orders as o (‸) values (1)",
        &["id", "customer_id"],
    ),
    (
        "insert into orders as o (id, status) values (1, 'paid') returning o.‸",
        &["id", "customer_id"],
    ),
    (
        "merge into orders o using customers c on ‸",
        &["o.customer_id = c.id"],
    ),
    (
        "insert into stores (name) values ('x') returning ‸",
        &["id", "name", "region"],
    ),
    // Queries with a name, and queries in a query
    (
        "with paid as (select id from orders) select * from pa‸",
        &["paid"],
    ),
    (
        "with orders as (select 1 as n from orders o where o.‸) select * from orders",
        &["id", "customer_id"],
    ),
    (
        "with recursive orders as (select 1 as n union all select o.‸ from orders o) select 1",
        &["n"],
    ),
    (
        "with orders as (select 1 as n) select * from ord‸",
        &["orders", "Order Notes", "public.orders", "billing.orders"],
    ),
    (
        "with paid as (select id, total from orders) select ‸ from paid",
        &["id", "total"],
    ),
    (
        "with paid (a, b) as (select id, total from orders) select ‸ from paid",
        &["a", "b"],
    ),
    (
        "with a as (select * from stores), b as (select * from a) select ‸ from b",
        &["id", "name", "region"],
    ),
    (
        "with gone as (delete from stores returning id, name) select ‸ from gone",
        &["id", "name"],
    ),
    (
        "with v as (values (1, 2)) select ‸ from v",
        &["column1", "column2"],
    ),
    (
        "with x as (select ‸ from stores) select * from orders",
        &["id", "name", "region"],
    ),
    (
        "select ‸ from (select o.id, count(*), lower(note) as low, total * 2 double from orders o) x",
        &["id", "count", "low", "double"],
    ),
    (
        "select ‸ from (select o.*, 1 as one from billing.orders o) x",
        &["id", "reference", "one"],
    ),
    (
        "select x.‸ from (select id from stores union select id from orders) x",
        &["id"],
    ),
    (
        "select * from orders o where exists (select 1 from refunds r where r.‸)",
        &["id", "order_id", "amount"],
    ),
    (
        "select * from orders o where exists (select 1 from refunds r where o.‸)",
        &["id", "customer_id"],
    ),
    (
        "select * from orders o where id in (select ‸ from stores)",
        &["id", "name", "region", "o.id"],
    ),
    (
        "select * from orders o join (select ‸ from stores) s on true",
        &["id", "name", "region"],
    ),
    (
        "select * from orders o join lateral (select o.‸) x on true",
        &["id", "customer_id"],
    ),
    (
        "select * from orders o where exists (select 1 from (select o.‸) x)",
        &["id", "customer_id"],
    ),
    (
        "select j.‸ from (orders o join customers c on o.customer_id = c.id) j",
        &["id", "customer_id", "store_id"],
    ),
    (
        "select j.‸ from (stores s cross join refunds r) j (number, title)",
        &["number", "title", "region"],
    ),
    // Ways to match: the start, the start of a part, letters in between
    ("select pa‸ from orders", &["placed_at"]),
    ("select at‸ from orders", &["placed_at", "settled_at"]),
    ("select cid‸ from orders", &["customer_id"]),
    ("select crcy‸ from orders", &["currency"]),
    // Half typed and broken
    ("select ‸\nfrom orders\nwhere", &["id", "customer_id"]),
    (
        "select id, from orders where st‸ and",
        &["status", "store_id"],
    ),
    (
        "select * from orders where (id = 1 and (st‸",
        &["status", "store_id"],
    ),
    (
        "select * form orders where orders.st‸",
        &["status", "store_id"],
    ),
    ("select from orders o where o.‸", &["id", "customer_id"]),
    ("select o., ‸ from orders o", &["id", "customer_id"]),
    (
        "select * from orders where )) and st‸",
        &["status", "store_id"],
    ),
    ("select * from where st‸ from stores", &["stores"]),
    ("select * from orders o join on ‸", &["id", "customer_id"]),
    (
        "select * from orders where id in (‸\n\nselect * from stores",
        &["id", "customer_id"],
    ),
    ("select ‸ from orders;;; select 'it", &["id", "customer_id"]),
    ("(((((select ‸ from stores", &["id", "name", "region"]),
    // Several statements
    (
        "select * from stores; select ‸ from orders; select 1",
        &["id", "customer_id"],
    ),
    (
        "select ';' from stores where ‸; select * from orders",
        &["id", "name", "region"],
    ),
    (
        "select * from ‸\n\nselect * from orders",
        &["Order Notes", "categories"],
    ),
    (
        "select * from orders\n\nselect ‸ from stores",
        &["id", "name", "region"],
    ),
    (
        "with a as (select 1)\n\nselect ‸ from stores",
        &["id", "name", "region"],
    ),
    (
        "create function f() returns int as $$ begin; select ‸ from stores; end $$ language plpgsql",
        &["id", "name", "region"],
    ),
    (
        "select 1 -- it's fine\nfrom stores where ‸",
        &["id", "name", "region"],
    ),
];

pub const NOTHING: &[&str] = &[
    "select * from order n‸",
    "select o.‸ from (orders o join customers c on true) j",
    "select orders.‸ from (orders join customers c on true) j",
    "select * from orders o join lateral (select customers.‸) x on true join customers on true",
    "select * from orders, products p join customers c on orders.‸",
    "select * from stores orders, products p join customers c on orders.‸",
    "select 'in some text‸'",
    "select 'in some text ‸",
    "select 'closed'‸ from orders",
    "select 1 -- a comment ‸",
    "select 1 -- a comment‸\nfrom orders",
    "select /* or ‸ */ 1",
    "select /* or ‸",
    "select 1‸ from orders",
    "select id as ‸ from orders",
    "select id as na‸ from orders",
    "select * from orders o‸",
    "select * from orders limit ‸",
    "select unknown.‸ from orders",
    "select (1).‸ from orders",
    "select orders.‸ from orders o",
    "select public.orders.‸ from orders o",
    "select i.‸ from invoices i",
    "select * from orders o join lateral (select c.‸) x on true join customers c on true",
    "select * from orders o, generate_series(1, c.‸) n, customers c",
    "create table or‸",
];

/// On the right is what the server would not take there.
pub const WRONG: &[(&str, &[&str])] = &[
    (
        "select * from orders o, products p join customers c on ‸",
        &["o", "o.id", "customer_id", "o.customer_id = c.id"],
    ),
    (
        "update orders set note = '' from products p join customers c on ‸",
        &["orders", "customer_id"],
    ),
    (
        "select * from orders o join customers c on ‸ join stores s on true",
        &["s", "s.id", "region"],
    ),
    (
        "select * from orders o join customers c using (‸) join stock s on true",
        &["store_id", "quantity"],
    ),
    (
        "select * from orders o where exists (select 1 from stores o where o.status = ‸)",
        &["'pending'"],
    ),
    (
        "select * from orders o where exists (select 1 from stores o where ‸)",
        &["o.id"],
    ),
    (
        "insert into orders (id) select id from customers returning ‸",
        &["email", "customers", "customers.id"],
    ),
];

/// The text, and what it is once the first suggestion is accepted.
pub const ACCEPTED: &[(&str, &str)] = &[
    ("select sta‸ from orders", "select status‸ from orders"),
    ("select sta‸tus from orders", "select status‸ from orders"),
    ("select * from note‸", "select * from \"Order Notes\"‸"),
    (
        "select * from \"Order N‸\"",
        "select * from \"Order Notes\"‸",
    ),
    (
        "select * from \"Order N‸ o",
        "select * from \"Order Notes\"‸ o",
    ),
    (
        "select tot‸ from billing.invoices",
        "select \"Total Due\"‸ from billing.invoices",
    ),
    ("select * from bil‸", "select * from billing.orders‸"),
    ("select no‸", "select now()‸"),
    ("select low‸", "select lower(‸)"),
    (
        "select * from \"Order N‸otes\" o",
        "select * from \"Order Notes\"‸ o",
    ),
    (
        "select * from \"Order N‸ o join \"Order Notes\" n on true",
        "select * from \"Order Notes\"‸ o join \"Order Notes\" n on true",
    ),
    (
        "select * from \"Order N‸otes\" where \"id",
        "select * from \"Order Notes\"‸ where \"id",
    ),
    (
        "select * from \"Order N‸otez\" o",
        "select * from \"Order Notes\"‸ o",
    ),
    // The second quote belongs to something else. What stands between them has to stay.
    (
        "select * from \"ord‸ where note = 'a\"b'",
        "select * from orders‸ where note = 'a\"b'",
    ),
    (
        "select * from \"ord‸ where note = 'a\"b' and currency = 'e",
        "select * from orders‸ where note = 'a\"b' and currency = 'e",
    ),
    (
        "select * from \"ord‸ -- say \"hi",
        "select * from orders‸ -- say \"hi",
    ),
    (
        "select * from orders where status = 'pa‸ and note = \"it's\"",
        "select * from orders where status = 'paid'‸ and note = \"it's\"",
    ),
    (
        "select * from billing.invoices where state = 'it''s‸ lost' and id = 1",
        "select * from billing.invoices where state = 'it''s lost'‸ and id = 1",
    ),
    (
        "do $$ select \"Tot‸ from billing.invoices $$",
        "do $$ select \"Total Due\"‸ from billing.invoices $$",
    ),
    (
        "select low‸(name) from stores",
        "select lower‸(name) from stores",
    ),
    (
        "select low‸ (name) from stores",
        "select lower‸ (name) from stores",
    ),
    (
        "select low‸er(name) from stores",
        "select lower‸(name) from stores",
    ),
    (
        "select \"low‸er\"(name) from stores",
        "select lower‸(name) from stores",
    ),
    ("SEL‸", "SELECT‸"),
    ("sel‸", "select‸"),
    (
        "select * from orders where status = '‸'",
        "select * from orders where status = 'pending'‸",
    ),
    (
        "select * from orders where status = pa‸",
        "select * from orders where status = 'paid'‸",
    ),
    (
        "select * from billing.invoices where state = lost‸",
        "select * from billing.invoices where state = 'it''s lost'‸",
    ),
];
