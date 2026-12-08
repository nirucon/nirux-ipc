//! The registry of NIRUX X11 state, and the small contracts around it.
//!
//! NIRUX processes share state through X11: root-window properties, selections
//! and client messages. This crate is the one place that names them.
//!
//! - [`prop`]: every registered name, with its type ([`Kind`]). The names and
//!   formats are the wire contract between processes of different releases, so
//!   they never change; a misspelt name is replaced by adding the correct one
//!   next to it and keeping the old one for a release (see
//!   [`prop::LEGACY_LAUNCHER_SELECTION`]).
//! - [`Atoms`]: all registered atoms, interned once in a single round trip,
//!   with typed reads and writes ([`Atoms::shared`] keeps one set per
//!   process).
//! - [`wait_property`] and [`wait_ack`]: block until a property says what a
//!   caller waits for, woken by `PropertyNotify` instead of sleep-polling.
//! - [`Publisher`], [`Reader`] and [`read`]: versioned state with a live,
//!   observable owner (`_NIRUX_<KEY>`), for new keys such as [`DND`].
//! - `uevent` (feature `uevent`): a kernel device event socket that wakes
//!   only for the subsystems asked for.
//!
//! Readers of owned state must watch both the root property and the returned
//! owner window. When either changes or the owner is destroyed, read again.

use std::error::Error;
use std::os::fd::{AsRawFd, RawFd};
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection,
    protocol::{
        xproto::{
            Atom, AtomEnum, ChangeWindowAttributesAux, ConnectionExt, CreateWindowAux, EventMask,
            MapState, PropMode, Window, WindowClass,
        },
        Event,
    },
    rust_connection::{RustConnection, Stream},
    wrapper::ConnectionExt as _,
    CURRENT_TIME, NONE,
};

#[cfg(feature = "uevent")]
pub mod uevent;

pub const DND: &str = "DND";
const MAX_PAYLOAD: usize = 4096;
/// Longest text a typed read returns (`_NIRUWM_STUDIO_SAVED`, monitor lists).
const MAX_TEXT: u32 = 1 << 20;
pub type Result<T> = std::result::Result<T, Box<dyn Error + Send + Sync>>;

/// How a registered name is used on the wire.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A property of type `WINDOW`, format 32, one value.
    Window,
    /// A property of type `CARDINAL`, format 32, one value.
    Cardinal,
    /// A property of type `UTF8_STRING`, format 8.
    Text,
    /// A selection: its owner is a live client.
    Selection,
    /// The type of a format-32 `ClientMessage`.
    Message,
}

/// One registered name. Compare with [`Atoms::get`] or [`Atoms::find`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Prop {
    index: usize,
    pub name: &'static str,
    pub kind: Kind,
}

