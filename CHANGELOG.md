# Changelog

All notable changes to this crate are documented here. The format follows [Keep a Changelog](https://keepachangelog.com/en/1.1.0/) and the crate adheres to [Semantic Versioning](https://semver.org/).

## [0.1.0] - 2026-12-15

### Security

- Real-time command protection (`RealtimeGuard::Safe`, default): Epson profiles send `GS ( D` to disable `DLE DC4` fn 1/2 after `ESC @`; image data that would spell `DLE EOT` / `DLE ENQ` / `DLE DC4` loses one dot per hazard; Code 128 routes the digit pairs `16 04`, `16 05`, `16 20` through code set B; QR commands whose length field spells such a sequence are rejected with `Error::RealtimeCommandInPayload`. New `contains_realtime_command` helper.
- QR data rejects C0 controls other than `\t` `\n` `\r`, `DEL`, C1 controls (`0x80..=0x9F`, checked per character for UTF-8 data) with `Error::InvalidQr`, so embedded `1B 61 02` or `DLE` bytes never reach a QR command.
- Unicode bidirectional controls (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`) are rejected in every text method and in QR data with the new `Error::ForbiddenCharacter`, in single-byte and UTF-8 mode alike.
- `preview` never returns more than its limit, `[TRUNCATED]` marker included (a limit shorter than the marker gets a prefix of it), and bounds work and memory by the limit: an unterminated function-A barcode or a long QR payload is scanned only as far as the output can show. It escapes control characters and ANSI/bidi sequences, escapes `[`, `]` and `\` in printed text and payloads (`\[CUT\]`) so receipt text cannot forge a marker, ignores zero-sized raster and `ESC *` headers, accumulates merged image heights in saturating `u64`, and records images only when the whole pixel payload is present (overflow-free on 32-bit targets).
- Barcode validation errors name characters by code point (`U+0061`), never as literals.
- `Debug` for `Receipt` and `Bitmap` is redacted to metadata.

### Changed (hardware accuracy)

- Epson profiles split by model: `epson_tm_t20()` / `epson_tm_t20_58()` (203 dpi, 576/384 dots; `epson_tm_80()` / `epson_tm_58()` are aliases) and `epson_tm_t88()` / `epson_tm_t88_58()` (180 dpi, 512/360 dots, 42/56 and 30/40 columns). UTF-8 via `FS ( C` only on `epson_tm_t88vii()`.
- Star: `star_escpos_80()` / `star_escpos_58()` keep only the verified ESC/POS slots (CP437 0, CP850 2, WPC1252 16, CP866 17, CP852 18, CP858 19) and report QR as `Error::UnsupportedFeature`; `star_tsp650ii()` prints QR through `GS ( k` and `star_tsp700ii()` through Star `ESC GS y` (Star ESC/POS Rev 2.52 pp. 332, 337: each model supports only that family). Explicit `QrCommandFamily`.
- Rongta: new `rongta_80()` / `rongta_58()` with Rongta RP326/RP332 slots (CP437 0, CP850 2, CP866 7, WPC1252 16, WPC1253 17, CP852 18, CP858 19, CP737 24, WPC1254 25, CP857 29, ISO8859-2 36); the Xprinter profiles no longer claim Rongta compatibility. New `CodePage::Iso8859_2`.
- Cutters: Epson TM-T20 and TM-T88 profiles are `Cutter::PartialOnly` (TM-T20II TRG p. 21, TM-T88V/VI/VII TRG p. 111; opt a full-cut variant in with `with_cutter(Cutter::FullAndPartial)`), `sunmi_80()` is partial-only, `sunmi_58()` (handheld) has `Cutter::None` and no drawer port.
- `Profile::with_drawer` / `supports_drawer`: `open_cash_drawer` on a profile without a drawer port emits nothing and fails `build()` with `Error::UnsupportedFeature`.
- Code 39 / ITF width checks use the profile's `GS w` wide-bar table (`with_barcode_wide_dots`, `barcode_wide_dots`): Epson/Bixolon `5, 8, 10, 13, 16`, Star `6, 9, 12, 15, 18` dots for widths 2..=6.
- Bixolon SRP-350II/III (`bixolon_srp350()`, alias `bixolon_80()`): 180 dpi geometry, full codepage table (WPC1250 47, WPC1251 28, WPC1253 24, WPC1254 25, WPC1257 26, CP737 29, CP857 37), QR module size ≤ 7, raster bands ≤ 4095 rows, no `ESC B` buzzer.
- `ESC *` images feed one 24-dot band per strip with `ESC 3 n`, `n = Profile::band_feed_units()` (`with_band_feed_units`): 24 on 203-dpi 1:1 printers, 48 on TM-T88 and SRP-350, 43 on Star (1/360" `GS P` default), and restore the spacing with `ESC 2`.
- `Utf8Mode::{None, EpsonFsParenC, SunmiFsC}`; Sunmi uses `FS & FS C FF`. UTF-8 is no longer a `CodePage` entry in the profile table.
- `with_codepage` evicts a codepage already assigned to the same `ESC t` slot; `try_with_codepage` returns an error instead.
- Explicit `Buzzer`, `Cutter`, `max_qr_module_size` and `max_raster_height` capabilities; Xprinter profiles are partial-cut only.
- Every receipt sends `ESC R 0` after `ESC @`.
- QR codes and 1D barcodes are checked against the printable width including quiet zones (`Error::SymbolTooWide`); default QR module size and barcode module width shrink to fit.
- `Error::Unencodable` is now `Error::UnmappableCharacter`.

### Fixed

- Column layout never panics or overflows: empty rows, zero or `usize::MAX` widths/weights and oversubscribed fixed widths return `Error::InvalidLayout`; proportional columns reserve one column each before sharing, so weights `1:100` fill exactly the line.
- Fallbacks (`€ → EUR`, `ß → ss`) are resolved before cells are measured and wrapped.
- Greek and Cyrillic words without a matching table are romanised as a whole.
- Hard wrapping keeps combining marks and joiners with their base character; under `FallbackPolicy::Error` an uncomposable combining mark is an error.
- `align()` mid-line no longer desynchronises the tracked alignment; `ESC a` is sent at the next line start, including a line that starts after a `\n` inside `text()`.
- `U+200B`, `U+FEFF` and `U+00AD` are removed before script runs are detected, so `Ελλάδ\u{200B}α` romanises as `Ellada`.
- A zero-width-joiner sequence wider than the line or cell is broken at its joiners instead of overflowing.
- Control-only `text()` no longer opens a line; `line()` after `text()` wraps against the remaining room.
- `key_value` with an embedded newline keeps the value flush right.
- Preview counts East Asian wide characters as two columns.
- Code 39 accepts a matching `*…*` start/stop pair.
- Image height limit is checked from header dimensions before decoding.
- Rustdoc builds without warnings under `--no-default-features`.
- Packaged `NOTICE` with the Unicode License V3 for the derived mapping tables; license expression `MIT AND Unicode-3.0`.

### Added

- `Receipt` fluent builder: text, lines, titles, alignment, bold, underline, inverse, size `1..=8`, fonts A/B, rules, `key_value` and multi-column rows that wrap to the exact column width.
- Automatic codepage selection with mid-line switching across CP437, CP850, CP858, CP852, CP866, CP737, CP857, WPC1250, WPC1251, WPC1252, WPC1253, WPC1254, WPC1257 and UTF-8 mode; NFD composition; `FallbackPolicy::{Transliterate, Replace, Error}`.
- Printer profiles for Epson TM, Star (ESC/POS emulation), Bixolon, Xprinter, Rongta, Sunmi and generic 58/80 mm printers, with builder overrides.
- Raster images: alpha compositing over white, area-average downscaling, Floyd–Steinberg, Atkinson and threshold dithering, chunked `GS v 0` and `ESC *` output. Raw `bitmap` input works without dependencies; PNG/JPEG decoding behind the default `image` feature.
- Native QR codes (`GS ( k` model 2) and `GS k` barcodes: Code 128 (code sets B/C), EAN-13, EAN-8, UPC-A, Code 39 and ITF with payload validation.
- `Printer` transports for TCP (timeouts, `TCP_NODELAY`), device files and any `io::Write`.
- `preview` decoder that turns ESC/POS bytes back into text with `[IMAGE]`, `[QR]`, `[BARCODE]` and `[CUT]` markers.
