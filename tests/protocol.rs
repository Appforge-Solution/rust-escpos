//! Byte-for-byte checks of the emitted ESC/POS commands.

use appforge_escpos::{
    Align, BarcodeOptions, Bitmap, Cutter, Dither, DrawerPin, Error, Font, HriPosition, ImageMode,
    ImageOptions, PixelFormat, Profile, QrErrorCorrection, QrOptions, Receipt, Symbology, Utf8Mode,
    preview, preview_with,
};

const ESC: u8 = 0x1B;
const GS: u8 = 0x1D;

fn build(r: Receipt) -> Vec<u8> {
    r.build().expect("receipt builds")
}

/// Bytes after the profile's initialisation sequence.
fn body(bytes: &[u8], profile: &Profile) -> Vec<u8> {
    let init = Receipt::new(profile.clone()).build().unwrap();
    assert!(bytes.starts_with(&init), "missing init sequence");
    bytes[init.len()..].to_vec()
}

fn epson_body(bytes: &[u8]) -> Vec<u8> {
    body(bytes, &Profile::epson_tm_80())
}

#[test]
fn init_styles_feed_cut_drawer() {
    let bytes = build(
        Receipt::new(Profile::epson_tm_80())
            .bold(true)
            .line("A")
            .bold(false)
            .align(Align::Center)
            .line("B")
            .align(Align::Left)
            .size(2, 2)
            .line("C")
            .size(1, 1)
            .underline(true)
            .invert(true)
            .font(Font::B)
            .text("D")
            .font(Font::A)
            .invert(false)
            .underline(false)
            .feed(2)
            .cut()
            .cut_full()
            .open_cash_drawer(DrawerPin::Pin2)
            .open_cash_drawer(DrawerPin::Pin5),
    );
    // ESC a is sent when the next line starts, after the immediate GS ! size change.
    let expected: Vec<u8> = [
        &[ESC, b'E', 1][..],
        b"A\n",
        &[ESC, b'E', 0],
        &[ESC, b'a', 1],
        b"B\n",
        &[GS, b'!', 0x11],
        &[ESC, b'a', 0],
        b"C\n",
        &[GS, b'!', 0x00],
        &[ESC, b'-', 1],
        &[GS, b'B', 1],
        &[ESC, b'M', 1],
        b"D",
        &[ESC, b'M', 0],
        &[GS, b'B', 0],
        &[ESC, b'-', 0],
        &[ESC, b'd', 2],
        // Standard TM-T20/TM-T88 autocutters are partial-cut only: cut_full() degrades.
        &[GS, b'V', 66, 0],
        &[GS, b'V', 66, 0],
        &[ESC, b'p', 0, 25, 250],
        &[ESC, b'p', 1, 25, 250],
    ]
    .concat();
    assert_eq!(epson_body(&bytes), expected);
    // A full-cut variant opts in explicitly.
    let p = Profile::epson_tm_80().with_cutter(Cutter::FullAndPartial);
    let bytes = build(Receipt::new(p.clone()).cut_full());
    assert_eq!(body(&bytes, &p), [GS, b'V', 65, 0]);
}

#[test]
fn size_encodes_both_multipliers() {
    let bytes = build(Receipt::new(Profile::epson_tm_80()).size(8, 3).size(1, 8));
    assert_eq!(epson_body(&bytes), [GS, b'!', 0x72, GS, b'!', 0x07]);
}

#[test]
fn clone_profiles_cancel_kanji_and_beep() {
    let bytes = build(Receipt::new(Profile::xprinter_58()).beep());
    assert_eq!(
        bytes,
        [ESC, b'@', ESC, b'R', 0, 0x1C, b'.', ESC, b'B', 1, 3]
    );
    // Epson has no ESC B buzzer: beep() is a no-op there. ESC R 0 selects the US set and
    // GS ( D disables the DLE DC4 real-time commands.
    let bytes = build(Receipt::new(Profile::epson_tm_58()).beep());
    assert_eq!(
        bytes,
        [
            ESC, b'@', ESC, b'R', 0, GS, b'(', b'D', 5, 0, 20, 1, 0, 2, 0
        ]
    );
}

