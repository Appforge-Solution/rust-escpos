//! Regression tests for the hardware-manual and security audit: real-time command
//! injection, model geometry, layout overflow, codepage slots and symbol widths.

use appforge_escpos::{
    Align, BarcodeOptions, Bitmap, CodePage, Column, Dither, Error, ImageMode, ImageOptions,
    PixelFormat, Profile, QrOptions, RealtimeGuard, Receipt, Symbology, contains_realtime_command,
    preview, preview_with,
};

fn body(bytes: &[u8], profile: &Profile) -> Vec<u8> {
    let init = Receipt::new(profile.clone()).build().unwrap();
    assert!(bytes.starts_with(&init));
    bytes[init.len()..].to_vec()
}

/// A 1-row luma bitmap whose packed 1-bit raster is exactly `bits`.
fn bitmap_spelling(bits: &[u8]) -> Vec<u8> {
    bits.iter()
        .flat_map(|&byte| (0..8).map(move |i| if byte & (0x80 >> i) != 0 { 0 } else { 255 }))
        .collect()
}

// ------------------------------------------------------------------ C1

#[test]
fn raster_pixels_cannot_pulse_the_drawer() {
    let hazard = [0x10, 0x14, 0x01, 0x00, 0x01];
    let px = bitmap_spelling(&hazard);
    let bmp = Bitmap::with_format(40, 1, &px, PixelFormat::Luma8).unwrap();
    let opts = ImageOptions::new()
        .align(Align::Left)
        .dither(Dither::Threshold(128));
    for profile in [
        Profile::epson_tm_80(),
        Profile::generic_80(),
        Profile::star_escpos_80(),
    ] {
        for mode in [ImageMode::Raster, ImageMode::EscStar] {
            let bytes = Receipt::new(profile.clone())
                .bitmap_with(&bmp, opts.mode(mode))
                .unwrap()
                .build()
                .unwrap();
            assert!(
                !contains_realtime_command(&bytes),
                "{} {mode:?}",
                profile.name()
            );
        }
    }
    // Exactly one dot is cleared in GS v 0 data.
    let p = Profile::epson_tm_80().with_raster_chunk_height(None);
    let bytes = Receipt::new(p.clone())
        .bitmap_with(&bmp, opts)
        .unwrap()
        .build()
        .unwrap();
    assert_eq!(
        body(&bytes, &p),
        [
            0x1D, b'v', b'0', 0, 5, 0, 1, 0, 0x00, 0x14, 0x01, 0x00, 0x01
        ]
    );
    // With the guard off the hazardous bytes go out unchanged (documented escape hatch).
    let off = p.with_realtime_guard(RealtimeGuard::Off);
    let bytes = Receipt::new(off)
        .bitmap_with(&bmp, opts)
        .unwrap()
        .build()
        .unwrap();
    assert!(contains_realtime_command(&bytes));
}

#[test]
fn epson_profiles_disable_dle_dc4_after_init() {
    let gs_paren_d = [0x1D, 0x28, 0x44, 0x05, 0x00, 0x14, 0x01, 0x00, 0x02, 0x00];
    for p in [
        Profile::epson_tm_t20(),
        Profile::epson_tm_t88(),
        Profile::epson_tm_t88vii(),
    ] {
        let bytes = Receipt::new(p).build().unwrap();
        assert_eq!(&bytes[..5], &[0x1B, b'@', 0x1B, b'R', 0]);
        assert_eq!(&bytes[5..15], &gs_paren_d);
    }
    let bytes = Receipt::new(Profile::generic_80()).build().unwrap();
    assert!(!bytes.windows(3).any(|w| w == [0x1D, 0x28, 0x44]));
}

#[test]
fn qr_payload_with_realtime_sequence_is_rejected() {
    // DLE is a C0 control: QR data containing it is rejected before any bytes are built,
    // under every real-time guard.
    for data in [
        &b"pay\x10\x14\x01\x00\x01"[..],
        b"\x10\x04\x01",
        b"x\x10\x05\x02",
        b"\x10\x00",
    ] {
        assert!(matches!(
            Receipt::new(Profile::epson_tm_80()).qr(data),
            Err(Error::InvalidQr(_))
        ));
        assert!(matches!(
            Receipt::new(Profile::epson_tm_80().with_realtime_guard(RealtimeGuard::Off)).qr(data),
            Err(Error::InvalidQr(_))
        ));
    }
    // A 1037-byte payload would put 10 04 into the Epson length field.
    assert!(matches!(
        Receipt::new(Profile::epson_tm_80()).qr(vec![b'a'; 1037]),
        Err(Error::RealtimeCommandInPayload(_))
    ));
    assert!(
        Receipt::new(Profile::epson_tm_80())
            .qr(vec![b'a'; 1036])
            .is_ok()
    );
}

