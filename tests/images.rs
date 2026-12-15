//! Logo pipeline: transparency → white paper → dithering → chunked `GS v 0`.

use appforge_escpos::{Align, Dither, ImageOptions, Profile, Receipt, preview};

const W: u32 = 64;
const H: u32 = 32;

/// RGBA logo: fully transparent *black* background with an opaque black 32×16 square.
fn logo_rgba() -> Vec<u8> {
    let mut px = vec![0u8; (W * H * 4) as usize];
    for y in 8..24 {
        for x in 16..48 {
            px[((y * W + x) * 4 + 3) as usize] = 255;
        }
    }
    px
}

/// Expected `GS v 0` stream for the logo with 8-row chunks, left aligned, 64 dots wide.
fn expected_raster() -> Vec<u8> {
    let mut out = Vec::new();
    for band in 0..4 {
        out.extend_from_slice(&[0x1D, b'v', b'0', 0, 8, 0, 8, 0]);
        for row in band * 8..band * 8 + 8 {
            let ink = (8..24).contains(&row);
            out.extend_from_slice(&[0, 0]);
            out.extend_from_slice(if ink { &[0xFF; 4] } else { &[0; 4] });
            out.extend_from_slice(&[0, 0]);
        }
    }
    out
}

/// Bytes after the profile's initialisation sequence.
fn body<'a>(bytes: &'a [u8], profile: &Profile) -> &'a [u8] {
    let init = Receipt::new(profile.clone()).build().unwrap();
    assert!(bytes.starts_with(&init));
    &bytes[init.len()..]
}

fn profile() -> Profile {
    Profile::epson_tm_58().with_raster_chunk_height(Some(8))
}

#[test]
fn raw_rgba_bitmap_all_dithers_exact() {
    let px = logo_rgba();
    for dither in [
        Dither::FloydSteinberg,
        Dither::Atkinson,
        Dither::Threshold(128),
    ] {
        let bitmap = appforge_escpos::Bitmap::new(W, H, &px).unwrap();
        let bytes = Receipt::new(profile())
            .bitmap_with(
                &bitmap,
                ImageOptions::new().align(Align::Left).dither(dither),
            )
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(
            body(&bytes, &profile()),
            expected_raster().as_slice(),
            "{dither:?}"
        );
        assert_eq!(preview(&bytes), "[IMAGE 64x32]\n");
    }
}

#[test]
fn bitmap_is_centered_and_scaled_to_paper() {
    let px = vec![0u8; 1152 * 100];
    let bytes = Receipt::new(Profile::epson_tm_58())
        .bitmap(1152, 100, &px)
        .unwrap()
        .build()
        .unwrap();
    // 1152 → 384 dots, 100 → 33 rows (rounded), chunks of 256 rows: a single command.
    let b = body(&bytes, &Profile::epson_tm_58());
    assert_eq!(&b[..8], &[0x1D, b'v', b'0', 0, 48, 0, 33, 0]);
    assert_eq!(preview(&bytes), "[IMAGE 384x33]\n");

    let px = vec![0u8; 8 * 4];
    let bytes = Receipt::new(Profile::epson_tm_80())
        .bitmap(8, 4, &px)
        .unwrap()
        .build()
        .unwrap();
    // Centered by white padding to the full 576-dot line: ink at dots 284..292.
    let b = body(&bytes, &Profile::epson_tm_80());
    let row = &b[8..8 + 72];
    assert_eq!(row.iter().position(|&b| b != 0), Some(35));
    assert_eq!((row[35], row[36], row[37]), (0x0F, 0xF0, 0x00));
}

#[test]
fn grey_gradient_dithers_differ_but_stay_proportional() {
    let px: Vec<u8> = (0..256u32 * 64).map(|i| (i % 256) as u8).collect();
    let mut inks = Vec::new();
    for dither in [
        Dither::FloydSteinberg,
        Dither::Atkinson,
        Dither::Threshold(128),
    ] {
        let bitmap = appforge_escpos::Bitmap::new(256, 64, &px).unwrap();
        let bytes = Receipt::new(Profile::epson_tm_80().with_raster_chunk_height(None))
            .bitmap_with(
                &bitmap,
                ImageOptions::new().align(Align::Left).dither(dither),
            )
            .unwrap()
            .build()
            .unwrap();
        let b = body(&bytes, &Profile::epson_tm_80());
        let ink: u32 = b[8..].iter().map(|b| b.count_ones()).sum();
        inks.push(ink);
    }
    let half = 256 * 64 / 2;
    assert!(inks[0].abs_diff(half) < half / 20, "{inks:?}");
    assert!(inks[2].abs_diff(half) < half / 20, "{inks:?}");
    // Atkinson discards a quarter of the error, so mid-tones print lighter.
    assert!(inks[1] < inks[0], "{inks:?}");
}

