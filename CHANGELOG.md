# Changelog

## Unreleased (p4-ipc)

0.2.0: nirux-ipc becomes the registry of NIRUX X11 state.

- New registry `nirux_ipc::prop` with the names and types of the shared root
  properties, selections and client messages (lock, launcher, studio,
  presenting, idle, configuration serial, theme, monitors and niructl's
  acknowledgements). The names and formats are unchanged, so components built
  before and after this crate interoperate.
- New `Atoms`: every registered atom interned once, in one round trip, with
  typed reads and writes and `lock_window`. `Atoms::shared` keeps one set
  per process.
- New `wait_property` and `wait_ack`: block on the X connection until a
  property answers, with a timeout, instead of sleep-polling.
- `Publisher::publish` no longer grabs the server and makes no round trip
  (35 us to 1.4 us per call on Xvfb). The one grab is in `Publisher::new`.
- `Publisher` holds anything that dereferences to a connection (`&conn`,
  `Rc`, `Arc`), so it can live beside its connection. New `handle_event`,
  `verify` and `owner`.
- New `Reader`: a key's atoms interned once; a read takes two round trips
  instead of about eight (66 us to 18 us per call on Xvfb).
- The `_NIRULANCHER_*` names are registered as `LEGACY_LAUNCHER_*` next to
  the correct `_NIRULAUNCHER_*` ones. The legacy names will be removed one
  release after NIRULAUNCHER 0.25.
