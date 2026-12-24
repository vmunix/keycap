# Contributing to Keycap

For a bug, include your OS, the Keycap commit, and the steps to reproduce
it. Use fictional chat data. Remove account names, messages, and device
details from screenshots and logs.

For security issues, use [private reporting](SECURITY.md).

## Run locally

Follow the [build instructions](README.md#build). You can test the UI
without a Keybase account.

```sh
cargo run --locked -- --preview
```

## Before opening a pull request

Keep changes focused. Add a regression test for a bug fix when possible.
Update the README if you change shortcuts, settings, or visible behavior.

```sh
cargo fmt --all -- --check
gofmt -l service/main.go
cargo clippy --locked --all-targets -- -D warnings
cargo build --locked
cargo test --locked
cargo test --locked --no-default-features
```

The Go formatting check should print nothing. The default tests start a
signed-out service and use local Unix sockets. If you change media playback,
install FFmpeg and FFplay and run `cargo test --locked video -- --ignored`.

Open a pull request against `main`. Explain the change and list the checks
you ran. CI checks Linux and macOS. A maintainer may need to approve a
workflow run from a fork.

Contributions use the same [dual license](README.md#license) as Keycap.