#[cfg(feature = "image")]
mod decoded {
    use super::*;
    use appforge_escpos::Error;
    use appforge_escpos::image::{
        DynamicImage, ImageFormat, Luma, Rgba, RgbaImage, codecs::jpeg::JpegEncoder,
    };
    use std::io::Cursor;

    fn png_logo() -> Vec<u8> {
        let img = RgbaImage::from_raw(W, H, logo_rgba()).unwrap();
        let mut out = Cursor::new(Vec::new());
        img.write_to(&mut out, ImageFormat::Png).unwrap();
        out.into_inner()
    }

    #[test]
    fn transparent_png_composites_on_white() {
        let png = png_logo();
        for dither in [
            Dither::FloydSteinberg,
            Dither::Atkinson,
            Dither::Threshold(128),
        ] {
            let bytes = Receipt::new(profile())
                .image_bytes_with(&png, ImageOptions::new().align(Align::Left).dither(dither))
                .unwrap()
                .build()
                .unwrap();
            assert_eq!(
                body(&bytes, &profile()),
                expected_raster().as_slice(),
                "{dither:?}"
            );
        }
    }

    #[test]
    fn png_file_and_dynamic_image() {
        let path = std::env::temp_dir().join(format!("appforge-escpos-{}.png", std::process::id()));
        std::fs::write(&path, png_logo()).unwrap();
        let from_file = Receipt::new(profile())
            .image_file_with(&path, ImageOptions::new().align(Align::Left))
            .unwrap()
            .build()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        assert_eq!(body(&from_file, &profile()), expected_raster().as_slice());

        let mut grey = DynamicImage::new_luma8(W, H);
        if let DynamicImage::ImageLuma8(buf) = &mut grey {
            for p in buf.pixels_mut() {
                *p = Luma([255]);
            }
        }
        let bytes = Receipt::new(profile().with_raster_chunk_height(None))
            .dynamic_image(&grey)
            .unwrap()
            .build()
            .unwrap();
        // Blank white image centered on 384 dots: one command, all-zero raster.
        let b = body(&bytes, &profile());
        assert_eq!(&b[..8], &[0x1D, b'v', b'0', 0, 48, 0, 32, 0]);
        assert!(b[8..].iter().all(|&b| b == 0));
        assert_eq!(preview(&bytes), "[IMAGE 384x32]\n");

        let missing = Receipt::new(profile()).image_file("/nonexistent/logo.png");
        assert!(matches!(missing, Err(Error::Io(_))));
    }

    #[test]
    fn jpeg_is_scaled_to_paper_width() {
        let img = RgbaImage::from_fn(800, 400, |x, _| {
            let v = (x * 255 / 799) as u8;
            Rgba([v, v, v, 255])
        });
        let rgb = DynamicImage::ImageRgba8(img).to_rgb8();
        let mut jpeg = Vec::new();
        JpegEncoder::new_with_quality(&mut jpeg, 90)
            .encode_image(&rgb)
            .unwrap();
        let bytes = Receipt::new(Profile::epson_tm_58())
            .image_bytes(&jpeg)
            .unwrap()
            .build()
            .unwrap();
        assert_eq!(preview(&bytes), "[IMAGE 384x192]\n");
    }

    #[test]
    fn spec_quickstart_chain_compiles_and_previews() {
        let path =
            std::env::temp_dir().join(format!("appforge-escpos-logo-{}.png", std::process::id()));
        std::fs::write(&path, png_logo()).unwrap();
        let receipt = Receipt::new(Profile::epson_tm_80())
            .image_file(&path)
            .unwrap()
            .title("Bistro Alpha")
            .center("1054 Budapest, Example u. 1.")
            .rule()
            .key_value("Espresso", "990 Ft")
            .key_value("Kürtőskalács (fahéjas)", "1 850 Ft")
            .rule()
            .bold(true)
            .key_value("ÖSSZESEN", "2 840 Ft")
            .bold(false)
            .qr("https://example.org/receipt/42")
            .unwrap()
            .feed(3)
            .cut()
            .build()
            .unwrap();
        std::fs::remove_file(&path).unwrap();
        let expected = "\
[IMAGE 576x32]
            Bistro Alpha
          1054 Budapest, Example u. 1.
------------------------------------------------
Espresso                                  990 Ft
Kürtőskalács (fahéjas)                  1 850 Ft
------------------------------------------------
ÖSSZESEN                                2 840 Ft
[QR: https://example.org/receipt/42]



[CUT]
";
        assert_eq!(preview(&receipt), expected);
    }
}