#[test]
fn numeric_code128_never_spells_dle_dc4() {
    let bytes = Receipt::new(Profile::epson_tm_80())
        .barcode("1620010001", Symbology::Code128)
        .unwrap()
        .build()
        .unwrap();
    assert!(!contains_realtime_command(&bytes));
    assert!(
        bytes
            .windows(10)
            .any(|w| w == [b'{', b'B', b'1', b'6', b'{', b'C', 0x14, 0x01, 0x00, 0x01])
    );
    assert_eq!(preview(&bytes), "[BARCODE CODE128: 1620010001]\n");
}

// ------------------------------------------------------------------ C2/C3

#[test]
fn star_escpos_slots_are_verified_only() {
    let p = Profile::star_escpos_80();
    assert_eq!(p.codepage_number(CodePage::Cp857), None);
    assert_eq!(p.codepage_number(CodePage::Cp737), None);
    // Turkish falls back instead of selecting a slot the printer does not have.
    let bytes = Receipt::new(p.clone()).line("ğ").build().unwrap();
    assert!(!bytes.windows(3).any(|w| w == [0x1B, b't', 13]));
    assert_eq!(preview_with(&bytes, &p), "g\n");
}

#[test]
fn tm_t88_lays_out_42_columns() {
    let p = Profile::epson_tm_t88();
    let bytes = Receipt::new(p.clone())
        .key_value("Espresso", "990 Ft")
        .build()
        .unwrap();
    let out = preview_with(&bytes, &p);
    assert_eq!(out.trim_end().chars().count(), 42);
}

// ------------------------------------------------------------------ C4

fn row_lines(profile: &Profile, size: u8, cells: &[Column]) -> Result<Vec<String>, Error> {
    let bytes = Receipt::new(profile.clone())
        .size(size, 1)
        .columns(cells)
        .build()?;
    Ok(preview_with(&bytes, profile)
        .lines()
        .map(str::to_owned)
        .collect())
}

#[test]
fn extreme_weights_fill_exactly_32_columns() {
    let p = Profile::epson_tm_58();
    let lines = row_lines(
        &p,
        1,
        &[Column::left("a").weight(1), Column::right("b").weight(100)],
    )
    .unwrap();
    assert_eq!(lines[0].chars().count(), 32);
    assert!(lines[0].starts_with("a ") && lines[0].ends_with('b'));
}

#[test]
fn oversubscribed_double_width_row_is_an_error() {
    let p = Profile::epson_tm_58();
    let res = row_lines(
        &p,
        2,
        &[Column::left("x").width(12), Column::left("y").width(6)],
    );
    assert!(matches!(res, Err(Error::InvalidLayout(_))));
}

#[test]
fn transliteration_is_resolved_before_wrapping_cells() {
    let p = Profile::generic_58()
        .with_codepages(&[(CodePage::Cp437, 0)])
        .with_columns(8);
    let lines = row_lines(&p, 1, &[Column::left("€").width(1), Column::left("abc")]).unwrap();
    assert_eq!(lines, ["E abc", "U", "R"]);
    assert!(lines.iter().all(|l| l.chars().count() <= 8));
}

#[test]
fn absurd_widths_and_weights_are_errors_not_panics() {
    let p = Profile::epson_tm_58();
    for cells in [
        vec![Column::left("a").width(usize::MAX)],
        vec![
            Column::left("a").weight(usize::MAX),
            Column::left("b").weight(usize::MAX),
        ],
        vec![Column::left("a").width(0)],
        vec![],
    ] {
        assert!(matches!(
            row_lines(&p, 1, &cells),
            Err(Error::InvalidLayout(_))
        ));
    }
    let lines = row_lines(&p, 1, &[Column::left("a").weight(usize::MAX)]).unwrap();
    assert_eq!(lines, ["a"]);
}

// ------------------------------------------------------------------ M3 / M4 / M5 / M6

#[test]
fn bixolon_prints_turkish_greek_polish_hungarian_cyrillic_natively() {
    let p = Profile::bixolon_srp350();
    for text in [
        "ğİşı Türkçe",
        "Ελλάδα Αθήνα",
        "Zażółć gęślą jaźń",
        "Árvíztűrő tükörfúrógép",
        "Съешь же ещё",
    ] {
        let bytes = Receipt::new(p.clone()).line(text).build().unwrap();
        assert_eq!(preview_with(&bytes, &p), format!("{text}\n"), "{text}");
    }
}

#[test]
fn wpc1250_in_slot_0_does_not_garble() {
    let p = Profile::generic_80().with_codepage(CodePage::Wpc1250, 0);
    let bytes = Receipt::new(p.clone()).line("ő€").build().unwrap();
    assert_eq!(preview_with(&bytes, &p), "ő€\n");
    assert!(
        Profile::generic_80()
            .try_with_codepage(CodePage::Wpc1250, 0)
            .is_err()
    );
}

