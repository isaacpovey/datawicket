# Contributing

We track all work in [GitHub Issues](https://github.com/isaacpovey/datawicket/issues). Search for an existing issue before opening one. Describe the problem, the expected behaviour and how to verify the fix. Keep scope changes and progress on the issue.

Report security vulnerabilities [privately](SECURITY.md).

Read the [project rules](AGENTS.md) and [architecture](docs/architecture.md) before you start. Use one pull request per issue and include `Closes #123` with the issue number in the description.

## Build and test

[README.md](README.md#build-it) says what you need, how to build and run the app, and how to start the sample databases. Before you open a pull request:

```sh
cargo fmt --all --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build -p datawicket-js
cargo test -p <the crates you changed>
```

The tests of MongoDB scripts run the program that `cargo build -p datawicket-js` builds, so build it again after you change `crates/js`.

Tests against real databases need Docker, and start their own containers:

```sh
cargo test --features integration -p datawicket-postgres
```

`datawicket-mongo`, `datawicket-runtime` and `datawicket-tunnel` have them too. CI runs all of them.

## Licence

What you contribute is licensed under [GPL-3.0-or-later](LICENSE), like the rest. You keep your copyright, and there is no agreement to sign. If you bring in code from elsewhere, its licence must fit, and it needs an entry in [NOTICE](NOTICE).
