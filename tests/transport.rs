//! End-to-end printing over a loopback TCP socket and generic writers.

use std::io::Read;
use std::net::TcpListener;
use std::thread;
use std::time::Duration;

use appforge_escpos::{Error, Printer, Profile, Receipt, preview};

#[test]
fn prints_over_loopback_tcp() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let addr = listener.local_addr().unwrap();
    let server = thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut received = Vec::new();
        stream.read_to_end(&mut received).unwrap();
        received
    });

    let profile = Profile::epson_tm_80();
    let receipt = Receipt::new(profile.clone())
        .title("Bistro Alpha")
        .key_value("Espresso", "990 Ft")
        .qr("https://example.org/receipt/42")
        .unwrap()
        .cut();
    let expected = receipt.build().unwrap();

    let mut printer = Printer::connect_tcp_timeout(addr, Duration::from_secs(5), profile).unwrap();
    printer.print(&receipt).unwrap();
    printer.write_all(&[0x1B, b'p', 0, 25, 250]).unwrap();
    drop(printer);

    let received = server.join().unwrap();
    assert_eq!(&received[..expected.len()], expected.as_slice());
    assert_eq!(&received[expected.len()..], &[0x1B, b'p', 0, 25, 250]);
    assert!(preview(&received).ends_with("[CUT]\n[DRAWER PIN2]\n"));
}

#[test]
fn connect_failures_are_io_errors() {
    // Bind then drop to get a port that refuses connections.
    let port = TcpListener::bind("127.0.0.1:0")
        .unwrap()
        .local_addr()
        .unwrap()
        .port();
    let err = Printer::connect_tcp_timeout(
        ("127.0.0.1", port),
        Duration::from_millis(500),
        Profile::generic_80(),
    )
    .unwrap_err();
    assert!(matches!(err, Error::Io(_)));

    let err = Printer::connect_tcp_timeout("127.0.0.1:9", Duration::ZERO, Profile::generic_80())
        .unwrap_err();
    assert!(matches!(err, Error::InvalidArgument(_)));
}

#[test]
fn generic_writer_and_device_file() {
    let mut printer = Printer::new(Vec::new(), Profile::sunmi_80());
    let receipt = printer.receipt().line("Sunmi").cut_full();
    printer.print(&receipt).unwrap();
    // Sunmi desktop units cut partially only.
    assert_eq!(
        printer.into_inner(),
        [
            &[0x1B, b'@', 0x1B, b'R', 0, 0x1C, b'.'][..],
            b"Sunmi\n",
            &[0x1D, b'V', 66, 0]
        ]
        .concat()
    );

    let path = std::env::temp_dir().join(format!("appforge-escpos-lp-{}", std::process::id()));
    std::fs::write(&path, b"").unwrap();
    let mut device = Printer::open_device(&path, Profile::generic_58()).unwrap();
    device.write_all(b"\x1b@hello\n").unwrap();
    drop(device);
    assert_eq!(std::fs::read(&path).unwrap(), b"\x1b@hello\n");
    std::fs::remove_file(&path).unwrap();
    assert!(matches!(
        Printer::open_device("/nonexistent/dev/lp9", Profile::generic_58()),
        Err(Error::Io(_))
    ));
}

#[test]
fn deferred_errors_surface_in_print() {
    let mut printer = Printer::new(Vec::new(), Profile::generic_58());
    let receipt = printer.receipt().size(0, 1);
    assert!(matches!(
        printer.print(&receipt),
        Err(Error::InvalidArgument(_))
    ));
    assert!(printer.get_ref().is_empty());
}
