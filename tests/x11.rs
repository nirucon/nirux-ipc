use nirux_ipc::{prop, read, wait_ack, wait_property, Atoms, Publisher, Reader, DND};
use std::time::{Duration, Instant};
use x11rb::{
    connection::Connection,
    protocol::xproto::{ConnectionExt, PropMode},
    wrapper::ConnectionExt as _,
};

#[test]
#[ignore = "requires a private X11 display"]
fn ownership_publication_and_stale_property() {
    let (owner, screen) = x11rb::connect(None).unwrap();
    let (reader, _) = x11rb::connect(None).unwrap();
    let root = owner.setup().roots[screen].root;
    let mut publisher = Publisher::new(&owner, root, DND).unwrap();
    assert!(Publisher::new(&reader, root, DND).is_err());
    publisher.publish("on").unwrap();
    owner.sync().unwrap();
    assert_eq!(read(&reader, root, DND).unwrap().unwrap().payload, "on");
    publisher.publish("off").unwrap();
    owner.sync().unwrap();
    let old = read(&reader, root, DND).unwrap().unwrap();
    assert_eq!(old.payload, "off");
    assert!(publisher.verify().unwrap());
    drop(publisher);
    owner.sync().unwrap();
    assert_eq!(read(&reader, root, DND).unwrap(), None);
    // Simulate a property left behind by an abruptly disconnected publisher.
    let prop = reader
        .intern_atom(false, b"_NIRUX_DND")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    let utf8 = reader
        .intern_atom(false, b"UTF8_STRING")
        .unwrap()
        .reply()
        .unwrap()
        .atom;
    reader
        .change_property8(
            PropMode::REPLACE,
            root,
            prop,
            utf8,
            format!("v1;{};on", old.owner).as_bytes(),
        )
        .unwrap()
        .check()
        .unwrap();
    assert_eq!(read(&reader, root, DND).unwrap(), None);
    reader.delete_property(root, prop).unwrap().check().unwrap();
}

#[test]
#[ignore = "requires a private X11 display"]
fn disconnect_invalidates_state_and_notifies_reader() {
    let (owner, screen) = x11rb::connect(None).unwrap();
    let (reader, _) = x11rb::connect(None).unwrap();
    let root = owner.setup().roots[screen].root;
    let mut publisher = Publisher::new(&owner, root, "CRASH_TEST").unwrap();
    publisher.publish("on").unwrap();
    owner.sync().unwrap();
    let state = read(&reader, root, "CRASH_TEST").unwrap().unwrap();
    // Bypass clean Drop to model an abrupt process exit.
    std::mem::forget(publisher);
    drop(owner);
    loop {
        if let x11rb::protocol::Event::DestroyNotify(event) = reader.wait_for_event().unwrap() {
            assert_eq!(event.window, state.owner);
            break;
        }
    }
    assert_eq!(read(&reader, root, "CRASH_TEST").unwrap(), None);
}

#[test]
#[ignore = "requires a private X11 display"]
fn publisher_lives_beside_its_connection_and_reader_follows_changes() {
    use std::rc::Rc;
    struct App {
        conn: Rc<x11rb::rust_connection::RustConnection>,
        state: Publisher<Rc<x11rb::rust_connection::RustConnection>>,
    }
    let (conn, screen) = x11rb::connect(None).unwrap();
    let conn = Rc::new(conn);
    let root = conn.setup().roots[screen].root;
    let mut app = App {
        state: Publisher::new(Rc::clone(&conn), root, "OWNED_TEST").unwrap(),
        conn,
    };
    let (other, _) = x11rb::connect(None).unwrap();
    let reader = Reader::new(&other, root, "OWNED_TEST").unwrap();
    for value in ["a", "b", "", "b"] {
        app.state.publish(value).unwrap();
        app.conn.sync().unwrap();
        assert_eq!(reader.read(&other).unwrap().unwrap().payload, value);
    }
    assert_eq!(
        app.state.owner(),
        reader.read(&other).unwrap().unwrap().owner
    );
    let conn = Rc::clone(&app.conn);
    drop(app);
    conn.sync().unwrap();
    assert_eq!(reader.read(&other).unwrap(), None);
}