macro_rules! registry {
    ($( $(#[$doc:meta])* $id:ident = $name:literal, $kind:ident; )*) => {
        #[allow(non_camel_case_types, clippy::upper_case_acronyms, dead_code)]
        #[repr(usize)]
        enum Index { $($id,)* COUNT }
        /// The registered names. Never rename or retype one: processes from
        /// different releases meet on these during a rolling update.
        pub mod prop {
            use super::{Index, Kind, Prop};
            $( $(#[$doc])* pub const $id: Prop = Prop {
                index: Index::$id as usize,
                name: $name,
                kind: Kind::$kind,
            }; )*
            /// Every registered name, in registry order.
            pub const ALL: &[Prop] = &[$($id,)*];
        }
    };
}

registry! {
    // ── Lock ────────────────────────────────────────────────────────────
    /// NIRULOCK's lock window while the lock is up and drawn. A killed locker
    /// can leave it behind; the window is gone then, so check it
    /// ([`Atoms::lock_window`]).
    LOCK_READY = "_NIRU_LOCK_READY", Window;
    /// NIRULOCK to the window manager (`_NET_SUPPORTING_WM_CHECK`):
    /// `data[0]` is 1 when locking, 0 when unlocked.
    WM_LOCK = "_NIRUWM_LOCK", Message;
    /// Owned by the running NIRULAUNCHER (single instance).
    LAUNCHER_SELECTION = "_NIRULAUNCHER_SELECTION", Selection;
    /// To the launcher's selection owner: bring the running launcher forward.
    LAUNCHER_ACTIVATE = "_NIRULAUNCHER_ACTIVATE", Message;
    /// To the launcher's selection owner: close now, a lock is starting.
    LAUNCHER_LOCK = "_NIRULAUNCHER_LOCK", Message;
    /// Deprecated spelling of [`LAUNCHER_SELECTION`], still owned and honoured
    /// by NIRULAUNCHER 0.25 for older peers. Remove in the release after.
    LEGACY_LAUNCHER_SELECTION = "_NIRULANCHER_SELECTION", Selection;
    /// Deprecated spelling of [`LAUNCHER_ACTIVATE`]; see above.
    LEGACY_LAUNCHER_ACTIVATE = "_NIRULANCHER_ACTIVATE", Message;
    /// Deprecated spelling of [`LAUNCHER_LOCK`]; see above.
    LEGACY_LAUNCHER_LOCK = "_NIRULANCHER_LOCK", Message;

    // ── Session state shared by the suite ───────────────────────────────
    /// Serial that changes whenever the shared configuration should be
    /// read again.
    CONFIG_SERIAL = "_NIRU_CONFIG_SERIAL", Cardinal;
    /// The theme in effect, published by the window manager.
    THEME = "_NIRUWM_THEME", Text;
    /// One line per screen, published by the window manager.
    MONITORS = "_NIRUWM_MONITORS", Text;
    /// "1" while the window manager's session daemon keeps the session
    /// frugal (on battery, when enabled); absent otherwise. Written as
    /// `STRING`. Readers stop animations and title scrolling.
    FRUGAL = "_NIRUX_FRUGAL", Text;
    /// The window manager's binding mode in effect, or what a pending key
    /// waits for ("resize", "mark set"); empty in the default mode.
    WM_MODE = "_NIRUWM_MODE", Text;
    /// On a client window, not the root: the window's mark (one character),
    /// kept on the window so a restart of the manager keeps it.
    WM_MARK = "_NIRUWM_MARK", Text;

    // ── Studio, presenting, idle ────────────────────────────────────────
    /// Studio (DAW) mode: "on" or "off". Present means the window manager
    /// supports studio mode.
    STUDIO = "_NIRUWM_STUDIO", Text;
    /// What studio mode changed and how to put it back (`key=value` lines).
    STUDIO_SAVED = "_NIRUWM_STUDIO_SAVED", Text;
    /// 1 while presenting (screen sharing); readers hide private modules.
    PRESENTING = "_NIRUWM_PRESENTING", Cardinal;
    /// Session-scoped idle inhibition; the value names the holder.
    IDLE_INHIBIT = "_NIRU_IDLE_INHIBIT", Text;
    /// Features of the running NIRUIDLE, space separated.
    IDLE_FEATURES = "_NIRUIDLE_FEATURES", Text;
    /// `app<TAB>reason` lines: programs that asked the idle ladder to wait.
    IDLE_APP_INHIBIT = "_NIRUIDLE_APP_INHIBIT", Text;

    // ── niructl requests and acknowledgements ───────────────────────────
    /// niructl's command message to the window manager.
    WM_COMMAND = "_NIRUWM_COMMAND", Message;
    /// 1 on the root when the window manager acknowledges reloads.
    WM_ACK_CONTROL = "_NIRUWM_ACK_CONTROL", Cardinal;
    /// Serial of the last reload; the high bit marks a rejected one.
    WM_CONFIG_ACK = "_NIRUWM_CONFIG_ACK", Cardinal;
    /// Serial of the last `layout save`.
    WM_LAYOUT_SAVE_ACK = "_NIRUWM_LAYOUT_SAVE_ACK", Cardinal;
    /// Serial of the last restart request; the high bit marks a refusal.
    WM_RESTART_ACK = "_NIRUWM_RESTART_ACK", Cardinal;
    /// The bar position: top, bottom, hidden or disabled.
    WM_BAR_STATE = "_NIRUWM_BAR_STATE", Text;
    /// Window swallowing: on or off.
    WM_SWALLOW = "_NIRUWM_SWALLOW", Text;
    /// The answer to `niructl do`, on the requester's window.
    WM_DO_RESULT = "_NIRUWM_DO_RESULT", Text;
    /// The answer to `niructl debug windows`, on the requester's window.
    WM_DEBUG_RESULT = "_NIRUWM_DEBUG_RESULT", Text;
}

/// All registered atoms of one connection, interned once.
#[derive(Clone, Debug)]
pub struct Atoms {
    atoms: [Atom; Index::COUNT as usize],
    utf8: Atom,
}

impl Atoms {
    /// Intern every registered name and `UTF8_STRING` in one round trip.
    pub fn new<C: Connection>(c: &C) -> Result<Self> {
        let utf8 = c.intern_atom(false, b"UTF8_STRING")?;
        let cookies = prop::ALL
            .iter()
            .map(|p| c.intern_atom(false, p.name.as_bytes()))
            .collect::<std::result::Result<Vec<_>, _>>()?;
        let mut atoms = [NONE; Index::COUNT as usize];
        for (slot, cookie) in atoms.iter_mut().zip(cookies) {
            *slot = cookie.reply()?.atom;
        }
        Ok(Self {
            atoms,
            utf8: utf8.reply()?.atom,
        })
    }

    /// The registry atoms of this process's X server, interned on first use
    /// and kept for the life of the process. Atoms belong to the server, so
    /// every connection to it shares them; use this only in processes that
    /// talk to one X server (every NIRUX helper does).
    pub fn shared<C: Connection>(c: &C) -> Result<&'static Atoms> {
        static SHARED: std::sync::OnceLock<Atoms> = std::sync::OnceLock::new();
        if let Some(atoms) = SHARED.get() {
            return Ok(atoms);
        }
        let atoms = Atoms::new(c)?;
        Ok(SHARED.get_or_init(|| atoms))
    }

    pub fn get(&self, p: Prop) -> Atom {
        self.atoms[p.index]
    }

    pub fn utf8(&self) -> Atom {
        self.utf8
    }

    /// The registered name an event's atom stands for.
    pub fn find(&self, atom: Atom) -> Option<Prop> {
        self.atoms
            .iter()
            .position(|a| *a == atom && atom != NONE)
            .map(|i| prop::ALL[i])
    }

    /// Whether `atom` is `p`.
    pub fn is(&self, atom: Atom, p: Prop) -> bool {
        atom != NONE && self.get(p) == atom
    }

    /// A `WINDOW` property, `None` when absent or not 32-bit. Any type is
    /// accepted, as the readers before this crate did (`xprop -f NAME 32x`
    /// writes `CARDINAL`).
    pub fn read_window<C: Connection>(&self, c: &C, w: Window, p: Prop) -> Result<Option<Window>> {
        debug_assert_eq!(p.kind, Kind::Window, "{}", p.name);
        let reply = c
            .get_property(false, w, self.get(p), AtomEnum::ANY, 0, 1)?
            .reply()?;
        Ok(reply
            .value32()
            .and_then(|mut v| v.next())
            .filter(|w| *w != NONE))
    }

    /// A `CARDINAL` property, `None` when absent or not 32-bit (any type is
    /// accepted, like [`read_window`](Self::read_window)).
    pub fn read_cardinal<C: Connection>(&self, c: &C, w: Window, p: Prop) -> Result<Option<u32>> {
        debug_assert_eq!(p.kind, Kind::Cardinal, "{}", p.name);
        let reply = c
            .get_property(false, w, self.get(p), AtomEnum::ANY, 0, 1)?
            .reply()?;
        Ok(reply.value32().and_then(|mut v| v.next()))
    }

    /// A text property, `None` when absent. Any 8-bit type is accepted, as the
    /// readers before this crate did (`xprop -set` writes `STRING`).
    pub fn read_text<C: Connection>(&self, c: &C, w: Window, p: Prop) -> Result<Option<String>> {
        debug_assert_eq!(p.kind, Kind::Text, "{}", p.name);
        let reply = c
            .get_property(false, w, self.get(p), AtomEnum::ANY, 0, MAX_TEXT / 4)?
            .reply()?;
        if reply.type_ == NONE || reply.format != 8 {
            return Ok(None);
        }
        Ok(Some(String::from_utf8_lossy(&reply.value).into_owned()))
    }

    /// Replace a `WINDOW` property. Sends only; the caller flushes.
    pub fn write_window<C: Connection>(&self, c: &C, w: Window, p: Prop, v: Window) -> Result<()> {
        debug_assert_eq!(p.kind, Kind::Window, "{}", p.name);
        c.change_property32(PropMode::REPLACE, w, self.get(p), AtomEnum::WINDOW, &[v])?;
        Ok(())
    }

    /// Replace a `CARDINAL` property. Sends only; the caller flushes.
    pub fn write_cardinal<C: Connection>(&self, c: &C, w: Window, p: Prop, v: u32) -> Result<()> {
        debug_assert_eq!(p.kind, Kind::Cardinal, "{}", p.name);
        c.change_property32(PropMode::REPLACE, w, self.get(p), AtomEnum::CARDINAL, &[v])?;
        Ok(())
    }

    /// Replace a `UTF8_STRING` property. Sends only; the caller flushes.
    pub fn write_text<C: Connection>(&self, c: &C, w: Window, p: Prop, v: &str) -> Result<()> {
        debug_assert_eq!(p.kind, Kind::Text, "{}", p.name);
        c.change_property8(PropMode::REPLACE, w, self.get(p), self.utf8, v.as_bytes())?;
        Ok(())
    }

    /// Delete a property. Sends only; the caller flushes.
    pub fn delete<C: Connection>(&self, c: &C, w: Window, p: Prop) -> Result<()> {
        c.delete_property(w, self.get(p))?;
        Ok(())
    }

    /// Send a format-32 client message of type `p` to `to` (no event mask:
    /// it reaches the window's owner only). Sends only; the caller flushes.
    pub fn send_message<C: Connection>(
        &self,
        c: &C,
        to: Window,
        p: Prop,
        data: [u32; 5],
    ) -> Result<()> {
        debug_assert_eq!(p.kind, Kind::Message, "{}", p.name);
        let event = x11rb::protocol::xproto::ClientMessageEvent::new(32, to, self.get(p), data);
        c.send_event(false, to, EventMask::NO_EVENT, event)?;
        Ok(())
    }

    /// The current owner of a selection, `None` when unowned.
    pub fn selection_owner<C: Connection>(&self, c: &C, p: Prop) -> Result<Option<Window>> {
        debug_assert_eq!(p.kind, Kind::Selection, "{}", p.name);
        let owner = c.get_selection_owner(self.get(p))?.reply()?.owner;
        Ok((owner != NONE).then_some(owner))
    }

    /// The NIRULOCK window that holds [`prop::LOCK_READY`], only while that
    /// window still exists and is viewable. Two round trips.
    pub fn lock_window<C: Connection>(&self, c: &C, root: Window) -> Result<Option<Window>> {
        let Some(window) = self.read_window(c, root, prop::LOCK_READY)? else {
            return Ok(None);
        };
        Ok(match c.get_window_attributes(window)?.reply() {
            Ok(a) if a.map_state == MapState::VIEWABLE => Some(window),
            _ => None,
        })
    }
}

// ── Waiting for a property ─────────────────────────────────────────────────

/// A connection whose socket can be waited on.
pub trait Pollable: Connection {
    fn raw_fd(&self) -> RawFd;
}

impl<S: Stream + AsRawFd + Send + Sync> Pollable for RustConnection<S> {
    fn raw_fd(&self) -> RawFd {
        self.stream().as_raw_fd()
    }
}

/// Wait until `check` returns `Some`, for at most `timeout`.
///
/// `check` runs once right away and again after every `PropertyNotify` of
/// `atom` on `window`; between those the process sleeps in `poll(2)` on the X
/// connection, so the answer is seen as soon as it is published (no
/// sleep-polling). `Ok(None)` means the time ran out.
///
/// Selects `PropertyChange` on `window` for this connection, adding to the
/// mask it already has. Other events that arrive meanwhile are discarded,
/// so use a connection that does not need them (niructl's own).
pub fn wait_property<C, T, F>(
    c: &C,
    window: Window,
    atom: Atom,
    timeout: Duration,
    mut check: F,
) -> Result<Option<T>>
where
    C: Pollable,
    F: FnMut(&C) -> Result<Option<T>>,
{
    let deadline = Instant::now() + timeout;
    // Subscribe before the first check, so a change in between is not lost.
    let mask = c.get_window_attributes(window)?.reply()?.your_event_mask;
    if !mask.contains(EventMask::PROPERTY_CHANGE) {
        c.change_window_attributes(
            window,
            &ChangeWindowAttributesAux::new().event_mask(mask | EventMask::PROPERTY_CHANGE),
        )?
        .check()?;
    }
    if let Some(value) = check(c)? {
        return Ok(Some(value));
    }
    loop {
        let mut changed = false;
        while let Some(event) = c.poll_for_event()? {
            if let Event::PropertyNotify(e) = event {
                changed |= e.window == window && e.atom == atom;
            }
        }
        if changed {
            if let Some(value) = check(c)? {
                return Ok(Some(value));
            }
            continue;
        }
        let left = deadline.saturating_duration_since(Instant::now());
        if left.is_zero() {
            return Ok(None);
        }
        c.flush()?;
        let mut fds = [libc::pollfd {
            fd: c.raw_fd(),
            events: libc::POLLIN,
            revents: 0,
        }];
        let ms = left.as_millis().clamp(1, i32::MAX as u128) as i32;
        // SAFETY: one valid pollfd for the duration of the call.
        let n = unsafe { libc::poll(fds.as_mut_ptr(), 1, ms) };
        if n < 0 && std::io::Error::last_os_error().kind() != std::io::ErrorKind::Interrupted {
            return Err(std::io::Error::last_os_error().into());
        }
    }
}

/// Wait for a `CARDINAL` acknowledgement on `window` that `accept`s.
///
/// The usual contract: the requester sends a serial, the peer publishes it
/// (some peers set the high bit to say "refused"). Returns the accepted value,
/// or `Ok(None)` when `timeout` passed first.
pub fn wait_ack<C: Pollable>(
    c: &C,
    window: Window,
    atom: Atom,
    timeout: Duration,
    mut accept: impl FnMut(u32) -> bool,
) -> Result<Option<u32>> {
    wait_property(c, window, atom, timeout, |c| {
        let value = c
            .get_property(false, window, atom, AtomEnum::ANY, 0, 1)?
            .reply()?
            .value32()
            .and_then(|mut v| v.next());
        Ok(value.filter(|v| accept(*v)))
    })
}

// ── Owned, versioned state (`_NIRUX_<KEY>`) ─────────────────────────────────

/// A value verified against its live X11 selection owner.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fresh {
    pub owner: Window,
    pub payload: String,
}

