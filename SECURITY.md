# Reporting a security hole

Please do not open an issue or a pull request about it. Those are public.

Open the [Security tab](https://github.com/isaacpovey/datawicket/security) of this repository and press **Report a vulnerability**. Only the maintainers can read what you write there.

It helps to say:

- the version, or the commit if you built it yourself, and the version of macOS
- the steps, as exact as you can, and what they let somebody do
- whether it is known to anybody else

Try it only with your own databases and accounts. Leave out passwords, host names and data of others.

We answer in the report, fix the hole, and then publish it as an advisory. If you like, your name is in it. This is a small project without a bounty, and we cannot promise how fast we are.

## What counts

Anything that breaks a promise in [docs/security.md](docs/security.md). For example, an agent that

- runs something that its level or your answer does not allow
- gets a change or a high risk operation labelled as less than it is
- passes for another agent
- learns a password, or sees a connection that you did not give it

What that page lists as not covered or as a limit is known. A report is still welcome if you found a way that makes it worse than the page says.

## Versions

Only the newest release gets fixes. Until the first one, that is the `main` branch.
