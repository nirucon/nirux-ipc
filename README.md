# nirux-ipc

Small X11 root-property state contract for NIRUX components. It depends only on
`x11rb` and supports Rust 1.75 and later.

The provider creates a `Publisher` with its X11 connection, root window and an
uppercase key, then calls `publish` when the payload changes. The publisher owns
an unmapped window and a per-key selection; it deletes its property on clean
shutdown. The DND key has the payload `on` or `off`.

The reader subscribes to root `PropertyNotify`, calls `read`, and watches the
returned owner for `DestroyNotify`. On either event it reads again; `None` means
unknown and callers should use their normal fallback. The selection ownership
check ensures a property left behind by a crashed provider is never fresh.

Run `cargo test --locked` and `xvfb-run -a cargo test --locked --test x11 -- --ignored`.