#[test]
fn greek_without_greek_table_is_romanised_per_word() {
    let p = Profile::generic_58().with_codepages(&[(CodePage::Cp437, 0)]);
    let bytes = Receipt::new(p.clone())
        .line("Ελλάδα Αθήνα")
        .build()
        .unwrap();
    assert_eq!(preview_with(&bytes, &p), "Ellada Athina\n");
}

#[test]
fn nfd_marks_stay_with_their_letter_when_hard_wrapping() {
    let p = Profile::epson_tm_80().with_columns(2);
    let bytes = Receipt::new(p.clone()).line("Ae\u{301}B").build().unwrap();
    assert_eq!(preview_with(&bytes, &p), "Aé\nB\n");
}

// ------------------------------------------------------------------ M9 / M10

#[test]
fn symbols_wider_than_the_paper_are_rejected() {
    let p = Profile::epson_tm_58();
    // Version 40 at module 3 needs (177 + 8) × 3 = 555 dots > 384.
    let big = "x".repeat(2900);
    let res = Receipt::new(p.clone()).qr_with(
        &big,
        QrOptions::new()
            .module_size(3)
            .error_correction(appforge_escpos::QrErrorCorrection::Low),
    );
    assert!(matches!(
        res,
        Err(Error::SymbolTooWide {
            required: 555,
            available: 384
        })
    ));
    // The automatic module size shrinks to fit instead.
    assert!(
        Receipt::new(p.clone())
            .qr_with(
                &big,
                QrOptions::new().error_correction(appforge_escpos::QrErrorCorrection::Low)
            )
            .is_ok()
    );
    let long = "INVOICE-2026-000123456";
    let res = Receipt::new(p.clone()).barcode_with(
        long,
        Symbology::Code128,
        BarcodeOptions::new().module_width(6),
    );
    assert!(matches!(res, Err(Error::SymbolTooWide { .. })));
    assert!(matches!(
        Receipt::new(p.clone()).barcode(&"A".repeat(40), Symbology::Code39),
        Err(Error::SymbolTooWide { .. })
    ));
    // EAN-13 at module 3: 113 × 3 = 339 dots fits 58 mm.
    assert!(
        Receipt::new(p)
            .barcode("5901234123457", Symbology::Ean13)
            .is_ok()
    );
}

#[test]
fn model_limits_are_enforced() {
    let p = Profile::bixolon_srp350();
    assert!(matches!(
        Receipt::new(p.clone()).qr_with("x", QrOptions::new().module_size(8)),
        Err(Error::InvalidQr(_))
    ));
    assert!(
        Receipt::new(p.clone())
            .qr_with("x", QrOptions::new().module_size(7))
            .is_ok()
    );
    // Raster bands never exceed the model's GS v 0 height limit.
    let px = vec![0u8; 8 * 5000];
    let bytes = Receipt::new(p.clone().with_raster_chunk_height(None))
        .bitmap_with(
            &Bitmap::new(8, 5000, &px).unwrap(),
            ImageOptions::new().align(Align::Left),
        )
        .unwrap()
        .build()
        .unwrap();
    let b = body(&bytes, &p);
    assert_eq!(&b[..8], &[0x1D, b'v', b'0', 0, 1, 0, 0xFF, 0x0F]);
}

#[cfg(feature = "image")]
#[test]
fn tall_image_is_rejected_from_its_header() {
    // 1×9000 PNG with a truncated IDAT: rejected as too tall from the header, not as corrupt.
    let mut png = b"\x89PNG\r\n\x1a\n".to_vec();
    let mut ihdr = Vec::new();
    ihdr.extend_from_slice(&1u32.to_be_bytes());
    ihdr.extend_from_slice(&9000u32.to_be_bytes());
    ihdr.extend_from_slice(&[8, 0, 0, 0, 0]);
    push_chunk(&mut png, b"IHDR", &ihdr);
    push_chunk(&mut png, b"IDAT", &[0x78, 0x9C, 0x00]);
    push_chunk(&mut png, b"IEND", &[]);
    let res = Receipt::new(Profile::epson_tm_80()).image_bytes(&png);
    assert!(
        matches!(res, Err(Error::ImageTooLarge { height: 9000, .. })),
        "{res:?}"
    );
}

#[cfg(feature = "image")]
fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
    let mut chunk = kind.to_vec();
    chunk.extend_from_slice(data);
    out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
    out.extend_from_slice(&chunk);
    out.extend_from_slice(&crc32(&chunk).to_be_bytes());
}

#[cfg(feature = "image")]
fn crc32(data: &[u8]) -> u32 {
    let mut crc = !0u32;
    for &b in data {
        crc ^= u32::from(b);
        for _ in 0..8 {
            crc = if crc & 1 != 0 {
                (crc >> 1) ^ 0xEDB8_8320
            } else {
                crc >> 1
            };
        }
    }
    !crc
}