fn names(key: &str) -> Result<(String, String)> {
    if key.is_empty()
        || !key
            .bytes()
            .all(|b| b.is_ascii_uppercase() || b.is_ascii_digit() || b == b'_')
    {
        return Err("invalid NIRUX state key".into());
    }
    Ok((format!("_NIRUX_{key}"), format!("_NIRUX_{key}_OWNER")))
}

/// Intern a key's property, selection and `UTF8_STRING` in one round trip.
fn key_atoms<C: Connection + ?Sized>(c: &C, key: &str) -> Result<(Atom, Atom, Atom)> {
    let (property, selection) = names(key)?;
    let property = c.intern_atom(false, property.as_bytes())?;
    let selection = c.intern_atom(false, selection.as_bytes())?;
    let utf8 = c.intern_atom(false, b"UTF8_STRING")?;
    Ok((
        property.reply()?.atom,
        selection.reply()?.atom,
        utf8.reply()?.atom,
    ))
}

fn parse(value: &[u8]) -> Option<Fresh> {
    let value = std::str::from_utf8(value).ok()?;
    let mut parts = value.splitn(3, ';');
    if parts.next()? != "v1" {
        return None;
    }
    let owner = parts.next()?.parse::<Window>().ok()?;
    let payload = parts.next()?;
    if owner == NONE || payload.len() > MAX_PAYLOAD {
        return None;
    }
    Some(Fresh {
        owner,
        payload: payload.to_owned(),
    })
}