#[test]
#[ignore = "requires a private X11 display"]
fn registry_reads_and_writes_the_legacy_formats() {
    let (c, screen) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[screen].root;
    let atoms = Atoms::new(&c).unwrap();
    assert!(atoms.is(atoms.get(prop::STUDIO), prop::STUDIO));
    assert_eq!(
        atoms.find(atoms.get(prop::PRESENTING)),
        Some(prop::PRESENTING)
    );
    atoms.write_text(&c, root, prop::STUDIO, "on").unwrap();
    atoms.write_cardinal(&c, root, prop::PRESENTING, 1).unwrap();
    assert_eq!(
        atoms.read_text(&c, root, prop::STUDIO).unwrap().as_deref(),
        Some("on")
    );
    assert_eq!(
        atoms.read_cardinal(&c, root, prop::PRESENTING).unwrap(),
        Some(1)
    );
    // The lock marker is only believed while its window is viewable.
    let win = c.generate_id().unwrap();
    c.create_window(
        0,
        win,
        root,
        0,
        0,
        10,
        10,
        0,
        x11rb::protocol::xproto::WindowClass::INPUT_OUTPUT,
        0,
        &x11rb::protocol::xproto::CreateWindowAux::new().override_redirect(1),
    )
    .unwrap();
    atoms.write_window(&c, root, prop::LOCK_READY, win).unwrap();
    assert_eq!(
        atoms.read_window(&c, root, prop::LOCK_READY).unwrap(),
        Some(win)
    );
    assert_eq!(atoms.lock_window(&c, root).unwrap(), None);
    c.map_window(win).unwrap();
    assert_eq!(atoms.lock_window(&c, root).unwrap(), Some(win));
    c.destroy_window(win).unwrap();
    assert_eq!(atoms.lock_window(&c, root).unwrap(), None);
    for p in [prop::STUDIO, prop::PRESENTING, prop::LOCK_READY] {
        atoms.delete(&c, root, p).unwrap();
        c.sync().unwrap();
    }
    assert_eq!(atoms.read_text(&c, root, prop::STUDIO).unwrap(), None);
}

#[test]
#[ignore = "requires a private X11 display"]
fn wait_ack_wakes_on_the_answer_and_times_out_without_one() {
    let (c, screen) = x11rb::connect(None).unwrap();
    let root = c.setup().roots[screen].root;
    let atoms = Atoms::new(&c).unwrap();
    let ack = atoms.get(prop::WM_LAYOUT_SAVE_ACK);
    c.delete_property(root, ack).unwrap();
    c.sync().unwrap();
    // No answer: returns after the timeout, not before.
    let t = Instant::now();
    let none = wait_ack(&c, root, ack, Duration::from_millis(120), |v| v == 7).unwrap();
    assert_eq!(none, None);
    assert!(t.elapsed() >= Duration::from_millis(120));
    // A peer answers after a wrong value first; the right one wakes us.
    let peer = std::thread::spawn(move || {
        let (p, screen) = x11rb::connect(None).unwrap();
        let root = p.setup().roots[screen].root;
        let atoms = Atoms::new(&p).unwrap();
        std::thread::sleep(Duration::from_millis(50));
        atoms
            .write_cardinal(&p, root, prop::WM_LAYOUT_SAVE_ACK, 6)
            .unwrap();
        p.flush().unwrap();
        std::thread::sleep(Duration::from_millis(50));
        atoms
            .write_cardinal(&p, root, prop::WM_LAYOUT_SAVE_ACK, 7)
            .unwrap();
        p.sync().unwrap();
        Instant::now()
    });
    let got = wait_ack(&c, root, ack, Duration::from_secs(5), |v| v == 7).unwrap();
    let woke = Instant::now();
    let sent = peer.join().unwrap();
    assert_eq!(got, Some(7));
    let latency = woke.saturating_duration_since(sent);
    eprintln!("wait_ack latency after publish: {latency:?}");
    assert!(latency < Duration::from_millis(50), "{latency:?}");
    // An answer that is already there returns at once.
    let got = wait_property(&c, root, ack, Duration::from_secs(1), |c| {
        atoms.read_cardinal(c, root, prop::WM_LAYOUT_SAVE_ACK)
    })
    .unwrap();
    assert_eq!(got, Some(7));
    c.delete_property(root, ack).unwrap();
    c.sync().unwrap();
}
