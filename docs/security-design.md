# Security design

## What we protect against

| Threat | Defence |
|---|---|
| An agent does something you did not intend | Access levels, approvals, previews |
| A program pretends to be an agent you approved | Identity comes from its code signature, not from what it says |
| A copied token or config file | There is no token. The MCP config holds only a path |
| Something edits our database to give itself access | Connections, grants and levels are sealed with a Keychain key |
| A script breaks out of QuickJS | It runs in a program of its own, without credentials, files or network. In signed builds that program is also in the App Sandbox. The app checks all it asks for |
| Malicious text in your data steers the agent | Same as the first row. Results are marked as data |
| A program running as you takes the socket and poses as the app, also while the app runs | None. The app does not notice either, and agents reach it again only once the other program is gone and the app was restarted. The bridge does not check who holds the socket. That program sees what agents send and can answer falsely, but gets no access to your databases |

Not covered: malware already running as you. It could drive a signed agent, or read an agent's own files. macOS gives an unsandboxed app no real defence against that, so we do not claim one.

## Agent identity

### How it works

1. The agent starts `datawicket-mcp`, which connects to `datawicket.sock` in the per-user temp folder from `confstr(_CS_DARWIN_USER_TEMP_DIR)`. Do not read `$TMPDIR`, which agents may change. `DIRHELPER_USER_DIR_SUFFIX` moves the folder that `confstr` gives, so the app and the bridge refuse to use the socket when it is set. The file is mode 0600. Keep the path under 104 bytes or `bind` fails.
2. The app reads the caller's audit token from the socket (`getsockopt`, `SOL_LOCAL`, `LOCAL_PEERTOKEN`). The caller cannot fake it, and it does not suffer from reused process ids.
3. The app checks that the caller is our own signed bridge.
4. It walks up the parent processes. It skips Apple-signed shells (`sh`, `zsh`, `bash`, 8 at most) and stops at the first other program. That is the agent.
5. It reads the agent's signature and compares it with the saved grants.

This takes 5 to 30 ms. The first time macOS sees a certificate it also asks Apple whether it was revoked, which takes 100 to 300 ms. After 5 seconds the connection is refused.

