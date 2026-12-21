# runes-extensions

First-party UI and standalone provider extensions for [The-Terrans/runes](https://github.com/The-Terrans/runes).

All crates depend on `runes-protocol` from `The-Terrans/runes`.

## Crates

```
runes-tui/             the terminal UI binary: socket client, app state, input editor, drawing
runes-chatgpt/         standalone ChatGPT plan provider: browser login, refresh and Responses API
runes-openrouter/      standalone OpenRouter provider: browser login, catalog and Chat Completions
```

## Install

Build from source (requires git access to `The-Terrans/runes` while private):

```sh
cargo install --locked --path runes-tui
cargo install --locked --path runes-openrouter
cargo install --locked --path runes-chatgpt
```

Alternatively, download the [latest published release](https://github.com/The-Terrans/runes-releases/releases/latest)
(static Linux x86_64 binaries) into `~/.local/bin`:

```sh
mkdir -p ~/.local/bin
curl -fsSL https://github.com/The-Terrans/runes-releases/releases/latest/download/runes-extensions-x86_64-unknown-linux-musl.tar.gz \
  | tar -xz -C ~/.local/bin --strip-components=1 \
      runes-extensions-x86_64-unknown-linux-musl/runes-tui \
      runes-extensions-x86_64-unknown-linux-musl/runes-openrouter \
      runes-extensions-x86_64-unknown-linux-musl/runes-chatgpt
```

See [The-Terrans/runes](https://github.com/The-Terrans/runes) for configuration (`~/.runes/config.json`),
`runes login`, and usage details.

## Develop and test

```sh
cargo test --workspace
cargo build
```

To develop against local changes in a sibling `runes` checkout without pushing first, pass a Cargo
patch override:

```sh
cargo test --workspace --config 'patch."https://github.com/The-Terrans/runes.git".runes-protocol.path="../rust-harness/runes-protocol"'
```

### GitHub Actions (while `The-Terrans/runes` is private)

`.github/workflows/ci.yml` and `.github/workflows/release.yml` use a repository secret named
`RUNES_REPO_TOKEN` (a read-only token for `The-Terrans/runes`) so Cargo can fetch `runes-protocol`
in CI.