/// Owns one key; keep this value alive for as long as the state is valid.
///
/// `C` is anything that dereferences to a connection: `&RustConnection`,
/// `Rc<RustConnection>` or `Arc<RustConnection>`, so a publisher can live in
/// the same struct as its connection.
pub struct Publisher<C>
where
    C: std::ops::Deref,
    C::Target: Connection,
{
    conn: C,
    root: Window,
    owner: Window,
    property: Atom,
    selection: Atom,
    utf8: Atom,
    last: Option<String>,
    lost: bool,
}

impl<C> Publisher<C>
where
    C: std::ops::Deref,
    C::Target: Connection,
{
    /// Take ownership of `key`; fails when another live process owns it.
    ///
    /// The only server grab is here, once, to make "check unowned, then take"
    /// atomic between two publishers starting together.
    pub fn new(conn: C, root: Window, key: &str) -> Result<Self> {
        let c = &*conn;
        let (property, selection, utf8) = key_atoms(c, key)?;
        let owner = c.generate_id()?;
        c.create_window(
            0,
            owner,
            root,
            0,
            0,
            1,
            1,
            0,
            WindowClass::INPUT_ONLY,
            0,
            &CreateWindowAux::new(),
        )?;
        // A disconnected client releases the grab automatically.
        c.grab_server()?;
        let acquired = (|| -> Result<bool> {
            if c.get_selection_owner(selection)?.reply()?.owner != NONE {
                return Ok(false);
            }
            c.set_selection_owner(owner, selection, CURRENT_TIME)?;
            Ok(c.get_selection_owner(selection)?.reply()?.owner == owner)
        })();
        c.ungrab_server()?;
        c.flush()?;
        match acquired {
            Ok(true) => Ok(Self {
                conn,
                root,
                owner,
                property,
                selection,
                utf8,
                last: None,
                lost: false,
            }),
            other => {
                let _ = c.destroy_window(owner);
                let _ = c.flush();
                match other {
                    Err(e) => Err(e),
                    _ => Err("state key already owned".into()),
                }
            }
        }
    }

    /// The window that owns the key; readers watch it.
    pub fn owner(&self) -> Window {
        self.owner
    }

    /// Feed events of the publisher's connection here; returns `true` for a
    /// `SelectionClear` of this key, after which [`publish`](Self::publish)
    /// fails. Only a misbehaving client can take an owned key.
    pub fn handle_event(&mut self, event: &Event) -> bool {
        match event {
            Event::SelectionClear(e) if e.selection == self.selection && e.owner == self.owner => {
                self.lost = true;
                true
            }
            _ => false,
        }
    }

    /// Publish only changes; an empty payload is valid.
    ///
    /// No server grab and no round trip: the property is replaced and the
    /// connection flushed. Readers check the owner themselves, and a key can
    /// only change hands after this owner is gone (see [`new`](Self::new)).
    pub fn publish(&mut self, payload: &str) -> Result<()> {
        if payload.len() > MAX_PAYLOAD {
            return Err("NIRUX state payload too large".into());
        }
        if self.lost {
            return Err("NIRUX state ownership lost".into());
        }
        if self.last.as_deref() == Some(payload) {
            return Ok(());
        }
        let value = format!("v1;{};{}", self.owner, payload);
        let c = &*self.conn;
        c.change_property8(
            PropMode::REPLACE,
            self.root,
            self.property,
            self.utf8,
            value.as_bytes(),
        )?;
        c.flush()?;
        self.last = Some(payload.to_owned());
        Ok(())
    }

    /// Ask the server whether this publisher still owns its key (one round
    /// trip). For tests and diagnostics; `publish` does not need it.
    pub fn verify(&mut self) -> Result<bool> {
        let owner = self
            .conn
            .get_selection_owner(self.selection)?
            .reply()?
            .owner;
        self.lost |= owner != self.owner;
        Ok(!self.lost)
    }
}

