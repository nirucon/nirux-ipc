# nirux-ipc

Small Rust library that names and carries the X11 state shared between NIRUX processes.

**Status: dev** · Part of the [NIRUX](https://github.com/nirucon/nirux) suite · [MIT License](LICENSE)

## About

NIRUX components share small pieces of live state, such as whether the screen
is locked, studio mode is on or Do Not Disturb is set, through plain X11: root
window properties, selections and client messages. No daemon, no socket and no
polling. `nirux-ipc` is the one registry of those names and their formats, so
every component reads and writes them the same way.

It is a library crate for developers of NIRUX components. There is nothing to
install as a user.

## Features

- **Registry** (`nirux_ipc::prop`): every shared name with its type, for
  example `LOCK_READY` (`_NIRU_LOCK_READY`, a window), `STUDIO`
  (`_NIRUWM_STUDIO`, text), `PRESENTING` (`_NIRUWM_PRESENTING`, a cardinal)
  `IDLE_INHIBIT` (`_NIRU_IDLE_INHIBIT`, text) and `FRUGAL`
  (`_NIRUX_FRUGAL`, text). Names and formats are the
  wire contract between releases and never change.
- **Atoms**: `Atoms::new` interns every registered name in one round trip.
  Typed `read_*`, `write_*`, `delete`, `send_message` and `selection_owner`
  use the cached atoms, and `find` maps an event's atom back to its name.
  `lock_window` returns the lock window only while it still exists and is
  viewable.
- **Waiting without polling**: `wait_property` and `wait_ack` block in
  `poll(2)` on the X connection and wake on `PropertyNotify`, with a timeout.
  niructl uses them for every acknowledgement from the window manager.
- **Owned state**: key `DND` becomes the root property `_NIRUX_DND`, and the
  selection `_NIRUX_DND_OWNER` marks the live provider. Values are UTF-8,
  versioned (`v1;OWNER;PAYLOAD`) and at most 4096 bytes. `read` and `Reader`
  return `Some(Fresh { owner, payload })` only when the recorded owner still
  holds the selection; otherwise `None`, meaning "unknown, use your normal
  fallback".
- `Publisher` takes the key once (the only server grab), then publishes with
  no grab and no round trip. It holds anything that dereferences to a
  connection (`&conn`, `Rc` or `Arc`), so it can live beside its connection.
- **Device events** (feature `uevent`): `uevent::UeventSocket::open(&["power_supply"])`
  reads udev's broadcast with a kernel BPF filter, so other devices never
  wake the process; without udev it falls back to the kernel's broadcast.
  `uevent::properties` gives the `KEY=value` part of either kind of message.
- Depends only on `x11rb` 0.13 and `libc`; supports Rust 1.75 and later.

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

Shared properties: intern once, then read and write by name.

```rust
let atoms = nirux_ipc::Atoms::new(&conn)?;
let studio = atoms.read_text(&conn, root, nirux_ipc::prop::STUDIO)?;
let locked = atoms.lock_window(&conn, root)?.is_some();
```

Acknowledgements: send a request with a serial, then wait for the answer.

```rust
let ack = atoms.get(nirux_ipc::prop::WM_LAYOUT_SAVE_ACK);
let done = nirux_ipc::wait_ack(&conn, root, ack, Duration::from_millis(500), |v| v == serial)?;
```

Owned state, provider: create a `Publisher` with its X11 connection, root
window and an uppercase key, then call `publish` whenever the value changes.

```rust
let mut publisher = nirux_ipc::Publisher::new(&conn, root, nirux_ipc::DND)?;
publisher.publish("on")?;
```

Owned state, reader: subscribe to `PropertyNotify` on the root window and call
`read` (or keep a `Reader`). Also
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
cargo test --locked --all-features
xvfb-run -a cargo test --locked --test x11 -- --ignored
```

CI also runs `cargo fmt --check`, `cargo clippy --locked --all-targets -- -D warnings`
and the tests on Rust 1.75.

## Status, disclaimer and how it's made

**Status: dev.** NIRULOCK, NIRUNOTIFY, NIRULAUNCHER and NIRUWM (niructl, niruidle) use the registry from version 0.2.0; NIRUBAR, NIRUNOTIFY and NIRUWM use the `uevent` module from 0.3.0. The API may still change; the wire names and formats do not.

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
