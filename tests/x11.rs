use nirux_ipc::{read, Publisher, DND};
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
    assert_eq!(read(&reader, root, DND).unwrap().unwrap().payload, "on");
    publisher.publish("off").unwrap();
    let old = read(&reader, root, DND).unwrap().unwrap();
    assert_eq!(old.payload, "off");
    drop(publisher);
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