#[test]
fn codepage_select_is_emitted_only_on_switch() {
    let bytes = build(
        Receipt::new(Profile::epson_tm_80())
            .line("é")
            .line("é")
            .line("ő"),
    );
    // é: CP437 (n=0) is the first table that has it; ő needs CP852 (n=18).
    assert_eq!(
        epson_body(&bytes),
        [
            &[ESC, b't', 0, 0x82, 0x0A, 0x82, 0x0A][..],
            &[ESC, b't', 18, 0x8B, 0x0A],
        ]
        .concat()
    );
}

#[test]
fn qr_model2_functions_165_167_169_180_181() {
    let bytes = build(Receipt::new(Profile::epson_tm_80()).qr("AB").unwrap());
    let expected: Vec<u8> = [
        &[ESC, b'a', 1][..],
        &[GS, b'(', b'k', 4, 0, 49, 65, 50, 0],
        &[GS, b'(', b'k', 3, 0, 49, 67, 6],
        &[GS, b'(', b'k', 3, 0, 49, 69, 49],
        &[GS, b'(', b'k', 5, 0, 49, 80, 48, b'A', b'B'],
        &[GS, b'(', b'k', 3, 0, 49, 81, 48],
        &[ESC, b'a', 0],
    ]
    .concat();
    assert_eq!(epson_body(&bytes), expected);
}

#[test]
fn qr_store_length_is_little_endian_len_plus_three() {
    let data = "x".repeat(300);
    let opts = QrOptions::new()
        .module_size(3)
        .error_correction(QrErrorCorrection::High)
        .align(Align::Left);
    let bytes = build(
        Receipt::new(Profile::epson_tm_80())
            .qr_with(&data, opts)
            .unwrap(),
    );
    let store = bytes
        .windows(7)
        .position(|w| w[..3] == [GS, b'(', b'k'] && w[5..] == [49, 80])
        .unwrap();
    // 303 = 0x012F
    assert_eq!(&bytes[store + 3..store + 5], &[0x2F, 0x01]);
    assert!(
        bytes
            .windows(8)
            .any(|w| w == [GS, b'(', b'k', 3, 0, 49, 67, 3])
    );
    assert!(
        bytes
            .windows(8)
            .any(|w| w == [GS, b'(', b'k', 3, 0, 49, 69, 51])
    );
    assert_eq!(preview(&bytes), format!("[QR: {data}]\n"));
}

#[test]
fn barcodes_function_b() {
    let cases: &[(&str, Symbology, &[u8])] = &[
        ("590123412345", Symbology::Ean13, &[67, 12]),
        ("5901234123457", Symbology::Ean13, &[67, 13]),
        ("9638507", Symbology::Ean8, &[68, 7]),
        ("03600029145", Symbology::UpcA, &[65, 11]),
        ("CODE-39 $", Symbology::Code39, &[69, 9]),
        ("123456", Symbology::Itf, &[70, 6]),
    ];
    for &(data, sym, head) in cases {
        let bytes = build(
            Receipt::new(Profile::epson_tm_80())
                .barcode(data, sym)
                .unwrap(),
        );
        let expected: Vec<u8> = [
            &[ESC, b'a', 1][..],
            &[GS, b'h', 80, GS, b'w', 3, GS, b'H', 2],
            &[GS, b'k'],
            head,
            data.as_bytes(),
            &[ESC, b'a', 0],
        ]
        .concat();
        assert_eq!(epson_body(&bytes), expected, "{sym}");
        assert_eq!(
            preview(&bytes),
            format!("[BARCODE {}: {data}]\n", sym.name())
        );
    }
}