impl<C> Drop for Publisher<C>
where
    C: std::ops::Deref,
    C::Target: Connection,
{
    fn drop(&mut self) {
        // No grab needed: while this window owns the selection no other
        // publisher can take the key, so the property deleted here is ours.
        let c = &*self.conn;
        if c.get_selection_owner(self.selection)
            .ok()
            .and_then(|cookie| cookie.reply().ok())
            .map(|r| r.owner)
            == Some(self.owner)
        {
            let _ = c.delete_property(self.root, self.property);
            let _ = c.set_selection_owner(NONE, self.selection, CURRENT_TIME);
        }
        let _ = c.destroy_window(self.owner);
        let _ = c.flush();
    }
}

/// Reads one key with its atoms interned once.
#[derive(Clone, Copy, Debug)]
pub struct Reader {
    root: Window,
    property: Atom,
    selection: Atom,
    utf8: Atom,
}

impl Reader {
    /// One round trip (the key's atoms).
    pub fn new<C: Connection>(c: &C, root: Window, key: &str) -> Result<Self> {
        let (property, selection, utf8) = key_atoms(c, key)?;
        Ok(Self {
            root,
            property,
            selection,
            utf8,
        })
    }

    /// The root property to match in `PropertyNotify`.
    pub fn property(&self) -> Atom {
        self.property
    }

