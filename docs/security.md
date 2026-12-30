# Security

This guide describes what DataWicket protects on macOS and where that protection ends. For implementation details, see the [security design](security-design.md).

To report a hole, see [SECURITY.md](../SECURITY.md).

## In short

DataWicket holds passwords of your databases and lets AI agents send queries. It is built for this case: **you run an agent that you basically trust, and it makes a mistake, misreads you, or follows instructions that somebody hid in your data.** Before the agent's query runs, DataWicket decides whether it may, and asks you where you set it to ask.

It does not protect you from a program that is out to get you and already runs under your account. macOS gives an app like this one no real defence against that.

The best protection is outside DataWicket: **give it a database user that can do no more than you need.** A user that may only read cannot be talked into a write.

## What it protects against

| Threat | What DataWicket does |
|---|---|
| An agent does something you did not intend | Checks each operation against the level of the connection right before it is sent, and shows you what needs approval |
| Text in your data gives the agent instructions | The same. Results are also marked as data and not instructions, but an agent can ignore that |
| A program claims to be an agent that you allowed | Takes the identity from the code signature that macOS checks, not from what the program says |
| Somebody copies the agent's configuration | There is no secret in it |
| Somebody edits DataWicket's data file to get access | Connections, levels and the access of agents carry a seal. A row that does not match its seal does not count |
| A MongoDB script breaks out of the JavaScript engine | Scripts run in a program of their own, without credentials or connections. The app checks everything it asks for |

## What it does not protect against

- **Malware that runs as you.** It can drive an agent that you allowed, read the agent's files, or read the memory and screen of other programs.
- **What an agent does with the rows it has read.** They go to the agent, and from there usually to the company that runs its model. DataWicket cannot limit or undo that.
- **Programs that your agent starts.** They can use the agent's access. If an agent can run commands, whatever it runs counts as the agent.
- **A program that waits for the app to be closed.** It can take the place of the app's socket, see what agents send, and give them false answers. It gets no passwords and no access to your databases.
- **An approval that you give too quickly.** It covers everything the query does up to the risk that is shown.
- **You.** All consoles and production table views start read only. Set the connection to **Read only** to prevent tabs and agents from enabling writes. Anyone who can edit the connection can remove this restriction. For database-level enforcement, use a database account with read-only permissions.

## Who is asking

When an agent connects, the app asks macOS which program is at the other end, checks that it is our own `datawicket-mcp`, and looks for the program that started it. Shells in between are skipped. The first other program is the agent.

| | Verified | Unverified |
|---|---|---|
| Which | Signed with an Apple Developer ID | Everything else that has a valid signature, and all interpreters, such as `node` and `python` |
| Access belongs to | The developer and the name in the signature, so it survives updates | That exact file. For an interpreter also the script |

If the agent cannot be identified for certain, the connection is closed.

Limits:

- **A script is weakly identified.** macOS does not know which script an interpreter runs. The app goes by what the process says about itself, so a hostile script can pass for another one of the same interpreter. Do not give a script more than you would give any script.
- **Access can be crowded out.** At most 64 agents can be connected, and 16 of one program. Programs can use those places up on purpose. Then others have to wait, but nobody gets in by it.

## What a query may do

Every operation gets a label: Read, Change or High risk, with notes such as "has no filter". The label and the [level of the connection](connecting-agents.md#what-an-agent-may-do) decide. If a query holds several operations, the strictest answer counts for all.

Postgres queries are read with Postgres's own parser, on the connection where they will run, so that names mean the same. SQL Server queries are compared with lists of what is known to only read, because its parser cannot be used outside the server. MongoDB operations are labelled from the command that is about to be sent, not from the text of the script. What is not understood is High risk.

A Postgres query from an agent that is labelled as Read runs in a read-only transaction, so the server is a second check behind the label. MongoDB and SQL Server have nothing like it. There the label is the only check. On SQL Server the query runs in a transaction that is always rolled back.

### What the labels cannot know

- **What a function does.** Postgres shows only the text of most functions. The label goes by what the function claims about itself. The approval says that it may do more than you see.
- **What triggers and foreign tables do.** You see that there are some, not what they lead to.
- **Whether a filter filters.** `where id = id` names a column and matches every row. That is a Change, not High risk. Look at the number of rows.
- **What a read can do besides writing.** The read-only transaction does not stop a function from ending other sessions or reading files on the server, if your database user may do that. What comes with Postgres and does this is High risk. A function that somebody added may not be.
- **What somebody else changes in between.** A table or function can be replaced between the check and the run.

### What the preview cannot know

- The number of rows is counted when you are asked. It can be old by the time you answer. The screen says when it was counted, and changes made outside of DataWicket are not noticed.
- Some filters can match other rows later, for example because they depend on the time. DataWicket finds most of these and says so, but not all.
- After a run stopped halfway, the list of what may have changed can miss a change made inside a function or a trigger, or show one that was rolled back.

### What an answer gives away

An agent is not told about connections it cannot see. Two small things remain: by measuring how long the list of connections takes, it could guess how many are hidden, and whether a query is refused or needs approval says something about the functions it names.

## Scripts

A MongoDB script runs in `datawicket-script`, one process per script. It starts with an empty environment. Before any of your script runs, it gives up the right to open files and sockets and to start programs. In a signed release it is in Apple's App Sandbox as well, and the app refuses to run a script without it.

Each call to the database goes back to the app, which checks it like any other operation. The time, the output and the size of each message are limited by the app. The limits on memory hold only as long as the script has not broken out.

Neither layer blocks every service of macOS. A script that did break out could, for example, still reach the clipboard.

## On disk

| What | Where |
|---|---|
| Passwords, and the key for the seals | Your Keychain |
| AWS keys and database tokens | In memory only. The files in `~/.aws` belong to the `aws` command |
| Connections, folders, levels, agents, saved queries, open tabs, names of tables | `~/Library/Application Support/DataWicket`, a folder only your account can open |
| History and approvals, **with the text of each query** | The same place |
| Query results | Nowhere, unless you export them |

The data file is **not encrypted**. If you write a password or a customer's name into a query, it is in there. FileVault protects it when the Mac is off.

The seals notice when somebody changes a sealed row or makes one up. They do not notice:

- **An old row that is put back.** A seal does not say how old it is. Somebody who can edit the file could bring back access that you took away, if they copied the row before.
- **A row that is deleted.** Without its row, a blocked agent is unknown again. You are asked about it, it is not let in.
- **An end to "Pause all agents".** The pause has no seal.
- **Changes to history, approvals and saved queries.** They have no seal either.

All of this takes a program that runs as you, which is not covered anyway.

## On the network

DataWicket talks to your databases, SSH hosts and AWS, and asks GitHub about [new versions](../README.md#install). It sends no usage data and no crash reports.

- A certificate is checked unless the connection says otherwise. For a Postgres URL without `sslmode` the certificate must be valid, except on `localhost`. `sslmode=require` encrypts without checking who answers, as in `psql`. A MongoDB URL without `tls` is not encrypted, as in `mongosh`.
- An SSH host must be in your `known_hosts`, or you are asked about its key. A key that changed is refused.
- The app does not log queries, values, URLs or passwords.

## Builds from source

A build that you make yourself has no Developer ID signature, so it differs from a release:

- `datawicket-mcp` is recognised by its path next to the app, not by a signature.
- `datawicket-script` gives up its rights as described above, but is not in the App Sandbox.
- With `DATAWICKET_DEV_SECRETS=1` the seals use a key that is in the source code, so they prove nothing.

Use it with development databases.
