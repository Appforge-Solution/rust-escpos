//! Hostile and malformed input must be rejected cleanly, never panic or exhaust memory.

use appforge_escpos::raster::{MAX_INPUT_DIMENSION, MAX_OUTPUT_ROWS};
use appforge_escpos::{
    BarcodeOptions, Bitmap, Error, Profile, QrErrorCorrection, QrOptions, Receipt, Symbology,
    preview,
};

fn receipt() -> Receipt {
    Receipt::new(Profile::epson_tm_80())
}

#[test]
fn invalid_barcodes_are_rejected() {
    let bad: &[(&str, Symbology)] = &[
        ("", Symbology::Code128),
        ("Ünnep", Symbology::Code128),
        ("tab\there", Symbology::Code128),
        (&"9".repeat(600), Symbology::Code128),
        (&"x".repeat(254), Symbology::Code128),
        ("12345", Symbology::Ean13),
        ("5901234123458", Symbology::Ean13),
        ("590123412345X", Symbology::Ean13),
        ("1234567890", Symbology::Ean8),
        ("96385075", Symbology::Ean8),
        ("036000291453", Symbology::UpcA),
        ("lowercase", Symbology::Code39),
        ("A*B", Symbology::Code39),
        ("12345", Symbology::Itf),
        ("12a4", Symbology::Itf),
    ];
    for &(data, sym) in bad {
        let res = receipt().barcode(data, sym);
        assert!(
            matches!(res, Err(Error::InvalidBarcode { symbology, .. }) if symbology == sym),
            "{sym} {data:?} should be rejected"
        );
    }
    for opts in [
        BarcodeOptions::new().height(0),
        BarcodeOptions::new().module_width(1),
        BarcodeOptions::new().module_width(7),
    ] {
        assert!(
            receipt()
                .barcode_with("123", Symbology::Code128, opts)
                .is_err()
        );
    }
}

#[test]
fn oversized_qr_is_rejected_per_error_correction_level() {
    let cases = [
        (QrErrorCorrection::Low, 2953),
        (QrErrorCorrection::Medium, 2331),
        (QrErrorCorrection::Quartile, 1663),
        (QrErrorCorrection::High, 1273),
    ];
    for (level, max) in cases {
        let opts = QrOptions::new().error_correction(level);
        assert!(
            receipt().qr_with("x".repeat(max), opts).is_ok(),
            "{level:?}"
        );
        assert!(
            matches!(
                receipt().qr_with("x".repeat(max + 1), opts),
                Err(Error::InvalidQr(_))
            ),
            "{level:?}"
        );
    }
    // Numeric data has a larger capacity.
    assert!(receipt().qr("7".repeat(7089).as_str()).is_err());
    assert!(
        receipt()
            .qr_with(
                "7".repeat(7089),
                QrOptions::new().error_correction(QrErrorCorrection::Low)
            )
            .is_ok()
    );
    assert!(matches!(receipt().qr(""), Err(Error::InvalidQr(_))));
    assert!(
        receipt()
            .qr_with("x", QrOptions::new().module_size(0))
            .is_err()
    );
}

#[test]
fn huge_and_malformed_bitmaps_are_rejected() {
    assert!(matches!(
        Bitmap::new(MAX_INPUT_DIMENSION + 1, 1, &[]),
        Err(Error::ImageTooLarge { .. })
    ));
    assert!(matches!(
        Bitmap::new(16_384, 16_384, &[]),
        Err(Error::ImageTooLarge { .. })
    ));
    assert!(matches!(
        receipt().bitmap(4, 4, &[0; 15]),
        Err(Error::InvalidBitmap(_))
    ));
    assert!(matches!(
        receipt().bitmap(0, 0, &[]),
        Err(Error::InvalidBitmap(_))
    ));
    // Narrow but extremely tall: would print metres of paper.
    let tall = vec![0u8; (MAX_OUTPUT_ROWS + 1) as usize];
    assert!(matches!(
        receipt().bitmap(1, MAX_OUTPUT_ROWS + 1, &tall),
        Err(Error::ImageTooLarge { .. })
    ));
}

#[cfg(feature = "image")]
mod decoder_limits {
    use super::*;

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

    fn push_chunk(out: &mut Vec<u8>, kind: &[u8; 4], data: &[u8]) {
        let mut chunk = kind.to_vec();
        chunk.extend_from_slice(data);
        out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&chunk);
        out.extend_from_slice(&crc32(&chunk).to_be_bytes());
    }

    /// A structurally valid PNG claiming `w × h` RGBA pixels with a truncated IDAT stream.
    fn png_header(w: u32, h: u32) -> Vec<u8> {
        let mut out = b"\x89PNG\r\n\x1a\n".to_vec();
        let mut ihdr = Vec::new();
        ihdr.extend_from_slice(&w.to_be_bytes());
        ihdr.extend_from_slice(&h.to_be_bytes());
        ihdr.extend_from_slice(&[8, 6, 0, 0, 0]);
        push_chunk(&mut out, b"IHDR", &ihdr);
        push_chunk(&mut out, b"IDAT", &[0x78, 0x9C, 0x00]);
        push_chunk(&mut out, b"IEND", &[]);
        out
    }

    #[test]
    fn decompression_bomb_header_is_rejected_before_decoding() {
        let res = receipt().image_bytes(&png_header(100_000, 100_000));
        assert!(matches!(
            res,
            Err(Error::ImageTooLarge {
                width: 100_000,
                height: 100_000
            })
        ));
    }

    #[test]
    fn corrupt_images_are_decode_errors() {
        assert!(matches!(
            receipt().image_bytes(&png_header(10, 10)),
            Err(Error::ImageDecode(_))
        ));
        assert!(matches!(
            receipt().image_bytes(b"not an image at all"),
            Err(Error::ImageDecode(_))
        ));
        assert!(receipt().image_bytes(b"\xff\xd8\xff\xe0garbage").is_err());
    }
}

#[test]
fn preview_survives_random_garbage() {
    let mut state = 0x2545_F491_4F6C_DD1Du64;
    for len in [1usize, 2, 3, 7, 64, 513, 4096] {
        for _ in 0..200 {
            let bytes: Vec<u8> = (0..len)
                .map(|_| {
                    state ^= state << 13;
                    state ^= state >> 7;
                    state ^= state << 17;
                    // Bias towards command introducers to reach the parsers.
                    match state % 8 {
                        0 => 0x1B,
                        1 => 0x1D,
                        2 => 0x1C,
                        _ => (state >> 8) as u8,
                    }
                })
                .collect();
            let _ = preview(&bytes);
        }
    }
}

#[test]
fn hostile_text_cannot_inject_commands() {
    let bytes = receipt()
        .line("\u{1b}@\u{1d}V\u{0}\u{1b}p\u{0}\u{19}\u{10}\u{9b}evil")
        .build()
        .unwrap();
    // C0/C1 control characters are stripped; only printable text remains after the init.
    let init = Receipt::new(Profile::epson_tm_80()).build().unwrap();
    assert_eq!(&bytes[init.len()..], b"@Vpevil\n");
}