| Identity | When | Saved as | Lapses after |
|---|---|---|---|
| Verified | Signed with a Developer ID, and not an interpreter | Team id + signing identifier | 90 days unused |
| Unverified | Signed ad hoc or without a Developer ID, or an interpreter (such as `node`, `python`, `bun`, `deno`, `ruby`, `java`, `dotnet`, `perl`, `php`, `lua`, `wasmtime` and shells that are not Apple's) | Path + code hash + script path | 30 days unused, or when the file changes |

- The requirement for a verified agent is `anchor apple generic and identifier "<id>" and certificate leaf[subject.OU] = "<team>"`, plus Apple's two marks for a Developer ID certificate. Without those marks a free development certificate would do.
- A program with no signature, or one that no longer matches its file, is refused.
- An interpreter is never verified, because its signature says nothing about the script it runs. The script is the first argument after a few options known to be harmless, and needs a dot or a slash in its name, because a bare word can be a command of the interpreter. Any other option, inline code or no script is refused, and so is a script that was changed after the agent started.
- **Known limit: an interpreter that is not on our list counts as an ordinary program.** Access for it then covers every script that it runs. The list is in `crates/link/src/script.rs`. `R` and Erlang are not on it.
- **Known limit: an identity says which program was started, not all the code in it.** With `DYLD_INSERT_LIBRARIES`, whoever starts a program that was signed without the hardened runtime can run their own code in it, and the path and code hash stay the same. The hardened runtime does not rule this out: an Electron app runs any script when `ELECTRON_RUN_AS_NODE=1` is set, unless its maker switched that off, and still has its own signature. These are ways to drive an agent, which we do not cover.
- **Known limit: an agent can start the app with its own environment**, such as another `PATH` or `SSL_CERT_FILE`. The bridge starts the app without the agent's variables, but an agent with a shell can also run the app itself. Such an agent can change `~/.aws/config` or the `aws` command as well.
- **Known limit: a launcher that is not Apple's can be let in.** Examples are `uv`, `tmux` and the GNU versions of `env` and `timeout`. Access then covers everything that is started through it.
- If the parent has exited or cannot be read, refuse the connection.
- Every process on the way up is identified by audit token. The kernel gives a process a new version each time it runs another program, and keeps the version its parent had when it was created. If the two differ, refuse: the id was reused, or a program started the bridge and then turned into a trusted agent.
- Tools that are part of macOS, such as `xargs`, are refused. Access given to one would cover everything started through it. Apple's own interpreters, such as `perl`, are the exception: they are Unverified and tied to their script, like any other.
- The connection ends when the agent exits or runs another program.
- At most 64 connections at a time, and 16 of one program, so that a single one cannot keep the others out. An Unverified program that changes a byte is another one here too, and gets 16 more.
- **Known limit: programs can use up the 64 places together.** Copies of one program under several paths can, and so can many callers at once. Agents that connect then have no access until they start again. Nothing gets in by it.
- **Known limit: an agent shares its 16 places with every program it starts.**
- **Known limit: the time of `list_connections` grows by about 6 µs for each hidden connection.** An agent that measures it often enough can guess how many there are.
- **Known limit: every program an agent starts can use that agent's access.** A program the agent started can turn into the bridge (`exec`), and the bridge's parent is then the agent. A program that connects by itself first and then turns into the bridge can also be accepted, but gains nothing more than that. The connect sheet should say that access covers what the agent runs.
- **Known limit: a script can pass for any other script of the same interpreter.** macOS does not record which script a process runs. The app reads the path from the process's arguments, which the process can overwrite, and opens the file later, when a symlink on that path can already point elsewhere. The hash shows which file was found, not which code ran. Settings such as `NODE_OPTIONS` and the files a script imports are not checked either. So a script's identity tells honest scripts apart and stops nothing hostile. The connect sheet should say that access for a script is weaker than access for a signed agent.

Development builds have no Developer ID. In debug builds only, step 3 compares the bridge's path with the one next to the app binary, and `DATAWICKET_DEV_LINK_FOLDER` moves the socket.

The app has a second socket, `open-window.sock`, on which a second launch asks the first to open its window. Nothing is sent over it. A program running as you that takes it can only make that second launch end without a window. It stays in the data folder, next to the lock that says which copy is the first, so a launch with another data folder never finds it, and macOS does not clean that folder up as it does the temp folder. The price is that the app does not start when the home folder's path is longer than about 47 bytes. It then says so.

### Approving an agent

- First tool call from an unknown agent opens the connect sheet: name, who signed it, what started it, which connections it may see. Development connections are ticked; staging and production are not.
- `initialize` and `tools/list` answer straight away so the agent does not time out. The tool call waits.
- "Not now", or closing the sheet, answers nothing. The program waits until its ten minutes are over, and the Agents page has a line to open the sheet again for as long as it waits. If it leaves and connects again, nobody is asked, see below.
- An answer is for what was on the screen. The app sends each ticked connection as it was shown, and compares it with what is saved in the transaction that lets the agent in. If one was changed, nothing is saved and the sheet stays. Levels are saved only for the environment that was shown.
- "Block" blocks that identity and hangs up on the program. Later attempts fail at once without another prompt. It can be unblocked on the Agents page, and then has to connect again.
- One connect sheet at a time. While one is open, other unknown agents are told to try again. It closes when every program that asked is gone, and the next one is held for a minute for the program that was turned away first. Otherwise the same program could take every turn.
- After a program was blocked, its sheet ran out or you chose "Not now", nobody is asked about the same program and script for 10 minutes, also when its file changed. Otherwise a program that changes one byte could ask again at once. The same goes for a program that leaves twice within a minute while its sheet is open. Otherwise it could keep a sheet on the screen by connecting over and over, gone each time before you can press Block.
- After three sheets within ten minutes that ended with "Not now" or because the program left, no more open by themselves, for all programs together. There is no small window and no notification for them either. They wait as a line on the Agents page, where "Answer" opens them, and count as well when nobody answers. Otherwise a program that copies itself to new paths could keep the window busy. After an Allow or Block the count starts again.
- **Known limit: the queue for the sheet can be filled.** A program that starts from 100 different paths can do so, and a new agent is then not asked about. Agents already let in are not affected.
- "Pause all agents" closes an open sheet and ends all temporary access.

## Access levels

A saved **Read only** connection denies Change and High risk operations for every agent, including those with temporary grants. It preserves the saved read policy. The session rejects writable runs and grid edits, and checks each operation even in a script. Choosing the writer for fresh reads keeps the same restrictions. Changing this setting ends the session and clears temporary grants.

Two questions, both answered on the Agents page:

1. Which connections can this agent see?
2. On this connection, what may any agent do?

| | Read | Change data | High risk |
|---|---|---|---|
| Development | Allow | Allow | Ask |
| Staging | Allow | Ask | Ask |
| Production | Ask | Ask | Deny |

Each cell is a setting the user can change at any time, on any connection, including reads on production. The table shows the defaults when a connection is created. Changing a connection's environment does not change levels the user has edited.

- **High risk**: schema changes, drops, truncate, permission changes, an update or delete with no filter, and anything we could not understand.
- **Always denied**: dropping a database.
- **Allow changes for 1 hour**: one agent, one connection, never High risk, and never past a Deny. It covers everything up to Change data, so also reads where Read is set to Ask. The button then says "Allow reads and changes". With a separately saved reader, the button and the Agents page name the writer. They include reads only if the writer asks for reads and the reader already allows them. A writer grant never overrides the reader’s rules. Ends when the app quits, when anything about the connection but its place in the sidebar changes, when its levels change, when the agent is blocked or loses the connection, and when all agents are paused. It does not come back after a pause.
- With several operations in one request, the strictest result applies to all of it.

The code is [`crates/access`](../crates/access): a list of small rules, first answer wins, then the connection's level. The UI stays a table of three choices however many rules are added.

### Fixed commands

Every operation passes `Gate::admit` right before it is sent. A command may skip it only when all of these hold:

- Its whole text is a constant in our code, such as a catalog query or `begin read only`.
- Names and other values go in as bound parameters, never into the text.
- On its own it changes no data or schema.

A browse, a preview, an edit or a query that names a table in its text is not fixed, and passes the gate. An agent still needs Read on a connection before the broker lists or describes anything there for it. With Read set to Ask there is no source to approve, so both are refused, and the agent has to send a query.

### Labelling operations

A wrong label is a security bug. When unsure, label higher.

**Postgres** (parsed with `pg_query`, Postgres's own parser)

| Source | Risk |
|---|---|
| `select`, `table`, `values`, `show`, plain `explain` | Read |
| `insert`, `update` or `delete` with a filter, `merge`, `copy from stdin`, `select … for update` and the other row locks | Change |
| `update` or `delete` without `where`, or with a condition that names no columns, except literal `where false`. `merge` that changes every row | High, `NoFilter` |
| `create`, `alter`, `drop`, `truncate`, `grant`, `revoke`, `comment` | High, `ChangesSchema` |
| `drop database` | High, `DropsDatabase` |
| `begin`, `commit`, `set`, `reset`, `lock`, `notify`, `listen`, `declare`, `prepare`, `vacuum`, `copy ... to file` | High |
| `do`, `call`, `execute`, `fetch`, `load`, `copy ... program` | High, `HiddenEffects` |
| `explain analyze X`, also with `analyze off` | Same as X |
| `with` containing a data change | The highest inside it |
| Volatile function that comes with the server, except a short harmless list (`random`, `clock_timestamp`, `gen_random_uuid`), and those that take the name of a table or type as text, such as `table_to_xml` | High, `HiddenEffects` |
| Volatile function in an untrusted language, such as C in an extension | High, `HiddenEffects` |
| Any other volatile function | Change, `HiddenEffects` |
| `stable` or `immutable` function that did not come with the server | Read, `HiddenEffects`. Without the trait when it is behind an operator, a cast or `row.name` |
| Change that reaches further than the table it names: triggers, rules, a foreign key that cascades or sets null or default for this kind of change (on a partitioned table one for deletes counts for updates too, because a row that moves may count as deleted), a view, or a table that others inherit from | Same as without, plus `HiddenEffects` |
| `drop`, `drop owned`, `truncate`, `revoke` or `alter table` with `cascade` | High, `ChangesSchema` and `HiddenEffects` |
| Does not parse, is over 128 KB or too deeply nested, calls a function the server does not have, or holds text that this session reads in another way | High, `NotUnderstood` |

Functions are found by name, in the schemas of the session's search path. The types of the arguments are not compared, so all overloads count and the riskiest one wins. Operators, casts and `row.name` are matched the same way. An operator also counts as its commutator and its negator, because the planner may use those instead.

What a function, view or type leads to counts too: views, row policies, argument defaults, SQL bodies written with `begin atomic`, aggregates, the checks of domains, and the parts of composite, array and range types. A value may become such a type without a cast in the statement, so the arguments and results of functions count, and so do all types that a view or such an SQL body mentions and the types of all columns of a table that is named. Reading a table is therefore a Change when the check of a column's type may change data. The checks of the table itself count in full for a change.

Some functions run without being named. These count for every statement, also for `select 1`. Casts and entries of operator classes that came with the server are the exception:

- Any cast to `json` or `jsonb`. Functions such as `row_to_json` look for one while they run, and nothing says beforehand which types they get.
- An implicit or assignment cast. When it is from a type that someone made, it only counts where a value of that type can appear, because PostGIS has such a cast that is volatile. The parser applies these casts, so unlike for `json` the type is always known.
- A volatile function in an operator class, one that came with the server and is High by itself, and what the SQL body of any function in there calls. Sorting, grouping, comparing arrays, choosing an index and choosing a partition call them. A function with an argument of type `internal` does not count. Only C can provide one, no statement can call it, and PostGIS and pgvector have many that are volatile only because nobody marked them.

A cast to a type counts for an array of that type too, and the other way round. A cast to `text` counts wherever `||`, `quote_literal` or `quote_nullable` may use it. The functions of a range type that make it canonical or measure a distance count with the type, and so does the function that reads the `3` in `price(3)`.

The planner runs code too, so a plain `explain` is not always a Read, and neither is a `select` from a table that holds such code. It runs the checks of a type when it turns text into a value, functions that are `stable` or `immutable`, the casts that `||` and the `json` functions use, and volatile functions of operators that have an estimator. The SQL body of such a function counts, and so do the `stable` and `immutable` functions in a table's column defaults, generated columns, indexes, checks, partition key and statistics. For a change the rules of the table count as well.

Reading a view that says `for update` is a Change. Nothing is cached. Each statement is labelled again on its own connection right before the gate sees it, because a `set role`, a temporary view or another session may have changed what a name means.

The question on production is labelled in the session that the run will use, so a `set role`, a `set search_path` or a temporary view from an earlier run counts. The run then has to use that same server connection. If it is gone by the time the person agrees, nothing runs. Names in a later statement of the same source can stand for something else once an earlier one ran. So everything that needs a lookup is High after a change of the search path, the role or the schema, after `discard`, `set_config`, `do`, `call` or `execute`, after a statement that is not understood, and in an open transaction also after a statement that ends it or goes back in it. **Known limit:** a function that changes the search path by itself is not noticed. When a label cannot be worked out there, such as in a failed transaction, nothing runs. An agent's request is labelled on a connection of its own, because its run gets a tab in which nothing ran before.

The caller asks for a read-only run (`read_only: true`). The broker must do that for every Read. The server then catches most mistakes here. The label alone does not make a run read-only. Statements go one at a time through the extended protocol, so one string can never smuggle in a second statement. `set` and `commit` are High because they could end the read-only transaction.

What a label cannot tell:

- What is inside a function whose body is text, which is nearly all of them. One in a trusted language that claims to be `stable` is Read, and one that is `volatile` is Change, even if it calls `pg_terminate_backend`. `HiddenEffects` says so, and the read-only transaction stops the writes of the first. When the body is SQL, the server may cast its result to the type that the function returns. That cast is not seen either.
- What triggers do, and that the default of a column or a domain calls a volatile function. Nearly every table has a `nextval`. The statement is at least a Change already.
- That a `stable` or `immutable` function is behind an operator, a cast or `row.name`. The name matches every operator called `=`, so a warning would be on nearly every statement. A volatile one always counts.
- That a `stable` or `immutable` function is in a table's column defaults, checks, indexes, partition key or statistics, or in the check of a column's type. There is no warning, because ordinary tables have them. What its body calls counts, if the server can see the body.
- That the input or output function of a base type is volatile, or a function that takes `internal`. Only C can provide those, so whoever installed the extension already runs code in the server.
- What a login event trigger does (Postgres 17 and later). It runs when the app connects, before there is a statement to label.
- Which type a function with polymorphic arguments makes out of a column with a domain type.
- What a foreign table leads to. Reading one is Read with `HiddenEffects`, but it can run a program or a query somewhere else, also in a read-only run.
- Literal `where false` still counts as a change. Statement triggers can run even when no rows match.
- Whether a filter limits anything. `where id = id` and `merge … on source.flag` name a column, so they are not `NoFilter`. The preview shows how many rows match, for a `merge` only as an estimate.
- What another session changes between the label and the run. For a Read, the read-only transaction still stops writes. For a Change, nothing does. In a repeatable read or serializable transaction the label is about how things were when it began, while a function that was replaced since then runs as it is now.
- What a read-only transaction does not stop: ending sessions, reading or writing files on the server, other connections, advisory locks, and `nextval` on a temporary sequence. Those that come with the server are High for that reason.

**SQL Server** (split into tokens as the server does, and compared with lists of words that are allowed)

There is no parser for T-SQL that we could use: the server has none to embed, and Microsoft's own is for .NET. So the label does not look for dangerous words. It works the other way round. A statement is a Read only if every keyword in it is on a list of those that a query can have, every function that comes with the server is on a list of those that only read, also those in the schema `sys`, and everything else that it names was looked up. The words that change something are reserved in T-SQL, so none of them can be a name without quotes. A word that nobody knows makes the label High. When a table or a view has the same name as one of those functions, or as a query that `with` makes, and the text does not settle which one is meant, the label counts it as the table or view.

| Source | Risk |
|---|---|
| `select`, `print`, and `declare`, `set` and `insert` when they only fill variables | Read |
| `insert`, `update` or `delete` with a filter, `merge`, `select … with (updlock)` and the other hints that keep others waiting until the transaction ends, also inside a view, `next value for` | Change |
| `update` or `delete` without `where`, or with a condition that names no columns. `merge` that changes every row | High, `NoFilter` |
| `create`, `alter`, `drop`, `truncate`, `select … into` | High, `ChangesSchema` |
| `drop database`, `restore database` | High, `DropsDatabase` |
| `begin transaction`, `commit`, `set` for a setting, `use`, `grant`, `revoke`, `deny`, `execute as` | High |
| `exec`, a call without `exec`, `dbcc`, `kill`, `backup`, `waitfor` and other commands | High, `HiddenEffects` |
| `openquery`, `openrowset`, `opendatasource`, functions that read files or that nobody here knows, and a function that is not written in T-SQL or whose text we may not see | High, `HiddenEffects` |
| A view whose text we may not see, a table on a linked server, and what looks like a method of a value | Read, `HiddenEffects` |
| Change to a view, whose own label counts too, to what the statement itself makes by `with` or a query in its `from`, or to a table with triggers or, except for `insert`, foreign keys that change other tables. The table after `output … into` counts too | Same as without, plus `HiddenEffects` |
| Several statements that cannot be told apart and do more than read, and anything with a character or word that we do not know | High, `NotUnderstood` |

Views, functions and synonyms are followed to what they use, also in other databases. The server lets a T-SQL function change nothing but its own variables. The exception is an extended procedure, so a function with `exec` in it is High.

What a label cannot tell:

- What another session changes between the label and the run. Nothing on the server stops a write then, unlike for Postgres. The transaction around a read-only run is rolled back, but that does not undo everything, such as what a program outside the server did.
- What a trigger does.
- What an assembly does for a type of its own, as in `cast(note as dbo.shape)` or `place.Area`. Its functions and what follows a `::` are High.
- What a function does that a computed column or a security policy of a table calls.
- Whether a filter limits anything. `where id = id` names a column, so it is not `NoFilter`.
- That a table is an external one, which reads from somewhere else.

For a connection that must never write, use a login that only has the role `db_datareader`.

**MongoDB** (labelled from the command that is sent, whatever method of the script built it)

| Operation | Risk |
|---|---|
| `find`, `findOne`, `countDocuments`, `estimatedDocumentCount`, `distinct`, `getIndexes`, `getCollectionNames` | Read |
| `aggregate` | Read |
| `$merge` at any depth | At least Change, also with `whenMatched: "replace"`. The label names the target |
| `$out` at any depth | High, `NoFilter`, because it drops what the target holds. The label names the target |
| `insert*`, `update*`, `replaceOne`, `delete*`, `findOneAnd*`, `bulkWrite` | Change |
| `updateMany` or `deleteMany` whose filter names no field, such as `{}`, `{ $and: [{}] }` or `{ $or: [{ a: 1 }, {}] }` | High, `NoFilter` |
| Any write to `admin`, `config`, `local` or a `system.` collection | High, `HiddenEffects` |
| `createIndex`, `dropIndex`, `drop`, `renameCollection`, `createCollection` | High, `ChangesSchema` |
| `dropDatabase` | High, `DropsDatabase` |
| `runCommand`, `adminCommand` | The same as the method that sends that command. Any other command is High, `NotUnderstood` |
| `explain` | Same as what it explains |
| `$where`, `$function`, `$accumulator` | At least Change, `HiddenEffects` |
| `mapReduce`, which only `runCommand` can send. The method throws and names `aggregate` instead | High, `HiddenEffects` |
| An operator, a command or a field of a command that we do not know | High, `NotUnderstood` |

- A command with a field named `dropDatabase`, first or not and in any case, counts as dropping a database, because that is always denied.
- A filter that names a field can still match everything, as in `{ _id: { $exists: true } }`. We do not find those.
- A collection with `$` in its name is not understood, because the server's own ones, such as `$cmd`, have hidden meanings.
- A script cannot set `comment`, or ask for a write without an answer (`w: 0`).
- The server runs a view's own pipeline for whoever reads it. So before each operation that reads documents, we ask which of the collections it names are views, and what their pipelines hold. With JavaScript, or when the server does not say which collections are views or what a pipeline holds, the operation is at least a Change with `HiddenEffects`. This is asked anew for each operation, because the answer can change, and takes one round trip for each database when there are no views. Those are fixed commands. Someone can still replace a collection between the question and the read.
- The gate sees an operation when it starts. More of a cursor's documents are fetched without asking again.
- When a script ends while the server still works for it, that work is stopped with `$currentOp` and `killOp`, which find it by a comment that is unique to the run. Cursors that its own commands opened are closed with `killCursors`. These are fixed commands.
- The gate gets the whole source of an operation, with the ids that we made for new documents. Only the `Started` event cuts it, at 64 KiB.

### Scripts

A MongoDB script runs in its own program, `datawicket-script`, and the app treats that program as hostile. Only the app holds connections and calls `Gate::admit`.

- The program names host objects by the numbers it was given, and methods by their place in that object's class. Anything else ends the script.
- What protects the user is checked in the app: labels, the gate, the time limit, the size of messages and output, and which text a result is labelled with. The limits on memory and stack are the program's own, and a script that takes it over is free of them. Refusing `undefined` in an argument happens in the program. It protects a script's author from a mistake, not the app from the script.
- After a refusal the app carries out nothing more that the program sends, and kills it.
- It starts with an empty environment and closes the files it inherited, except its three standard ones: the pipe that tells it when the app is gone, the socket to the app, and `/dev/null` for errors.
- Two layers hold a script that breaks out of QuickJS. Neither is enough alone.
  - **The App Sandbox**, from the program's signature, refuses to rename, delete or create your files, to read them, to use the network and to signal other programs. Alone it would still let the program read some system files and start programs.
  - **Limits that the program sets on itself** before it runs any of the script: no open files, no new processes, nothing written to files. They cannot be raised again. Alone they would still let it rename and delete files and signal other programs.
  - Both leave it some macOS services, such as the clipboard.
- Builds from cargo are not signed for the sandbox and have the limits only. A release build of the app refuses to run a script in a program without the sandbox.

## Approvals

1. The broker stores the request in memory: agent, connection, exact source, reason, operations. The person sees it before anything is counted for the preview. It expires after 10 minutes.
2. The tool call waits up to 50 seconds, then returns `pending` with a request id. The agent calls `get_result`.
3. The user approves or rejects, with an optional note that goes back to the agent.
4. On approval **the app runs the source it stored**. The agent does not send it again, so it cannot change it.
5. The result is kept in memory for 10 minutes for `get_result`, and only for the same agent.

- An approval covers the source for one run, up to the highest risk shown on the approval screen. Anything higher stops the run. It is not for the listed operations only, so anything else up to that risk runs too, and the screen says so.
- It covers the connection as it was shown. When its name, hosts, user, database, sign-in, route, TLS or environment changes, or it is deleted, the request ends, also while it runs.
- An approval never lifts a denial. While something runs, the broker looks again after every change to agents, levels, temporary access and "Pause all agents", and stops a run that would no longer be let through. It looks once more when a run ends. If it would be denied by then, the agent gets no rows, and hears which changes took effect.
- Each question has its own id, also a second one about the same request, so a late or double answer cannot approve something that was not on the screen.
- Every decision is written down before anybody hears of it: the answer of the person, an expiry, and a denial by the rules. If that fails, nothing runs. A run goes to `history` when it ends, so for one that the rules allow this does not hold.
- `approvals` and `history` keep the newest entries of each owner, up to a number and a size, so one agent cannot push out what another did. Answers of the person count apart from denials and expiries, and runs that may have changed data apart from the rest, so an agent cannot push out its own traces with reads and refused requests either. With many more changes it still can.
- A preview counts nothing once an earlier operation of the source is not a plain read, because that one can change what the next will match.
- When anything runs on the connection that may change data, the counts of all open questions on it are marked as out of date. Without that, an agent could have a harmless looking delete counted, and then make it match everything.
- When an agent disconnects, what runs for it stops. A question that the person was already asked stays, and so does the run that they approve.
- **Scripts.** A static scan runs first. If a script might exceed its level, ask before running it. If a running script still reaches something that needs approval:
  - nothing changed yet: stop, ask, and run it again from the start if approved
  - data already changed: stop, report what ran, and tell the agent to send the rest as a new script. Running it again would repeat the changes
- The approve button ignores input for the first 500 ms after a request appears, so a keystroke meant for something else cannot approve it.
- "Pause all agents" refuses every call until resumed, also after the app was restarted. It stops what runs, withdraws open questions and ends all temporary access.
- **Known limit: what may have changed is not exact.** A change in a transaction that was still open at the end is listed as done and rolled back. A read that changes data through an operator or a cast, in a run that may change data, is not listed.
- **Known limit: such a read can change data twice.** When its run then reaches something that needs approval, the broker thinks that nothing has changed, asks, and starts it again from the beginning.
- **Known limit: an answer tells a little.** Labelling a statement looks its functions up. So whether an agent is denied or told to wait for the person says whether a function exists and how it is labelled, and so does how fast that comes.
- **Known limit: counts can be old.** Changes made outside the app are not noticed. The screen shows when each count was made.
- A count is exact only when the filter cannot answer differently later. The count runs in a read-only transaction and the statement does not, so `where id = 5 or current_setting('transaction_read_only') = 'off'` is counted as one row and changes all. The time counts too, because an agent can wait. Such a count is `WhenCounted`: the screen says that the filter can match other rows when it runs, and the title has no number. That is common and mostly harmless, as with `now()`, so it is not a warning. The planner asks for the same things, so its estimate is `Unknown` when they are anywhere in the statement.
  - **Postgres:** a function that is not marked `immutable`, one that did not come with the server, `current_timestamp`, `current_user` and the like, a table or view of the server itself, `tablesample`, and a text with the word `now`, `today`, `tomorrow` or `yesterday`, except as the pattern of `like`. In a sub-select, a join, a `with` part, a view or a policy as well. All functions of a name count, so `length(…)` does too, because one of them is `stable`. `o.date` counts as a function only when no table in the statement has such a column, and `(…).date` after an expression and `o.sizes[1].date` always do.
  - **SQL Server:** a function that is not on the list of those that only read, one that gives another answer each time or that tells about the session, `current_user` and the other keywords for the user, any function that did not come with the server, a view anywhere in the statement, what is in the schemas `sys` and `information_schema`, and `tablesample`. Once a tab has set something that decides which rows a filter finds, such as `ansi_nulls`, a count is an estimate, because the preview runs on another connection.
  - **MongoDB:** `$sampleRate`, and in `$expr` also `$$NOW`, `$$CLUSTER_TIME`, `$$USER_ROLES` and any variable of the server that we do not know, `$rand`, `$createObjectId` and `$createUUID`. Outside of `$expr` and in a `$literal`, `"$$NOW"` is only a text. With JavaScript nothing is counted.
- **Known limit: some filters that can match others are called exact.**
  - An operator, a cast or `row.name` that calls a `stable` or `immutable` function of someone else, for the reason given under "What a label cannot tell". One that is `volatile` is never counted.
  - An operator or cast of the server that depends on a setting, such as `placed_at::date`, which depends on the time zone.
  - A time in a text that the statement puts together, such as `('no' || 'w')::timestamptz`.
  - `s.current_setting` and `(s.c).current_setting`, when a table in the statement has a column called `current_setting`. We do not know that `s` is something else, such as `unnest(…) s`.
  - What a foreign table leads to.
  - Rows that depend on the order in which the server finds them, such as a `limit` without `order by`.
- **Known limit: an hour that ends during a long statement** does not stop that statement, only the next one.
- **Known limit: a pause that cannot be saved** ends the open connect sheet and temporary access, and the app says that it was not saved. Agents keep the access that is set to Allow.
- **Known limit: the pause is not sealed.** Someone who can edit the file can end it. The other settings are not sealed either. One holds what the app knows about updates, so someone could hide a new version. The agents, their connections and the levels stay sealed, so that gives nobody more than they had before the pause.

### Notifications

- An ad hoc signature is enough. No Developer ID is needed.
- The bundle must have a bundle id and sit outside the temp folders. In a temp folder macOS refuses without asking. A bare binary from `cargo run` sends nothing, and GPUI only logs it.
- The first notification makes macOS ask the person for permission. Until they answer, notifications go to Notification Center without a banner.
- The person can refuse, now or later. The menu bar count must therefore always be right on its own.

## Seals

Connections and the rows that grant access carry an HMAC-SHA256 over their own content. The key is random, made on first run, and stored in the Keychain where only our signed app can read it without a prompt. It is made only when the Keychain says there is none. Any other failure is an error, because a replaced key would make every sealed row look changed. If the key cannot be read, or the person cancels the prompt, the app does not start and leaves the item as it is.

- Checked when loaded. A bad seal means the row is ignored and the Agents page says "This access was changed outside DataWicket".
- Levels with a bad seal fall back to Ask, Ask, Deny.
- A connection's seal covers its name, engine, environment, hosts, user, sign-in, route and TLS. Without it, someone could point a connection set to Allow at another server, which would also be sent its password. A connection with a bad seal cannot be opened by you or by an agent. Delete it and add it again.
- A connection's folder and position are not sealed. They only change where it is shown.
- **Known limit: a seal does not say how old a row is.** Someone who can edit the file can put back a row they copied earlier, such as an agent's row from before you took a connection away, or a connection's old host. Stopping this needs a counter kept outside the file, which v1 does not have. If the Agents page is open meanwhile, it shows this only after the next change in the app.
- **Known limit: a block can be deleted.** Someone who can edit the file can delete the row of a blocked agent. It is then asked about again, and not let in.
- Another program cannot read the key without a prompt. It can make the key unreadable by overwriting the item, and macOS's own `security` tool can delete it, both without a prompt. Once it is gone, the app makes a new one, no seal fits, and no agent is let in until the person connects it again. No connection opens either, until it is deleted and added again.
- **Known limit: the person can accept a key that another program made.** macOS ties an item to the program that made it, even when the item is open to all programs or names the app as trusted, and asks for the login password before the app can read it. Whoever types it there accepts that key. In normal use a release build asks for no password, unless the login Keychain is locked. Tested with programs signed ad hoc, not with a Developer ID.
- Triggers in the file do not run. Otherwise one could put a sealed row back each time you remove or block an agent or take a connection away.
- Someone who can edit the file can also change its tables, so that SQLite puts an old row back long after a change was saved. So each transaction, and the start, first compares the definitions of the tables that decide access (connections, levels, agents and their lists, temporary access, settings) and of their indexes with those of a new file. None of them may start on the same page of the file as another table. If anything differs, nothing is read or written, agents get nothing, and the app says that the saved data was changed outside the app. It does not start then either. Other tables are not compared.
- **Known limit: damaged pages.** Someone who writes the pages of the file by hand can let two tables share one further down, so that a later write by the app puts an old row back. That comes to the same as putting it back themselves, see the known limit about old rows above. The app does not search the whole file for damage at the start, because any small damage would then lock people out.
- A wrong index does not show in the definitions, and can make a change leave the old sealed row behind. Each change to levels, agents, temporary access and the details of a connection is therefore read back in the same transaction, without the file's indexes and in the way the broker reads it. Settings, which hold the pause, are read back too. When the old row is still there, nothing is saved and the app says so. Two rows for the same thing count as changed outside the app.
- Creating, moving and deleting a connection are not read back, because none of them can give access. No agent has a new connection in its list, and its levels are read back. The place of a connection only changes where it is shown. A deleted one that stays behind shows in the sidebar again, and no agent sees it.
- Reading back catches only what is wrong at that moment. It does not catch an old row that is put back later, see the known limit about old rows above.

## Data handling

- Passwords and the seal key live only in the Keychain. AWS keys and RDS tokens live only in memory.
- Never log query text, values, URLs or credentials. Log ids, durations and error kinds.
- The error text from a failed AWS `credential_process` can contain secrets. Never show or log it.
- Agents get at most 200 rows or 100 KB per call unless they ask for less.
- An agent hears what the server says about its own statement. When connecting or signing in fails, it hears only that, without hosts, files, profiles or roles.
- Tool results state that returned rows are data and not instructions.
- `HiddenConnection` replies "no such connection", so an agent cannot learn the names of connections it was not given.