#[test]
fn code128_uses_code_set_c_for_even_digit_runs_and_b_otherwise() {
    let opts = BarcodeOptions::new()
        .height(100)
        .module_width(2)
        .hri(HriPosition::None)
        .align(Align::Left);
    let bytes = build(
        Receipt::new(Profile::epson_tm_80())
            .barcode_with("20261215", Symbology::Code128, opts)
            .unwrap(),
    );
    assert_eq!(
        epson_body(&bytes),
        [
            GS, b'h', 100, GS, b'w', 2, GS, b'H', 0, GS, b'k', 73, 6, b'{', b'C', 20, 26, 12, 15
        ]
    );
    let bytes = build(
        Receipt::new(Profile::epson_tm_80())
            .barcode("INV-{42}", Symbology::Code128)
            .unwrap(),
    );
    assert!(bytes.ends_with(&[
        GS, b'k', 73, 11, b'{', b'B', b'I', b'N', b'V', b'-', b'{', b'{', b'4', b'2', b'}', ESC,
        b'a', 0
    ]));
    assert_eq!(preview(&bytes), "[BARCODE CODE128: INV-{42}]\n");
}

fn black(width: u32, height: u32) -> Vec<u8> {
    vec![0u8; (width * height) as usize]
}

#[test]
fn gs_v_0_raster_with_chunking() {
    let px = black(16, 3);
    let bmp = Bitmap::with_format(16, 3, &px, PixelFormat::Luma8).unwrap();
    let opts = ImageOptions::new()
        .align(Align::Left)
        .dither(Dither::Threshold(128));
    let one = build(
        Receipt::new(Profile::epson_tm_80().with_raster_chunk_height(None))
            .bitmap_with(&bmp, opts)
            .unwrap(),
    );
    assert_eq!(
        epson_body(&one),
        [
            GS, b'v', b'0', 0, 2, 0, 3, 0, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF
        ]
    );
    let chunked = build(
        Receipt::new(Profile::epson_tm_80().with_raster_chunk_height(Some(2)))
            .bitmap_with(&bmp, opts)
            .unwrap(),
    );
    assert_eq!(
        epson_body(&chunked),
        [
            GS, b'v', b'0', 0, 2, 0, 2, 0, 0xFF, 0xFF, 0xFF, 0xFF, //
            GS, b'v', b'0', 0, 2, 0, 1, 0, 0xFF, 0xFF,
        ]
    );
    assert_eq!(preview(&chunked), "[IMAGE 16x3]\n");
}

#[test]
fn esc_star_24_dot_columns() {
    let px = black(2, 1);
    let bmp = Bitmap::new(2, 1, &px).unwrap();
    let opts = ImageOptions::new()
        .align(Align::Left)
        .mode(ImageMode::EscStar)
        .dither(Dither::Threshold(128));
    let bytes = build(
        Receipt::new(Profile::epson_tm_80())
            .bitmap_with(&bmp, opts)
            .unwrap(),
    );
    assert_eq!(
        epson_body(&bytes),
        [
            ESC, b'3', 24, //
            ESC, b'*', 33, 2, 0, 0x80, 0, 0, 0x80, 0, 0, 0x0A, //
            ESC, b'2'
        ]
    );
    assert_eq!(preview(&bytes), "[IMAGE 2x24]\n");
}

#[test]
fn raw_bytes_reset_tracked_codepage() {
    let bytes = build(
        Receipt::new(Profile::epson_tm_80())
            .text("é")
            .raw(&[ESC, b't', 0])
            .text("é"),
    );
    assert_eq!(
        epson_body(&bytes),
        [ESC, b't', 0, 0x82, ESC, b't', 0, ESC, b't', 0, 0x82]
    );
}

