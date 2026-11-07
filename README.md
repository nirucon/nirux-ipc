# nirux-ipc

Small Rust library for a versioned X11 root-window state contract between NIRUX processes.

**Status: dev** · Part of the [NIRUX](https://github.com/nirucon/nirux) suite · [MIT License](LICENSE)

## About

NIRUX components sometimes need to share a small piece of live state, such as
whether Do Not Disturb is on, without a daemon, a socket or polling. `nirux-ipc`
does it with plain X11: the provider publishes a value as a root-window property
and owns a matching selection; readers watch the property and the owner, so a
value left behind by a crashed provider is never mistaken for a fresh one.

It is a library crate for developers of NIRUX components. There is nothing to
install as a user.

## Features

- One key per value: key `DND` becomes the root property `_NIRUX_DND`, and the
  selection `_NIRUX_DND_OWNER` marks the live provider. Keys are `A-Z`, `0-9`
  and `_`.
- Values are UTF-8, versioned (`v1;OWNER;PAYLOAD`) and at most 4096 bytes.
- `Publisher` owns an unmapped window and the selection, and deletes its
  property on clean shutdown.
- `read` returns `Some(Fresh { owner, payload })` only when the recorded owner
  still holds the selection; otherwise `None`, meaning "unknown, use your normal
  fallback".
- The constant `DND` names the Do Not Disturb key; its payload is `on` or `off`.
- Depends only on `x11rb` 0.13; supports Rust 1.75 and later.

## Requirements

- Rust 1.75 or later.
- An X11 server for the integration test (`xvfb-run` works).

## Installation

Add it as a Git dependency:

```toml
[dependencies]
nirux-ipc = { git = "https://github.com/nirucon/nirux-ipc" }
```

## Usage

Provider: create a `Publisher` with its X11 connection, root window and an
uppercase key, then call `publish` whenever the value changes.

```rust
let mut publisher = nirux_ipc::Publisher::new(&conn, root, nirux_ipc::DND)?;
publisher.publish("on")?;
```

Reader: subscribe to `PropertyNotify` on the root window and call `read`. Also
watch the returned `owner` window for `DestroyNotify`. On either event, read
again.

```rust
match nirux_ipc::read(&conn, root, nirux_ipc::DND)? {
    Some(fresh) => println!("DND is {}", fresh.payload),
    None => { /* unknown: use the normal fallback */ }
}
```

## Building from source

```sh
cargo test --locked
xvfb-run -a cargo test --locked --test x11 -- --ignored
```

CI also runs `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`
and the tests on Rust 1.75.

## Status, disclaimer and how it's made

**Status: dev.** The contract and its tests exist, but no NIRUX component uses this crate yet, and the API may change before one does.

NIRUX and every niru* project are made by me, Nicklas Rudolfsson
([@nirucon](https://github.com/nirucon)), for me. They are tailored to my own
needs, preferences and workflows, on my own machines. If they fit yours too,
that's a nice bonus.

- **Free and open source.** Anyone is free to use, study, change and share
  it under the [MIT License](LICENSE).
- **No guarantees.** There is no warranty of any kind. Use it at your own
  risk, read what you install and keep backups of anything that matters.
- **How it's made.** Some of these projects I built from scratch by hand. In
  more recent releases I have used Claude, Anthropic's AI, to do much of the
  heavy lifting under my direction: I decide what to build and how it should
  behave, and I test it on my own machines. It saves me a lot of time, and
  the result is quite OK.
- **Alpha, beta, dev, and maybe forever.** Most things here are alpha, beta
  or dev, and may stay that way. Maybe one day there will be a real stable
  release, but given how fast development moves, and how I am as a person,
  maybe never :)

| Label | Meaning |
|---|---|
| dev | Under active construction; may not build, install or work yet. |
| alpha | Works on my machines, but incomplete or rough; expect breaking changes. |
| beta | In daily use on my machines and mostly complete; rough edges remain. |

## License

MIT License, see [LICENSE](LICENSE). Copyright (c) 2026 NIRU contributors.
