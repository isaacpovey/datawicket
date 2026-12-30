# Connecting agents

DataWicket is an [MCP](https://modelcontextprotocol.io) server for agents on the same Mac. The agent starts a small program, `datawicket-mcp`, which passes its messages to the app over a Unix socket. The app holds the connections and passwords, decides what may run, and asks you when it has to.

The agent's configuration holds only the path of that program: no password, token or URL.

## Add DataWicket to an agent

In the app, open **Agents** at the bottom of the sidebar and press **Add an agent**. It lists the agents on this Mac and whether each one is added, which means that it knows how to start DataWicket. It has no access to your databases before you [allow it](#the-first-time). **Add** shows the change and makes it after you confirm. **Add all** does that with one question for all of them, except T3 Code. **Copy** gives you the command or text to do it yourself.

DataWicket finds them by looking at files each time you open the list. It runs nothing and writes nothing for that:

If the settings of an agent cannot be read, the list says so and why, and **Add all** leaves that agent out.

| Agent | Found when | Added when |
|---|---|---|
| Claude Code, Codex | `claude` or `codex` is in your `PATH`, `/opt/homebrew/bin`, `/usr/local/bin` or `~/.local/bin` | Its settings start this copy of `datawicket-mcp` |
| Another Claude Code profile | A folder in your home folder has a name that begins with `.claude-` and has only the letters a to z, digits, spaces, `.`, `_` and `-`. It holds a `.claude.json` | The settings in that folder do |
| Cursor | `~/.cursor` is there | `~/.cursor/mcp.json` does |
| T3 Code | `~/.t3` is there | `~/.t3/userdata/settings.json` does, for all projects |

When `claude` itself is not found, its other profiles are left out too. A Claude Code profile in any other folder is not found. For one, run the command from the table below with `env CLAUDE_CONFIG_DIR=<folder>` in front of it.

All Claude Code profiles run the same program, so to DataWicket they are one agent. Once you allow one, the others have the same access and you are not asked again.

Or do it in a terminal:

```sh
/Applications/DataWicket.app/Contents/MacOS/datawicket-mcp --install claude
/Applications/DataWicket.app/Contents/MacOS/datawicket-mcp --install codex
/Applications/DataWicket.app/Contents/MacOS/datawicket-mcp --install cursor
```

Each of these shows what it will do and asks `Go on? [y/N]`. Nothing is run or written before you answer `y`. Then start the agent again.

| Agent | What `--install` does | Where the entry ends up |
|---|---|---|
| Claude Code | Runs `claude mcp add --scope user datawicket -- <path>` | `~/.claude.json` |
| Codex | Runs `codex mcp add datawicket -- <path>` | `~/.codex/config.toml` |
| Cursor | Adds the entry below to the file itself, and keeps everything else in it | `~/.cursor/mcp.json` |

```json
{ "mcpServers": { "datawicket": { "command": "/Applications/DataWicket.app/Contents/MacOS/datawicket-mcp" } } }
```

T3 Code has no command to add a server, so it is only in the app. **Open T3 Code** starts a new thread with a request to its agent, and you press Send. The agent then adds DataWicket for all projects, which works only in a thread with full access. To keep it to one project, say so in the request before you send it. Every agent in T3 Code can use it then, whichever model it runs.

- `<path>` is where `datawicket-mcp` really is, also when you started it through a link.
- If the entry is there already, nothing changes. If there is another one called `datawicket`, you see the old one before it is replaced.
- In a terminal, `claude` and `codex` must be in your `PATH`.
- In a terminal, `CLAUDE_CONFIG_DIR` and `CODEX_HOME` are ignored: the entry always goes into the file in your home folder. If you use either variable, run the command from the table yourself, or add the Claude Code profile in the app.

Any other agent works too, if it can start an MCP server as a command: give it the path and no arguments.

With a [build from source](../README.md#build-it), use `target/debug/datawicket-mcp`. The app accepts only the one that lies next to it.

## The first time

The first time an agent uses one of the tools, DataWicket asks **Let Claude Code use your databases?** You see:

- **Who it is.** "Signed by Anthropic PBC, checked by macOS" means that Apple's code signature proves it. "Unverified" means that the name could be anybody's. Access then belongs to that exact file, or to a script and its interpreter, and ends when one of them changes.
- **What started it**, which is not checked.
- **Which connections it can see.** Development connections are ticked. Staging and production are not.

**Allow** saves this, and you are not asked again. **Block** refuses it until you unblock it on the Agents page. **Not now** only closes the question. As long as the agent waits, ten minutes at most, **Answer** on the Agents page opens it again. After that you are not asked about the same program for ten minutes.

After three questions in ten minutes that ended without an Allow or a Block, new ones no longer open by themselves. They wait on the Agents page too.

T3 Code starts `datawicket-mcp` itself. You are asked about T3 Code once, and all its threads share that access.

Access covers every program that the agent starts. It lapses when it is not used for 90 days, or 30 days for an unverified agent.

Cursor, and agents that run on Node or Python, are shown as whatever program starts `datawicket-mcp`. For a script that is the script's name, always unverified.

## What an agent may do

An agent cannot find out about a connection that is not ticked for it. For the others, the levels on the Agents page decide. They hold for all agents:

| New connection | Read | Change data | High risk |
|---|---|---|---|
| Development | Allow | Allow | Ask |
| Staging | Allow | Ask | Ask |
| Production | Ask | Ask | Deny |

- **Allow** runs at once. **Ask** waits for you. **Deny** never runs, and no approval changes that.
- **High risk** is a schema change, a drop, a truncate, a change of permissions, an update or delete without a filter, and anything DataWicket cannot understand.
- Agents can never drop a database, whatever the level.

What the labels can miss is in [Security](security.md#what-the-labels-cannot-know).

The agent gets five tools:

| Tool | Does |
|---|---|
| `list_connections` | Names, types and levels of the connections it can see |
| `list_objects` | Tables, views or collections, 100 at most |
| `describe_object` | Fields, indexes and references of one of them |
| `run_query` | Runs SQL or a MongoDB script, with a reason that you get to read |
| `get_result` | Waits for a query that needs your approval or takes long |

A query returns at most 200 rows and 100 KB, and may run for 5 minutes. Each one has a session of its own, so a transaction has to end in the query that began it.

With Read on Ask, `list_objects` and `describe_object` are refused, because there is no query for you to look at. The agent has to use `run_query`.

When a Postgres writer uses a separately saved reader, tick both connections for the agent. The stricter read rule applies to the pair, even when reads fall back to the writer. The writer's rules govern changes. Editing either endpoint invalidates pending approvals for the pair.

## Approvals

When something needs your approval, you see the whole query, the agent's reason, why you are asked and, where it can be worked out, how many rows match and what they will look like.

- **Run once** runs the query that you saw. The agent does not send it again, so it cannot swap it. This covers everything the query does up to the risk that is shown, not only what is listed.
- **Allow changes for 1 hour** also lets this agent change data on this connection without asking for an hour. It never covers high risk, and it ends early when you quit the app, pause agents, or change the connection or its levels. If reads also require approval, the button says **Allow reads and changes for 1 hour**. With a separately saved reader, the button names the writer and includes reads only when the reader already allows them.
- **Reject** takes a note if you want to tell the agent why.

A request expires after ten minutes. The buttons do nothing for the first half second, so that a key you were just pressing cannot approve anything.

A MongoDB script decides as it goes. If it reaches something that needs approval before it changed anything, it stops, you are asked, and it runs again from the start. If it had changed something already, it stops for good. The agent hears what may have changed and has to send the rest as a new script.

## With the app closed

- **Window closed:** everything works. DataWicket stays in the menu bar, and questions come as a small window and a notification. macOS asks once whether it may send notifications. If you say no, the number in the menu bar still shows what is waiting.
- **App quit:** when an agent starts, `datawicket-mcp` starts the app in the background. This needs an installed app, so with a build from source you start it yourself.
- **App quit while an agent is running:** the agent loses the connection, and opening the app again is not enough for Claude Code. Start the agent again, or connect the server again from the agent, in Claude Code with `/mcp`.

## Take access away

| To | Do this |
|---|---|
| Stop everything now | **Pause all agents**, on the Agents page or in the menu bar. It stops running queries, withdraws questions and ends temporary access. It lasts until you press **Resume**, also after a restart |
| Hide a connection from one agent | Select the agent and untick the connection |
| Forbid something to all agents | Set the level to **Deny** |
| End an hour of access | Select the agent and press **Stop** |
| Forget an agent | Select it and press **Remove agent**. You are asked again when it comes back, and can then block it |

What an agent has read already is in its conversation. DataWicket cannot take that back.

To remove the entry from the agent's configuration:

```sh
claude mcp remove --scope user datawicket
codex mcp remove datawicket
```

For Cursor, delete `datawicket` from `~/.cursor/mcp.json`. For T3 Code, ask an agent in it to remove the server.

## When something goes wrong

Messages of `datawicket-mcp`, in the terminal or in the agent's log of MCP servers:

| Message | What to do |
|---|---|
| `claude is not installed, or not in PATH` | Run `--install` in a terminal where `claude` works. The same goes for `codex` |
| `… is not a config file that DataWicket understands` | The file has a mistake in it, and was left alone. Fix it and try again |
| `the DataWicket app is not installed or could not be started` | Install the app or start it yourself |
| `the DataWicket app started but did not answer` | Look at the app. It may show an error or wait for you |

What else can happen:

| You see | Why, and what to do |
|---|---|
| The server fails or closes at once, without a message | The app could not tell who is asking, and hung up. Common reasons: the agent's own signature is missing or broken, it is a script given as text (`python -c`, `node -e`), it was started by a macOS tool such as `xargs`, or it uses another copy of `datawicket-mcp` than the one in the app. A blocked agent sees the same |
| "Agents cannot reach DataWicket" on the Agents page | The page gives the reason, such as another copy of the app that is still open |
| An agent you allowed is asked about again | It was not used for a while, or it is unverified and was updated |
| "This access was changed outside DataWicket" | The saved access does not match its seal, so it does not count. Remove the agent and allow it again. [Why](security.md#on-disk) |
| The agent says that you did not allow it, but you see no question | You chose **Not now** or did not answer a short while ago. Look for **Answer** on the Agents page, or let the agent try again after ten minutes |
| A notification that an agent needs you to sign in to AWS | Press **Sign in**, finish in the browser, and tell the agent to go on. The notification then has **Cancel**, and says so if the sign-in failed |