    /// Read fresh state and subscribe to destruction of its owner on this
    /// connection (`StructureNotify` on the owner's private window). The
    /// caller must also subscribe to `PropertyChange` on the root window.
    /// Two round trips.
    pub fn read<C: Connection>(&self, c: &C) -> Result<Option<Fresh>> {
        let property = c.get_property(
            false,
            self.root,
            self.property,
            AtomEnum::ANY,
            0,
            (MAX_PAYLOAD + 32).div_ceil(4) as u32,
        )?;
        let current = c.get_selection_owner(self.selection)?;
        let reply = property.reply()?;
        let current = current.reply()?.owner;
        if reply.type_ != self.utf8 || reply.format != 8 || reply.bytes_after != 0 {
            return Ok(None);
        }
        let Some(value) = parse(&reply.value) else {
            return Ok(None);
        };
        if current != value.owner {
            return Ok(None);
        }
        let subscribed = c.change_window_attributes(
            value.owner,
            &ChangeWindowAttributesAux::new().event_mask(EventMask::STRUCTURE_NOTIFY),
        )?;
        let again = c.get_selection_owner(self.selection)?;
        if subscribed.check().is_err() {
            let _ = again.reply();
            return Ok(None);
        }
        // Verified again after subscribing, closing the read/subscribe race.
        if again.reply()?.owner != value.owner {
            return Ok(None);
        }
        Ok(Some(value))
    }
}

