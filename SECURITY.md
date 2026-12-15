# Security policy

Report suspected vulnerabilities privately through [GitHub Security Advisories](https://github.com/Appforge-Solution/rust-escpos/security/advisories/new) or the [maintainer contact form](https://appforge.hu). Include the crate version, Rust version, enabled features, the printer profile and a minimal reproduction with synthetic data. Keep reports private while a fix is prepared.

Omit customer names, payment data, loyalty numbers and real receipts from reports. Replace them with placeholder text of the same length and script.

## What the crate defends against

- **Command injection through text.** C0/C1 control characters (`ESC`, `GS`, `FS`, `DLE`, `NUL`, …) are stripped from every string passed to text methods, so user-supplied names or notes cannot cut paper, open the drawer or switch printer modes. Only `Receipt::raw` emits caller-provided bytes verbatim.
- **Visual spoofing with bidi controls.** The twelve Unicode bidirectional controls (`U+202A..=U+202E`, `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`) can reorder what a customer reads (`Total 001` displayed as `Total 100`). They are rejected in `text`, `line`, `title`, `center`, `right`, `key_value`, `columns` and `qr` with `Error::ForbiddenCharacter`, in single-byte and UTF-8 mode, so their UTF-8 bytes (`E2 80 AE`, …) are never emitted.
- **Command bytes in QR data.** QR data may contain `\t`, `\n` and `\r`, but any other C0 control, `DEL` or C1 control (`0x80..=0x9F`; per character for UTF-8 data) is rejected with `Error::InvalidQr` before a command is built, so `1B 61 02` or `DLE` sequences can never travel inside a QR payload.
- **Real-time commands hidden in binary data.** Epson-compatible printers execute `DLE EOT` (`10 04`), `DLE ENQ` (`10 05`) and `DLE DC4` (`10 14`) even when those bytes appear inside the parameters of another command: raster image data, QR data, or Code 128 code set C values. `10 14 01 00 01` pulses the cash drawer and `10 05 02` clears the receive buffer. With the default `RealtimeGuard::Safe`:
  - Epson profiles send `GS ( D` (`1D 28 44 05 00 14 01 00 02 00`) right after `ESC @` to disable `DLE DC4` fn 1 (drawer pulse) and fn 2 (power off). It is sent after every `ESC @` the crate emits, so it does not matter whether a given model resets the setting on `ESC @`.
  - `GS v 0` and `ESC *` pixel data: every byte pair that would form a real-time command loses one black dot (the `0x10` byte becomes `0x00`). `GS v 0` band heights that would spell one in `yL yH` (1040 or 1296 rows) are shortened by a row.
  - Code 128: the digit pairs `16 04`, `16 05` and `16 20` are written in code set B instead of code set C.
  - QR data containing `DLE` is already rejected as a control byte (`Error::InvalidQr`); QR commands (Epson `GS ( k` and Star `ESC GS y`) whose length field spells such a sequence are rejected with `Error::RealtimeCommandInPayload`. QR data cannot be altered without changing what the code says.
  - Every generated image, QR and barcode command is checked once more before it is appended; anything left is an error, never a silent print.
  - `contains_realtime_command(&bytes)` is public for callers who build their own byte streams.
- **Decompression bombs and oversized images.** PNG/JPEG headers are inspected before decoding; images beyond 16 384 px per side or 64 megapixels, or whose printed height would exceed 8 192 rows, are rejected with `Error::ImageTooLarge` before any pixel is decoded, and the decoder runs with allocation limits.
- **Malformed barcode and QR payloads.** Lengths, character sets, check digits and the printed width (quiet zones included) are validated before any bytes are emitted, so a bad payload cannot desynchronise the printer's command parser or print a truncated symbol.
- **Layout arithmetic.** Column widths and weights use checked arithmetic; impossible rows are `Error::InvalidLayout`, never a panic or an overflowing line.
- **Hostile byte streams in `preview`.** The decoder bounds-checks every parameter with overflow-free arithmetic, records an image only when its whole pixel payload is present, never panics on truncated or random input, never returns more than `PREVIEW_MAX_BYTES` (1 MiB, `preview_with_limit` for another cap) including its `[TRUNCATED]` marker, scans unterminated or oversized payloads only as far as the limit can show (bounded time and memory), ignores zero-sized image headers, accumulates image heights with saturating 64-bit arithmetic, escapes control characters, ANSI escape sequences and bidi overrides (`\u{1B}`) so previews are safe to print to a terminal or log, and escapes `[`, `]` and `\` in receipt text and payloads so printed text cannot forge a `[CUT]` or `[DRAWER PIN2]` marker.
- **Logging.** `Debug` on `Receipt` and `Bitmap` shows metadata only (profile, byte length, operation count, dimensions), never receipt text or pixels. Error messages name a character by code point only (`U+0061`), including barcode validation errors; QR errors give a byte offset and code point, never payload text.

## Model caveats

- `DLE EOT` and `DLE ENQ` cannot be disabled on any printer, and only Epson profiles send `GS ( D`. On other models the byte-level checks above are the only protection, which is why they run on every profile.
- `RealtimeGuard::Off` disables all of the above. Use it only for printers whose real-time processing is switched off in their memory switches, or for payloads you have verified yourself.
- `Receipt::raw` is never checked. Do not pass untrusted bytes to it. Raw bytes containing `ESC @` may re-enable `DLE DC4` on models that reset `GS ( D` on initialisation.
- Codepage slot numbers, QR command families and limits differ between firmware revisions. The built-in profiles use the values from the manufacturers' command references; verify unusual models against their self-test page.

## Deployment checks

- Treat port 9100 as an unauthenticated control channel: put network printers on an isolated VLAN or behind a firewall that only admits the POS hosts. Anyone who can reach it can print and open the cash drawer.
- Do not expose `Receipt::raw` to untrusted input.
- Grant device-file access (`/dev/usb/lp*`) through the `lp` group rather than running the POS process as root.
- Keep the toolchain and the `image` dependency patched; disable the `image` feature when logos are pre-rendered to raw pixels.
