# appforge-escpos

[![CI](https://github.com/Appforge-Solution/rust-escpos/actions/workflows/ci.yml/badge.svg)](https://github.com/Appforge-Solution/rust-escpos/actions/workflows/ci.yml)
[![crates.io](https://img.shields.io/crates/v/appforge-escpos.svg)](https://crates.io/crates/appforge-escpos)
[![docs.rs](https://docs.rs/appforge-escpos/badge.svg)](https://docs.rs/appforge-escpos)
[![License: MIT](https://img.shields.io/badge/license-MIT-blue.svg)](LICENSE)

ESC/POS receipt printing for Rust that handles accented text, logos and QR codes for you. Pass ordinary UTF-8 strings and the crate picks the printer codepage. Pass a PNG and it gets dithered and chunked to fit the printer's buffer. Image, QR and barcode bytes are checked so they can never trigger the printer's real-time commands (such as a cash drawer pulse). The core has **zero dependencies**.

## Quickstart

```rust
use appforge_escpos::{Printer, Profile, Receipt};

let mut printer = Printer::connect_tcp("192.168.1.50:9100", Profile::epson_tm_80())?;
let receipt = Receipt::new(Profile::epson_tm_80()).title("Bistro Alpha").key_value("Espresso", "990 Ft").cut();
printer.print(&receipt)?;
```

```sh
cargo add appforge-escpos                           # with PNG/JPEG logo support
cargo add appforge-escpos --no-default-features     # zero-dependency core
```

## A full receipt

```rust
use appforge_escpos::{Column, Printer, Profile, Receipt, Symbology};

let profile = Profile::epson_tm_80();
let mut printer = Printer::connect_tcp("192.168.1.50:9100", profile.clone())?;

let receipt = Receipt::new(profile)
    .image_file("logo.png")?                 // transparent PNG → white paper, dithered, 576 dots
    .title("Bistro Alpha")
    .center("1054 Budapest, Example u. 1.")
    .rule()
    .columns(&[Column::left("Tétel"), Column::right("Db").width(3), Column::right("Összeg").width(10)])
    .columns(&[Column::left("Kürtőskalács (fahéjas)"), Column::right("1").width(3), Column::right("1 850 Ft").width(10)])
    .key_value("Espresso", "990 Ft")
    .key_value("Größe Straße Brezel", "2,50 €")   // German + euro: switches codepage mid-line
    .key_value("Zażółć gęślą jaźń", "9 zł")      // Polish
    .rule()
    .bold(true).key_value("ÖSSZESEN", "2 840 Ft").bold(false)
    .qr("https://example.org/receipt/42")?
    .barcode("5901234123457", Symbology::Ean13)?
    .feed(3)
    .cut()
    .build()?;

printer.write_all(&receipt)?;
```

No printer at hand? [`preview`](https://docs.rs/appforge-escpos/latest/appforge_escpos/fn.preview.html) decodes the bytes back to text, which makes snapshot tests easy:

```text
[IMAGE 576x96]
            Bistro Alpha
          1054 Budapest, Example u. 1.
------------------------------------------------
Tétel                              Db     Összeg
Kürtőskalács (fahéjas)              1   1 850 Ft
Espresso                                  990 Ft
Größe Straße Brezel                       2,50 €
Zażółć gęślą jaźń                           9 zł
------------------------------------------------
ÖSSZESEN                                2 840 Ft
[QR: https://example.org/receipt/42]
[BARCODE EAN13: 5901234123457]



[CUT]
```

Run `cargo run --example preview` to see the same output for a 58 mm printer.

## Accented text without codepage tables

Each profile lists the codepages the printer has and their `ESC t` numbers. For each run of non-ASCII characters the encoder picks the table that covers the longest stretch, and it sends `ESC t n` only when the table has to change. A Hungarian line with a euro sign goes out as a single WPC1250 run on an Epson. On a printer without WPC1250 it goes out as CP852 followed by CP858 for the `€`.

When no table has a character, the `FallbackPolicy` decides what prints:

| Policy | `Știință` on CP852 | `€` on CP437 | `Привет` on CP437 |
| --- | --- | --- | --- |
| `Transliterate` (default) | `Ştiinţă` (cedilla forms) | `EUR` | `Privet` |
| `Replace('?')` | `?tiin?ă` | `?` | `??????` |
| `Error` | `Err(Error::UnmappableCharacter('Ș'))` | error | error |

Transliteration also maps `ő → ö` and `ű → ü` (the usual typewriter convention), `„ ” → "`, `— → -`, `ł → l` and `ß → ss`. A Greek or Cyrillic word that no table prints completely is romanised as a whole (`Ελλάδα Αθήνα → Ellada Athina`), never half native and half Latin. Fallbacks are applied before text is measured and wrapped, so `EUR` lines up and never overflows a narrow column. Decomposed input (`e` + U+0301, as produced by macOS file names) is recomposed first; an accent that cannot be composed stays attached to its letter when a line wraps, and under `FallbackPolicy::Error` it is reported instead of silently dropped.

### Codepage matrix

`ESC t` numbers in the built-in profiles. Use `.with_codepage(CodePage::Wpc1250, n)` when your unit's self-test page lists different numbers. A slot holds one table, so `with_codepage` evicts whatever the profile had under `n`; `try_with_codepage` returns an error instead.

| Codepage | Languages | Epson | Star (ESC/POS) | Bixolon SRP-350 | Xprinter, generic | Rongta | Sunmi |
| --- | --- | --- | --- | --- | --- | --- | --- |
| CP437 | English, box drawing | 0 | 0 | 0 | 0 | 0 | 0 |
| CP850 | Western Europe | 2 | 2 | 2 | 2 | 2 | 2 |
| CP858 | Western Europe + `€` at 0xD5 | 19 | 19 | 19 | 19 | 19 | 19 |
| CP852 | Hungarian, Polish, Czech, Slovak, Croatian, Romanian | 18 | 18 | 18 | 18 | 18 | 18 |
| ISO8859-2 | Central Europe (Latin-2) | | | | | 36 | |
| WPC1250 | Central Europe + `€` | 45 | | 47 | | | |
| WPC1252 | Western Europe + `€`, `Œ` | 16 | 16 | 16 | 16 | 16 | 16 |
| CP866 | Russian | 17 | 17 | 17 | 17 | 7 | 17 |
| WPC1251 | Russian, Ukrainian, Bulgarian, Serbian | 46 | | 28 | | | |
| CP737 | Greek | 14 | | 29 | | 24 | 14 |
| WPC1253 | Greek | 47 | | 24 | | 17 | |
| CP857 | Turkish | 13 | | 37 | | 29 | 13 |
| WPC1254 | Turkish | 48 | | 25 | | 25 | |
| WPC1257 | Lithuanian, Latvian, Estonian | 51 | | 26 | | | |
| UTF-8 | Anything | `FS ( C` on TM-T88VII | | | | | `FS & FS C FF`, opt-in |

Rongta (RP326 / RP332) numbers its tables differently from Xprinter: slot 17 is WPC1253 (Greek) and CP866 is slot 7, so use `Profile::rongta_80()` / `rongta_58()` rather than an Xprinter profile there.

UTF-8 is enabled per profile with `Utf8Mode`: `Profile::epson_tm_t88vii()` has `Utf8Mode::EpsonFsParenC` built in (TM-T88V/VI do not support it), and Sunmi devices take `.with_utf8_mode(Utf8Mode::SunmiFsC)`.

The tables are generated from the Unicode Consortium vendor mappings: `ő` is 0x8B in CP852 and 0xF5 in WPC1250, and `€` is 0xD5 in CP858 and 0x80 in WPC1250 and WPC1252.

## Printer profiles

| Constructor | Paper | Columns (A/B) | Dots | Notes |
| --- | --- | --- | --- | --- |
| `Profile::epson_tm_t20()` / `epson_tm_t20_58()` (aliases `epson_tm_80()` / `epson_tm_58()`) | 80 / 58 mm, 203 dpi | 48 / 64, 32 / 42 | 576 / 384 | TM-T20, TM-m30 class. Full Epson `ESC t` table, `GS ( D` real-time guard, partial cut only (TM-T20II TRG p. 21) |
| `Profile::epson_tm_t88()` / `epson_tm_t88_58()` | 80 / 58 mm, 180 dpi | 42 / 56, 30 / 40 | 512 / 360 | TM-T88V/VI/VII. Vertical motion unit 1/360", partial cut only (TRG p. 111) |
| `Profile::epson_tm_t88vii()` | 80 mm, 180 dpi | 42 / 56 | 512 | As TM-T88, plus UTF-8 via `FS ( C` |
| `Profile::star_escpos_80()` / `star_escpos_58()` | 80 / 58 mm, 203 dpi | 48 / 64, 32 / 42 | 576 / 384 | Star in ESC/POS emulation. Verified slots only; QR returns `Error::UnsupportedFeature` until you pick a `QrCommandFamily` |
| `Profile::star_tsp650ii()` | 80 mm, 203 dpi | 48 / 64 | 576 | QR through `GS ( k` (the TSP650II has no `ESC GS y`), module size up to 8 |
| `Profile::star_tsp700ii()` | 80 mm, 203 dpi | 48 / 64 | 576 | QR through Star `ESC GS y` (the TSP700II has no `GS ( k`), module size up to 8 |
| `Profile::bixolon_srp350()` (alias `bixolon_80()`) / `bixolon_58()` | 80 mm 180 dpi / 58 mm 203 dpi | 42 / 56, 32 / 42 | 512 / 384 | Full Bixolon table, QR module ≤ 7, raster bands ≤ 4095 rows, no buzzer command |
| `Profile::xprinter_80()` / `xprinter_58()` | 80 / 58 mm, 203 dpi | 48 / 64, 32 / 42 | 576 / 384 | Xprinter and unbranded units. `FS .`, 24-row raster chunks, `ESC B` buzzer, partial cut only |
| `Profile::rongta_80()` / `rongta_58()` | 80 / 58 mm, 203 dpi | 48 / 64, 32 / 42 | 576 / 384 | Rongta RP326 / RP332. Rongta `ESC t` numbering, `FS .`, 24-row raster chunks, `ESC B` buzzer, partial cut only |
| `Profile::sunmi_80()` | 80 mm, 203 dpi | 48 / 64 | 576 | Sunmi desktop (T2, K2). `FS .`, 128-row raster chunks, partial cut only |
| `Profile::sunmi_58()` | 58 mm, 203 dpi | 32 / 42 | 384 | Sunmi handheld (V2, P2). No cutter, no cash drawer (`open_cash_drawer` fails `build()` with `Error::UnsupportedFeature`) |
| `Profile::generic_80()` / `generic_58()` | 80 / 58 mm, 203 dpi | 48 / 64, 32 / 42 | 576 / 384 | Conservative defaults for unknown printers |

Every receipt starts with `ESC @` and `ESC R 0` (US base character set), then `FS .` on profiles that leave Chinese mode and `GS ( D` on Epson. Model capabilities are explicit and overridable: `with_buzzer(Buzzer::EscB)`, `with_cutter(Cutter::FullAndPartial)` (for a full-cut Epson variant), `with_drawer(bool)`, `with_band_feed_units(n)`, `with_barcode_wide_dots([..])`, `with_qr_command_family(...)`, `with_max_qr_module_size(n)`, `with_max_raster_height(n)`, `with_resolution(Resolution::Dpi180)`, `with_utf8_mode(...)`.

```rust
use appforge_escpos::{CodePage, Dither, Profile};

let profile = Profile::xprinter_80()
    .with_paper_width_mm(58)
    .with_codepage(CodePage::Wpc1250, 30)
    .with_raster_chunk_height(Some(16))
    .with_dither(Dither::Atkinson);
```

## Logos and images

- `image_file(path)`, `image_bytes(&[u8])` and `dynamic_image(&DynamicImage)` need the default `image` feature, which pulls in only the PNG and JPEG decoders.
- `bitmap(width, height, &pixels)` always works without dependencies. It accepts luma, luma+alpha, RGB or RGBA buffers.
- Transparent pixels are composited onto white paper. Images are downscaled with area averaging to the paper width (never upscaled) and centered by padding with white, which works on every model.
- Dithering is `Dither::FloydSteinberg` (default, best for photos), `Dither::Atkinson` (crisper logos) or `Dither::Threshold(n)` (line art).
- Output is `GS v 0` split into `raster_chunk_height` row bands (never taller than the model's `max_raster_height`), so printers with small buffers don't drop data. `ImageMode::EscStar` emits legacy `ESC *` 24-dot columns, with `ESC 3` feeding exactly one 24-dot band in the model's motion units (`band_feed_units`: `ESC 3 24` on 203-dpi 1:1 printers, `ESC 3 48` on TM-T88 and SRP-350, `ESC 3 43` on Star, whose `GS P` default unit is 1/360") and `ESC 2` afterwards.
- Images over 16 384 px per side or 64 megapixels, and images whose printed height would exceed 8 192 rows, are rejected from the header dimensions before any pixel is decoded.
- Pixel bytes that would spell a printer real-time command (`10 04`, `10 05`, `10 14`) lose one dot each, so a logo can never pulse the cash drawer.

```rust
use appforge_escpos::{Align, Dither, ImageMode, ImageOptions, Profile, Receipt};

let receipt = Receipt::new(Profile::epson_tm_58())
    .image_file_with("logo.png", ImageOptions::new().max_width_dots(256).dither(Dither::Threshold(140)).align(Align::Left))?
    .bitmap(2, 1, &[0, 255])?;  // zero-dependency raw pixels
```

## QR codes and barcodes

```rust
use appforge_escpos::{BarcodeOptions, HriPosition, QrErrorCorrection, QrOptions, Symbology};

let r = receipt
    .qr_with("https://example.org/r/42", QrOptions::new().module_size(8).error_correction(QrErrorCorrection::High))?
    .barcode("INV-2026-0042", Symbology::Code128)?
    .barcode_with("96385074", Symbology::Ean8, BarcodeOptions::new().height(60).hri(HriPosition::None))?;
```

QR codes use the printer's native model 2 encoder: Epson `GS ( k` (functions 165, 167, 169, 180 and 181) or Star `ESC GS y`, as the profile says. QR data may contain `\t`, `\n` and `\r` but no other control character (C0, `DEL`, C1) and no bidirectional control (`Error::InvalidQr` / `Error::ForbiddenCharacter`), so a payload can never carry `ESC a 2` or `U+202E`. The payload is checked against the capacity for the chosen error-correction level, and the symbol, with its 4-module quiet zones, must fit the paper: the default module size is 6 or the largest that fits, and an explicit size that is too wide returns `Error::SymbolTooWide`. Barcodes use `GS k` function B and get the same width check (module width 3, or 2 when 3 does not fit), with the vendor's `GS w` wide-bar widths for Code 39 and ITF (Epson/Bixolon `5, 8, 10, 13, 16` dots for widths 2..=6, Star `6, 9, 12, 15, 18`). Code 128 picks code set C for even-length digit strings of at least 4 digits and code set B for everything else, escapes `{`, and writes the digit pairs `16 04`, `16 05` and `16 20` in code set B because their code set C bytes are real-time commands. EAN-13, EAN-8 and UPC-A check digits are verified when you include them. Code 39 accepts an optional `*…*` start/stop pair; Code 39 and ITF character sets are enforced.

## Sending to the printer

| Transport | Constructor |
| --- | --- |
| Network (port 9100) | `Printer::connect_tcp(addr, profile)` or `connect_tcp_timeout(addr, Duration, profile)`. Sets read/write timeouts and `TCP_NODELAY` |
| USB / parallel device file | `Printer::open_device("/dev/usb/lp0", profile)` |
| Anything else | `Printer::new(writer, profile)` for any `std::io::Write` (serial ports, Bluetooth sockets, `Vec<u8>`) |

`printer.print(&receipt)` builds and sends the receipt. `printer.write_all(&bytes)` sends bytes you already have. Other commands: `open_cash_drawer(DrawerPin::Pin2)` (a `build()` error on profiles without a drawer port), `beep()` (on profiles with a buzzer command), `cut_full()` (a partial cut on partial-only cutters) and `raw(&[u8])` (sent verbatim, not checked).

Layout problems are typed errors from `build()`: a `columns` row with no cells, a zero width or weight, or fixed widths plus gaps wider than the line returns `Error::InvalidLayout` instead of overflowing or panicking. `align()` takes effect at the start of the next line (also a line that starts inside `text("…\n…")`), because printers ignore `ESC a` mid-line. Unicode bidirectional controls (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`) in any text method fail `build()` with `Error::ForbiddenCharacter`, in UTF-8 mode too. `Debug` on `Receipt` and `Bitmap` shows only metadata (profile, byte length, operation count), never receipt text or pixels.

## Development

```sh
cargo fmt --check
cargo clippy --all-targets --all-features -- -D warnings
cargo clippy --all-targets --no-default-features -- -D warnings
cargo test --all-features
cargo test --no-default-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --all-features
RUSTDOCFLAGS="-D warnings" cargo doc --no-deps --no-default-features
cargo tree --no-default-features   # prints only appforge-escpos
```

The tests run without hardware. They check the ESC/POS bytes exactly, round-trip text in more than a dozen languages through `preview`, run a transparent PNG through each dithering mode down to the `GS v 0` bytes, print to a loopback TCP listener, feed the decoder hostile input, and check that no image, QR or barcode can carry a real-time command. See [security](SECURITY.md), [the changelog](CHANGELOG.md), [API notes for agents](llms.txt) and the [integration skill](skills/rust-escpos/SKILL.md).

```sh
npx skills add Appforge-Solution/rust-escpos
```

## License

MIT. The codepage and composition tables are derived from Unicode Consortium data under the Unicode License V3; see [NOTICE](NOTICE).

<sub>Maintained by [AppForge Solution Kft.](https://appforge.hu) — custom enterprise ERP, retail POS, and production AI engineering in Budapest & the EU.</sub>