/// Read fresh state once; see [`Reader::read`]. Prefer a kept [`Reader`] in
/// event loops: this interns the key's atoms on every call.
pub fn read<C: Connection>(conn: &C, root: Window, key: &str) -> Result<Option<Fresh>> {
    Reader::new(conn, root, key)?.read(conn)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_keys_and_versioned_payloads() {
        assert!(names("DND").is_ok());
        assert!(names("bad;key").is_err());
        assert_eq!(
            parse(b"v1;123;on;extra"),
            Some(Fresh {
                owner: 123,
                payload: "on;extra".into()
            })
        );
        for input in [
            b"v2;123;on".as_slice(),
            b"v1;0;on",
            b"v1;abc;on",
            b"v1;123",
            b"\xff",
        ] {
            assert_eq!(parse(input), None);
        }
    }

    #[test]
    fn registry_names_are_unique_and_never_change() {
        let mut names: Vec<&str> = prop::ALL.iter().map(|p| p.name).collect();
        names.sort_unstable();
        names.dedup();
        assert_eq!(names.len(), prop::ALL.len());
        for (i, p) in prop::ALL.iter().enumerate() {
            assert_eq!(p.index, i);
            assert!(p.name.starts_with("_NIRU"), "{}", p.name);
        }
        // The wire contract: these exact names and types are what older and
        // newer releases meet on.
        let fixed = [
            (prop::LOCK_READY, "_NIRU_LOCK_READY", Kind::Window),
            (prop::WM_LOCK, "_NIRUWM_LOCK", Kind::Message),
            (prop::STUDIO, "_NIRUWM_STUDIO", Kind::Text),
            (prop::STUDIO_SAVED, "_NIRUWM_STUDIO_SAVED", Kind::Text),
            (prop::PRESENTING, "_NIRUWM_PRESENTING", Kind::Cardinal),
            (prop::IDLE_INHIBIT, "_NIRU_IDLE_INHIBIT", Kind::Text),
            (prop::CONFIG_SERIAL, "_NIRU_CONFIG_SERIAL", Kind::Cardinal),
            (prop::FRUGAL, "_NIRUX_FRUGAL", Kind::Text),
            (prop::WM_MODE, "_NIRUWM_MODE", Kind::Text),
            (prop::WM_MARK, "_NIRUWM_MARK", Kind::Text),
            (
                prop::LEGACY_LAUNCHER_SELECTION,
                "_NIRULANCHER_SELECTION",
                Kind::Selection,
            ),
            (
                prop::LEGACY_LAUNCHER_LOCK,
                "_NIRULANCHER_LOCK",
                Kind::Message,
            ),
            (
                prop::LAUNCHER_SELECTION,
                "_NIRULAUNCHER_SELECTION",
                Kind::Selection,
            ),
        ];
        for (p, name, kind) in fixed {
            assert_eq!((p.name, p.kind), (name, kind));
        }
    }
}