#[test]
fn esc_star_band_feed_follows_the_model() {
    let px = black(2, 1);
    let bmp = Bitmap::new(2, 1, &px).unwrap();
    let opts = ImageOptions::new()
        .align(Align::Left)
        .mode(ImageMode::EscStar)
        .dither(Dither::Threshold(128));
    // TM-T88 / SRP-350 (1/360" unit): ESC 3 48 (0x30). Star (24 dots at 203 dpi in the
    // 1/360" GS P default): ESC 3 43 (0x2B). 203-dpi 1:1 printers: ESC 3 24 (0x18).
    for (p, n) in [
        (Profile::epson_tm_t88(), 0x30),
        (Profile::bixolon_srp350(), 0x30),
        (Profile::star_tsp650ii(), 0x2B),
        (Profile::star_tsp700ii(), 0x2B),
        (Profile::star_escpos_58(), 0x2B),
        (Profile::epson_tm_t20(), 0x18),
        (Profile::xprinter_80(), 0x18),
        (Profile::rongta_58(), 0x18),
        (Profile::sunmi_80(), 0x18),
        (Profile::generic_58(), 0x18),
        (Profile::generic_80().with_band_feed_units(255), 0xFF),
    ] {
        let bytes = build(Receipt::new(p.clone()).bitmap_with(&bmp, opts).unwrap());
        let b = body(&bytes, &p);
        assert_eq!(&b[..3], &[ESC, b'3', n], "{}", p.name());
        assert_eq!(&b[b.len() - 2..], &[ESC, b'2']);
    }
}

#[test]
fn star_qr_families_follow_the_star_manual() {
    // TSP650II: GS ( k, not ESC GS y (Star ESC/POS Rev 2.52 pp. 332, 337).
    let p = Profile::star_tsp650ii();
    let bytes = build(Receipt::new(p.clone()).qr("AB").unwrap());
    let expected: Vec<u8> = [
        &[ESC, b'a', 1][..],
        &[GS, b'(', b'k', 4, 0, 49, 65, 50, 0],
        &[GS, b'(', b'k', 3, 0, 49, 67, 6],
        &[GS, b'(', b'k', 3, 0, 49, 69, 49],
        &[GS, b'(', b'k', 5, 0, 49, 80, 48, b'A', b'B'],
        &[GS, b'(', b'k', 3, 0, 49, 81, 48],
        &[ESC, b'a', 0],
    ]
    .concat();
    assert_eq!(body(&bytes, &p), expected);
    assert!(!bytes.windows(3).any(|w| w == [ESC, GS, b'y']));
    assert_eq!(preview(&bytes), "[QR: AB]\n");
    // TSP700II: ESC GS y, not GS ( k.
    let p = Profile::star_tsp700ii();
    let bytes = build(Receipt::new(p.clone()).qr("AB").unwrap());
    let expected: Vec<u8> = [
        &[ESC, b'a', 1][..],
        &[ESC, GS, b'y', b'S', b'0', 2],
        &[ESC, GS, b'y', b'S', b'1', 1],
        &[ESC, GS, b'y', b'S', b'2', 6],
        &[ESC, GS, b'y', b'D', b'1', 0, 2, 0, b'A', b'B'],
        &[ESC, GS, b'y', b'P'],
        &[ESC, b'a', 0],
    ]
    .concat();
    assert_eq!(body(&bytes, &p), expected);
    assert!(!bytes.windows(3).any(|w| w == [GS, b'(', b'k']));
    assert_eq!(preview(&bytes), "[QR: AB]\n");
    // Generic Star ESC/POS emulation has no verified QR command: fail closed.
    for p in [Profile::star_escpos_80(), Profile::star_escpos_58()] {
        assert!(matches!(
            Receipt::new(p).qr("AB"),
            Err(Error::UnsupportedFeature(_))
        ));
    }
}

#[test]
fn qr_data_cannot_smuggle_commands() {
    for p in [Profile::epson_tm_80(), Profile::star_tsp700ii()] {
        for data in [
            &b"https://x.test/\x1ba\x02"[..],
            b"\x1d\x56\x41\x00",
            b"a\x7f",
            b"\xc2\x85next",
            b"\x9b31m",
        ] {
            assert!(
                matches!(Receipt::new(p.clone()).qr(data), Err(Error::InvalidQr(_))),
                "{} {data:?}",
                p.name()
            );
        }
        assert!(matches!(
            Receipt::new(p.clone()).qr("pay\u{202E}moc.live"),
            Err(Error::ForbiddenCharacter('\u{202E}'))
        ));
        assert!(Receipt::new(p).qr("WIFI:T:WPA;S:x;;\r\n\t€").is_ok());
    }
}

