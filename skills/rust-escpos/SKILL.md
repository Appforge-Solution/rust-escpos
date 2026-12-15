---
name: rust-escpos
description: Build, debug or extend ESC/POS thermal receipt printing in Rust with the appforge-escpos crate (library appforge_escpos, repository Appforge-Solution/rust-escpos) - multi-language text with automatic codepage switching, logos, QR codes, barcodes, cash drawer, TCP/USB transports and byte-level preview tests.
---

# Print ESC/POS receipts in Rust

Use the [package README](https://github.com/Appforge-Solution/rust-escpos/blob/main/README.md) for the profile table, codepage matrix and full examples.

## Setup

- `cargo add appforge-escpos`. Keep the default `image` feature when printing PNG/JPEG logos. Use `--no-default-features` for a dependency-free build and pass raw pixels to `bitmap(width, height, &pixels)`.
- Pick the model profile: `Profile::epson_tm_t20()` (TM-T20/TM-m30, 48 columns), `epson_tm_t88()` (TM-T88V/VI, 180 dpi, 42 columns), `epson_tm_t88vii()` (adds UTF-8), `star_escpos_80()`, `star_tsp650ii()` (QR via `GS ( k`), `star_tsp700ii()` (QR via `ESC GS y`), `bixolon_srp350()`, `xprinter_80()`, `rongta_80()` (Rongta numbers its codepages differently from Xprinter: CP866 is 7, WPC1253 is 17), `sunmi_80()` (desktop) / `sunmi_58()` (handheld: no cutter, no drawer) or `generic_80()`. Using a 203-dpi profile on a TM-T88 makes every line too wide. For an unknown printer, print its self-test page and fix codepage numbers with `.with_codepage(CodePage::Wpc1250, n)` (evicts the slot's old table; `try_with_codepage` errors instead) or remove missing ones with `.without_codepage(...)`.
- Capabilities are explicit: `with_utf8_mode(Utf8Mode::SunmiFsC)`, `with_qr_command_family(QrCommandFamily::StarEscGsY)`, `with_buzzer(..)`, `with_cutter(..)`, `with_drawer(..)`, `with_band_feed_units(n)`, `with_barcode_wide_dots([..])`, `with_max_qr_module_size(n)`. Generic Star ESC/POS profiles return `Error::UnsupportedFeature` for QR until a family is chosen. Epson TM-T20/TM-T88 profiles cut partially only; opt a full-cut unit in with `.with_cutter(Cutter::FullAndPartial)`.
- Connect with `Printer::connect_tcp("host:9100", profile)`, `Printer::open_device("/dev/usb/lp0", profile)` or `Printer::new(writer, profile)`.

## Building receipts

- Chain `Receipt::new(profile)` methods and finish with `.build()?` or pass the receipt to `printer.print(&receipt)?`. QR, barcode and image methods return `Result` and need `?` inside the chain.
- Pass normal UTF-8 text. Never hand-encode codepages or insert `ESC t`; the encoder switches tables per character run. Choose `.fallback(FallbackPolicy::Error)` when a missing glyph must stop printing (for example fiscal text), otherwise keep `Transliterate`.
- Use `key_value(label, price)` and `columns(&[Column::left(..), Column::right(..).width(n)])` for item lines instead of manual padding; widths follow the current font and `size`. A row that cannot fit (fixed widths plus gaps wider than the line, zero widths) fails `build()` with `Error::InvalidLayout`.
- `align()` applies from the next line; use `center(..)` / `right(..)` for one-off lines.
- Logos: `image_file("logo.png")?` centers and dithers automatically. For small-buffer printers lower `.with_raster_chunk_height(Some(16))`; for printers without `GS v 0` use `ImageOptions::new().mode(ImageMode::EscStar)`.
- QR codes and barcodes must fit the paper with their quiet zones; leave the module size on automatic, or handle `Error::SymbolTooWide` when you set one.
- End with `.feed(3).cut()`. Open the drawer with `.open_cash_drawer(DrawerPin::Pin2)`; on a profile without a drawer port `build()` fails with `Error::UnsupportedFeature`.
- Unicode bidirectional controls (`U+202E` and friends) in any text or QR data are rejected with `Error::ForbiddenCharacter`; strip them from user input or surface the error. QR data may contain `\t \n \r` but no other control bytes (`Error::InvalidQr`).

## Testing and troubleshooting

- Assert on `preview(&bytes)` (or `preview_with(&bytes, &profile)`) instead of printing: it shows aligned text plus `[IMAGE WxH]`, `[QR: ...]`, `[BARCODE ...]` and `[CUT]` markers. Literal `[`, `]` and `\` in receipt text appear escaped (`.line("[CUT]")` previews as `\[CUT\]`).
- Wrong accented characters on paper mean the profile's `ESC t` number differs from the unit's table: compare with the self-test page and override it.
- Garbage after a Chinese-market printer resets means it is in double-byte mode: use `xprinter_*`/`generic_*` profiles (they send `FS .`) or `.with_cancel_kanji(true)`.
- Never forward untrusted bytes through `raw`. Text methods already strip control characters, and with the default `RealtimeGuard::Safe` image, QR and barcode bytes can never contain the real-time commands `10 04`, `10 05`, `10 14` (drawer pulse, buffer clear). Keep it on; `Error::RealtimeCommandInPayload` means a QR length field would spell such bytes (change the payload length by one byte), and `Error::InvalidQr` means the data itself contains control bytes.
- Log receipts with `{:?}`: `Debug` is redacted to metadata.

Run `cargo test --all-features && cargo test --no-default-features` after changes.