#[test]
fn bidi_controls_never_reach_the_printer() {
    let bidi = [
        '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}',
        '\u{2068}', '\u{2069}', '\u{200E}', '\u{200F}', '\u{061C}',
    ];
    let profiles = [
        Profile::sunmi_58(),
        Profile::sunmi_80().with_utf8_mode(Utf8Mode::SunmiFsC),
        Profile::epson_tm_t88vii(),
        Profile::epson_tm_t88(),
    ];
    for p in &profiles {
        for &c in &bidi {
            let text = format!("Total{c}99");
            let receipts = [
                Receipt::new(p.clone()).text(&text),
                Receipt::new(p.clone()).line(&text),
                Receipt::new(p.clone()).key_value(&text, "1"),
                Receipt::new(p.clone()).key_value("1", &text),
                Receipt::new(p.clone()).columns(&[appforge_escpos::Column::left(text.clone())]),
                Receipt::new(p.clone()).center(&text),
                Receipt::new(p.clone()).title(&text),
            ];
            for r in receipts {
                assert!(
                    matches!(r.build(), Err(Error::ForbiddenCharacter(x)) if x == c),
                    "{} U+{:04X}",
                    p.name(),
                    u32::from(c)
                );
            }
            assert!(matches!(
                Receipt::new(p.clone()).qr(&text),
                Err(Error::ForbiddenCharacter(_))
            ));
        }
    }
    // The bytes E2 80 AE (U+202E in UTF-8) are never emitted, even in UTF-8 mode.
    let p = Profile::epson_tm_t88vii();
    let r = Receipt::new(p).line("a\u{202E}b");
    assert!(r.build().is_err());
}

#[test]
fn rongta_codepage_slots() {
    let p = Profile::rongta_80();
    let bytes = build(Receipt::new(p.clone()).line("Привет"));
    assert_eq!(
        body(&bytes, &p),
        [
            &[ESC, b't', 7][..],
            &[0x8F, 0xE0, 0xA8, 0xA2, 0xA5, 0xE2, 0x0A]
        ]
        .concat()
    );
    assert_eq!(preview_with(&bytes, &p), "Привет\n");
    let bytes = build(Receipt::new(p.clone()).line("Ελλάδα"));
    let b = body(&bytes, &p);
    assert_eq!(&b[..3], &[ESC, b't', 17]);
    assert_eq!(preview_with(&bytes, &p), "Ελλάδα\n");
    // Xprinter keeps CP866 at 17.
    let x = Profile::xprinter_80();
    let bytes = build(Receipt::new(x.clone()).line("Привет"));
    assert_eq!(&body(&bytes, &x)[..3], &[ESC, b't', 17]);
}

#[test]
fn wide_bars_are_profile_specific() {
    let opts = BarcodeOptions::new().module_width(6);
    // Star wide bars at width 6 are 18 dots: 5 × (42 + 54) + 120 = 600 > 576.
    assert!(matches!(
        Receipt::new(Profile::star_tsp700ii()).barcode_with("ABC", Symbology::Code39, opts),
        Err(Error::SymbolTooWide {
            required: 600,
            available: 576
        })
    ));
    // Epson wide bars at width 6 are 16 dots: 5 × (42 + 48) + 120 = 570 <= 576.
    assert!(
        Receipt::new(Profile::epson_tm_t20())
            .barcode_with("ABC", Symbology::Code39, opts)
            .is_ok()
    );
    // ITF on Star at width 6: 24 + 2 × (36 + 18) + 18 + 12 + 120 = 282.
    assert!(
        Receipt::new(Profile::star_tsp700ii())
            .barcode_with("12", Symbology::Itf, opts)
            .is_ok()
    );
}

#[test]
fn handheld_sunmi_has_no_cutter_or_drawer() {
    let p = Profile::sunmi_58();
    let bytes = build(Receipt::new(p.clone()).line("x").cut().cut_full());
    assert_eq!(body(&bytes, &p), b"x\n");
    assert!(matches!(
        Receipt::new(p).open_cash_drawer(DrawerPin::Pin2).build(),
        Err(Error::UnsupportedFeature(_))
    ));
}
