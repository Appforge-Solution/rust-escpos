//! Virtual printer: decodes an ESC/POS byte stream back into readable text.
//!
//! Text is decoded with the codepage selected by `ESC t` (or UTF-8 after `FS ( C`), laid out
//! with the current alignment, and graphics/devices become markers such as
//! `[IMAGE 576x120]`, `[QR: https://…]`, `[BARCODE EAN13: 5901234123457]` and `[CUT]`.
//! Use it for snapshot tests without hardware.
//!
//! The decoder is safe on hostile input: it never panics, never reads past the slice, only
//! records an image when its whole non-empty pixel payload is present, escapes control
//! characters (including ANSI escape sequences and bidi overrides) as `\u{1B}`, escapes `[`,
//! `]` and `\` in printed text and payloads (`\[CUT\]`) so receipt content can never forge a
//! marker, and never returns more than [`PREVIEW_MAX_BYTES`] (or the explicit limit), the
//! `[TRUNCATED]` marker included.

use std::fmt::Write as _;

use crate::barcode::{Symbology, describe_payload};
use crate::codepages::CodePage;
use crate::encoding::{is_bidi_control, is_wide, is_zero_width};
use crate::profile::Profile;

/// Default upper bound on the text [`preview`] and [`preview_with`] return.
pub const PREVIEW_MAX_BYTES: usize = 1 << 20;

/// Appended when the output limit is reached (shortened itself for tiny limits).
const TRUNCATED: &str = "[TRUNCATED]\n";

/// Appends `ch`, escaping characters that could control a terminal and, in printed text
/// and payloads, the marker syntax `[`, `]` and the escape character `\`.
fn push_sanitized(out: &mut String, ch: char) {
    if ch.is_control() || is_bidi_control(ch) {
        let _ = write!(out, "\\u{{{:X}}}", u32::from(ch));
    } else {
        if matches!(ch, '[' | ']' | '\\') {
            out.push('\\');
        }
        out.push(ch);
    }
}

/// Decodes `bytes` using the Epson TM 80 mm profile (Epson `ESC t` numbering, 48 columns).
///
/// ```
/// use appforge_escpos::{preview, Profile, Receipt};
///
/// let bytes = Receipt::new(Profile::epson_tm_80())
///     .line("Árvíztűrő tükörfúrógép €")
///     .qr("https://example.org/r/42")?
///     .cut()
///     .build()?;
/// assert_eq!(preview(&bytes), "Árvíztűrő tükörfúrógép €\n[QR: https://example.org/r/42]\n[CUT]\n");
/// # Ok::<(), appforge_escpos::Error>(())
/// ```
#[must_use]
pub fn preview(bytes: &[u8]) -> String {
    preview_with(bytes, &Profile::epson_tm_80())
}

/// Decodes `bytes` with the codepage numbering and column count of `profile`.
#[must_use]
pub fn preview_with(bytes: &[u8], profile: &Profile) -> String {
    preview_with_limit(bytes, profile, PREVIEW_MAX_BYTES)
}

/// [`preview_with`] with an explicit output limit in bytes. Longer output is cut at a
/// character boundary and ends with `[TRUNCATED]`; the result, marker included, is never
/// longer than `max_bytes` (a limit below the marker's length gets a prefix of it). Work and
/// memory are bounded by the limit too: an unterminated barcode or a long payload is only
/// scanned as far as the output can show it.
#[must_use]
pub fn preview_with_limit(bytes: &[u8], profile: &Profile, max_bytes: usize) -> String {
    let mut p = Preview::new(profile, max_bytes);
    p.run(bytes);
    p.finish()
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum ImageKind {
    Raster,
    Column,
}

struct Preview<'p> {
    profile: &'p Profile,
    limit: usize,
    truncated: bool,
    out: String,
    line: String,
    line_cells: usize,
    codepage: Option<CodePage>,
    utf8: bool,
    utf8_pending: Vec<u8>,
    align: u8,
    width_mult: usize,
    font_b: bool,
    image: Option<(usize, u64, ImageKind)>,
    after_column_strip: bool,
    qr: Vec<u8>,
}

impl<'p> Preview<'p> {
    fn new(profile: &'p Profile, limit: usize) -> Self {
        Self {
            profile,
            limit,
            truncated: false,
            out: String::new(),
            line: String::new(),
            line_cells: 0,
            codepage: Some(CodePage::Cp437),
            utf8: false,
            utf8_pending: Vec::new(),
            align: 0,
            width_mult: 1,
            font_b: false,
            image: None,
            after_column_strip: false,
            qr: Vec::new(),
        }
    }

    fn finish(mut self) -> String {
        if !self.truncated {
            self.flush_utf8();
            if !self.line.is_empty() {
                self.flush_line();
            }
            self.flush_image();
        }
        if self.truncated || self.out.len() > self.limit {
            let line = std::mem::take(&mut self.line);
            self.out.push_str(&line);
            match self.limit.checked_sub(TRUNCATED.len()) {
                Some(room) => {
                    let mut cut = room.min(self.out.len());
                    while !self.out.is_char_boundary(cut) {
                        cut -= 1;
                    }
                    self.out.truncate(cut);
                    self.out.push_str(TRUNCATED);
                }
                None => {
                    self.out.clear();
                    self.out.push_str(&TRUNCATED[..self.limit]);
                }
            }
        }
        self.out
    }

    /// Most payload bytes worth decoding: anything beyond can only be truncated away.
    fn scan_budget(&self) -> usize {
        self.limit.saturating_add(1)
    }

    /// Appends `text` to the output, escaped, stopping as soon as the limit is passed.
    fn push_out_sanitized(&mut self, text: &str) {
        for ch in text.chars() {
            if self.out.len() > self.limit {
                self.truncated = true;
                return;
            }
            push_sanitized(&mut self.out, ch);
        }
    }

    fn full(&mut self) -> bool {
        if self.out.len() > self.limit || self.line.len() > self.limit {
            self.truncated = true;
        }
        self.truncated
    }

    fn reset(&mut self) {
        self.codepage = Some(CodePage::Cp437);
        self.utf8 = false;
        self.align = 0;
        self.width_mult = 1;
        self.font_b = false;
    }

    fn flush_image(&mut self) {
        if let Some((w, h, _)) = self.image.take() {
            // Bounded: two integers.
            self.out.push_str(&format!("[IMAGE {w}x{h}]\n"));
        }
        self.after_column_strip = false;
    }

    fn push_char(&mut self, ch: char) {
        self.flush_image();
        push_sanitized(&mut self.line, ch);
        let cells = if is_zero_width(ch) {
            0
        } else if is_wide(ch) {
            2
        } else {
            1
        };
        self.line_cells += cells * self.width_mult;
    }

    fn flush_line(&mut self) {
        self.flush_utf8();
        self.flush_image();
        let font = if self.font_b {
            crate::Font::B
        } else {
            crate::Font::A
        };
        let cols = usize::from(self.profile.columns_for(font));
        let free = cols.saturating_sub(self.line_cells);
        let pad = match self.align {
            1 => free / 2,
            2 => free,
            _ => 0,
        };
        let rendered = format!("{}{}", " ".repeat(pad), self.line);
        self.out.push_str(rendered.trim_end());
        self.out.push('\n');
        self.line.clear();
        self.line_cells = 0;
    }

    fn begin_marker(&mut self) {
        self.flush_utf8();
        if !self.line.is_empty() {
            self.flush_line();
        }
        self.flush_image();
    }

    /// A fixed marker such as `[CUT]`.
    fn marker(&mut self, text: &str) {
        self.begin_marker();
        self.out.push_str(text);
        self.out.push('\n');
    }

    /// `[{head}: {data}]` with `data` escaped and decoded only as far as the limit allows.
    fn data_marker(&mut self, head: &str, data: &[u8]) {
        self.begin_marker();
        let data = &data[..data.len().min(self.scan_budget())];
        self.out.push('[');
        self.out.push_str(head);
        self.out.push_str(": ");
        self.push_out_sanitized(&String::from_utf8_lossy(data));
        if !self.truncated {
            self.out.push_str("]\n");
        }
    }

    /// Records `rows` more rows of a `width`-dot image; zero-sized headers are ignored.
    fn add_image(&mut self, width: usize, rows: u64, kind: ImageKind) {
        if width == 0 || rows == 0 {
            return;
        }
        self.flush_utf8();
        if !self.line.is_empty() {
            self.flush_line();
        }
        match &mut self.image {
            Some((w, h, k)) if *w == width && *k == kind => *h = h.saturating_add(rows),
            _ => {
                self.flush_image();
                self.image = Some((width, rows, kind));
            }
        }
    }

    fn flush_utf8(&mut self) {
        if self.utf8_pending.is_empty() {
            return;
        }
        let pending = std::mem::take(&mut self.utf8_pending);
        for ch in String::from_utf8_lossy(&pending).chars() {
            self.push_char(ch);
        }
    }

    fn text_byte(&mut self, b: u8) {
        if self.utf8 && b >= 0x80 {
            self.utf8_pending.push(b);
            if let Ok(s) = std::str::from_utf8(&self.utf8_pending) {
                let chars: Vec<char> = s.chars().collect();
                self.utf8_pending.clear();
                for ch in chars {
                    self.push_char(ch);
                }
            } else if self.utf8_pending.len() >= 4 {
                self.flush_utf8();
            }
            return;
        }
        self.flush_utf8();
        let ch = self
            .codepage
            .and_then(|cp| cp.decode(b))
            .unwrap_or(if b < 0x80 { char::from(b) } else { '?' });
        self.push_char(ch);
    }

    #[allow(clippy::too_many_lines)]
    fn run(&mut self, bytes: &[u8]) {
        let mut i = 0;
        while i < bytes.len() {
            if self.full() {
                return;
            }
            let b = bytes[i];
            let at = i;
            let arg = move |k: usize| bytes.get(at + k).copied();
            match b {
                0x0A => {
                    if self.image.is_some_and(|(_, _, k)| k == ImageKind::Column)
                        && self.after_column_strip
                    {
                        self.after_column_strip = false;
                    } else {
                        self.flush_line();
                    }
                    i += 1;
                }
                0x09 => {
                    self.push_char(' ');
                    i += 1;
                }
                0x0C => {
                    self.flush_line();
                    i += 1;
                }
                0x10 => i += if arg(1) == Some(0x14) { 5 } else { 3 },
                0x1B => {
                    let Some(cmd) = arg(1) else { break };
                    match cmd {
                        b'@' => {
                            self.reset();
                            i += 2;
                        }
                        b'2' | b'<' => i += 2,
                        b't' => {
                            if let Some(n) = arg(2) {
                                self.flush_utf8();
                                self.codepage = self
                                    .profile
                                    .codepage_for_number(n)
                                    .or_else(|| Profile::epson_tm_80().codepage_for_number(n));
                            }
                            i += 3;
                        }
                        b'a' => {
                            self.align = arg(2).map_or(0, |n| n % 48);
                            i += 3;
                        }
                        b'M' => {
                            self.font_b = arg(2).is_some_and(|n| n % 48 == 1);
                            i += 3;
                        }
                        b'!' => {
                            let n = arg(2).unwrap_or(0);
                            self.font_b = n & 0x01 != 0;
                            self.width_mult = if n & 0x20 != 0 { 2 } else { 1 };
                            i += 3;
                        }
                        b'd' => {
                            for _ in 0..arg(2).unwrap_or(0) {
                                if self.full() {
                                    return;
                                }
                                self.flush_line();
                            }
                            i += 3;
                        }
                        0x1D => {
                            // Star ESC GS sequences.
                            match arg(2) {
                                Some(0x07) => {
                                    self.marker("[BEEP]");
                                    i += 6;
                                }
                                Some(b'y') => match arg(3) {
                                    Some(b'S') => i += 6,
                                    Some(b'D') => {
                                        let (Some(nl), Some(nh)) = (arg(6), arg(7)) else {
                                            break;
                                        };
                                        let n = usize::from(u16::from_le_bytes([nl, nh]));
                                        let Some(data) = bytes.get(i + 8..i + 8 + n) else {
                                            break;
                                        };
                                        self.qr = data.to_vec();
                                        i += 8 + n;
                                    }
                                    Some(b'P') => {
                                        let qr = std::mem::take(&mut self.qr);
                                        self.data_marker("QR", &qr);
                                        self.qr = qr;
                                        i += 4;
                                    }
                                    _ => i += 4,
                                },
                                _ => i += 3,
                            }
                        }
                        b'B' => {
                            self.marker("[BEEP]");
                            i += 4;
                        }
                        b'p' => {
                            let pin = if arg(2).is_some_and(|m| m % 48 == 1) {
                                5
                            } else {
                                2
                            };
                            self.marker(&format!("[DRAWER PIN{pin}]"));
                            i += 5;
                        }
                        b'*' => {
                            let (Some(m), Some(nl), Some(nh)) = (arg(2), arg(3), arg(4)) else {
                                break;
                            };
                            let width = usize::from(u16::from_le_bytes([nl, nh]));
                            let (rows, per_col) = if m >= 32 { (24, 3) } else { (8, 1) };
                            // A zero-width strip carries no payload and is not an image.
                            let Some(end) = payload_end(i, 5, width as u64 * per_col) else {
                                break;
                            };
                            if end > bytes.len() {
                                break;
                            }
                            self.add_image(width, rows, ImageKind::Column);
                            self.after_column_strip = width > 0;
                            i = end;
                        }
                        _ => i += 3,
                    }
                }
                0x1D => {
                    let Some(cmd) = arg(1) else { break };
                    match cmd {
                        b'!' => {
                            let n = arg(2).unwrap_or(0);
                            self.width_mult = usize::from((n >> 4) & 0x07) + 1;
                            i += 3;
                        }
                        b'V' => {
                            let m = arg(2).unwrap_or(0);
                            self.marker(if matches!(m, 1 | 49 | 66 | 98 | 104) {
                                "[CUT]"
                            } else {
                                "[CUT FULL]"
                            });
                            i += if m >= 65 { 4 } else { 3 };
                        }
                        b'k' => {
                            let Some(m) = arg(2) else { break };
                            if m <= 6 {
                                let name = [
                                    "BARCODE UPC-A",
                                    "BARCODE UPC-E",
                                    "BARCODE EAN13",
                                    "BARCODE EAN8",
                                    "BARCODE CODE39",
                                    "BARCODE ITF",
                                    "BARCODE CODABAR",
                                ][usize::from(m)];
                                let start = i + 3;
                                let rest = bytes.get(start..).unwrap_or(&[]);
                                // Function A ends at NUL; never scan further than the output
                                // limit can show.
                                let window = &rest[..rest.len().min(self.scan_budget())];
                                match window.iter().position(|&c| c == 0) {
                                    Some(p) => {
                                        self.data_marker(name, &window[..p]);
                                        i = start + p + 1;
                                    }
                                    None if window.len() == rest.len() => {
                                        self.data_marker(name, window);
                                        i = bytes.len();
                                    }
                                    None => {
                                        self.data_marker(name, window);
                                        self.truncated = true;
                                        return;
                                    }
                                }
                            } else {
                                let n = usize::from(arg(3).unwrap_or(0));
                                let start = i + 4;
                                let Some(payload) = bytes.get(start..start + n) else {
                                    break;
                                };
                                match Symbology::from_code(m) {
                                    Some(sym) => {
                                        let head = format!("BARCODE {}", sym.name());
                                        let text = describe_payload(sym, payload);
                                        self.data_marker(&head, text.as_bytes());
                                    }
                                    None => {
                                        let head = match m {
                                            66 => "BARCODE UPC-E",
                                            71 => "BARCODE CODABAR",
                                            72 => "BARCODE CODE93",
                                            _ => "BARCODE UNKNOWN",
                                        };
                                        self.data_marker(head, payload);
                                    }
                                }
                                i = start + n;
                            }
                        }
                        b'v' => {
                            let Some(h) = bytes.get(i + 4..i + 8) else {
                                break;
                            };
                            let x = u16::from_le_bytes([h[0], h[1]]);
                            let y = u16::from_le_bytes([h[2], h[3]]);
                            // Only record images whose whole payload is present.
                            let Some(end) = payload_end(i, 8, u64::from(x) * u64::from(y)) else {
                                break;
                            };
                            if end > bytes.len() {
                                break;
                            }
                            // Zero-sized headers (x or y = 0) are skipped, never `[IMAGE 0x…]`.
                            self.add_image(usize::from(x) * 8, u64::from(y), ImageKind::Raster);
                            i = end;
                        }
                        b'(' => {
                            let (Some(func), Some(pl), Some(ph)) = (arg(2), arg(3), arg(4)) else {
                                break;
                            };
                            let len = usize::from(u16::from_le_bytes([pl, ph]));
                            let body = bytes.get(i + 5..i + 5 + len).unwrap_or(&[]);
                            if func == b'k' && body.len() >= 2 && body[0] == 49 {
                                match body[1] {
                                    80 if body.len() >= 3 => self.qr = body[3..].to_vec(),
                                    81 => {
                                        let qr = std::mem::take(&mut self.qr);
                                        self.data_marker("QR", &qr);
                                        self.qr = qr;
                                    }
                                    _ => {}
                                }
                            }
                            i += 5 + len;
                        }
                        b'B' | b'h' | b'w' | b'H' | b'f' | b'b' | b'a' | b'I' | b'r' => i += 3,
                        b'L' | b'W' => i += 4,
                        _ => i += 2,
                    }
                }
                0x1C => {
                    let Some(cmd) = arg(1) else { break };
                    match cmd {
                        b'(' => {
                            let (Some(func), Some(pl), Some(ph)) = (arg(2), arg(3), arg(4)) else {
                                break;
                            };
                            let len = usize::from(u16::from_le_bytes([pl, ph]));
                            let body = bytes.get(i + 5..i + 5 + len).unwrap_or(&[]);
                            if func == b'C' && body.len() >= 2 && body[0] == 48 {
                                self.flush_utf8();
                                self.utf8 = matches!(body[1], 2 | 50);
                            }
                            i += 5 + len;
                        }
                        b'C' => {
                            // Sunmi FS C n: 0xFF selects UTF-8.
                            self.flush_utf8();
                            self.utf8 = arg(2) == Some(0xFF);
                            i += 3;
                        }
                        b'.' => {
                            self.flush_utf8();
                            self.utf8 = false;
                            i += 2;
                        }
                        b'p' => {
                            self.marker("[NV IMAGE]");
                            i += 4;
                        }
                        _ => i += 2,
                    }
                }
                0x00..=0x1F | 0x7F => i += 1,
                _ => {
                    self.text_byte(b);
                    i += 1;
                }
            }
        }
    }
}

/// End offset of a command at `start` with a `header`-byte header and `payload` bytes,
/// computed without overflow on any target.
fn payload_end(start: usize, header: u64, payload: u64) -> Option<usize> {
    let end = (start as u64).checked_add(header)?.checked_add(payload)?;
    usize::try_from(end).ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn truncated_streams_do_not_panic() {
        let samples: &[&[u8]] = &[
            b"\x1b",
            b"\x1d(k\xff\xff1P0abc",
            b"\x1dv0\x00\x10",
            b"\x1dv0\x00\xff\xff\xff\xff",
            b"\x1b*!\xff\xff",
            b"\x1dk\x49\x10{B",
            b"\x1dk\x02123",
            b"\x1c(C",
        ];
        for s in samples {
            let _ = preview(s);
        }
    }

    #[test]
    fn truncated_raster_headers_record_no_image() {
        assert_eq!(preview(b"\x1dv0\x00\xff\xff\xff\xff"), "");
        assert_eq!(preview(b"\x1dv0\x00\x01\x00\x02\x00\xff"), "");
        assert_eq!(
            preview(b"\x1dv0\x00\x01\x00\x02\x00\xff\xff"),
            "[IMAGE 8x2]\n"
        );
        assert_eq!(preview(b"\x1b*!\x02\x00\x01\x02"), "");
    }

    #[test]
    fn output_is_bounded() {
        let bomb: Vec<u8> = b"\x1bd\xff".repeat(22_000);
        let out = preview(&bomb);
        assert!(out.len() <= PREVIEW_MAX_BYTES + 16, "{}", out.len());
        assert!(out.ends_with("[TRUNCATED]\n"));
        assert!(out.len() <= PREVIEW_MAX_BYTES, "{}", out.len());
        let p = Profile::epson_tm_80();
        assert_eq!(preview_with_limit(b"hello\nworld\n", &p, 4), "[TRU");
        assert_eq!(
            preview_with_limit(b"hello\nworld\nagain\n", &p, 14),
            "he[TRUNCATED]\n"
        );
        assert_eq!(preview_with_limit(b"hello\nworld\n", &p, 11), "[TRUNCATED]");
        assert_eq!(
            preview_with_limit(b"hello\nworld\n", &p, 12),
            "hello\nworld\n"
        );
        assert_eq!(preview_with_limit(b"hi", &p, 0), "");
        // Never split a multi-byte character.
        let out = preview_with_limit("\u{1c}(C\u{2}\u{0}0\u{2}éééééééé".as_bytes(), &p, 15);
        assert_eq!(out, "é[TRUNCATED]\n");
    }

    #[test]
    fn unterminated_function_a_barcode_is_bounded() {
        let mut bomb = b"\x1dk\x04".to_vec();
        bomb.resize(4 << 20, b'A');
        let started = std::time::Instant::now();
        for limit in [0, 5, 16, 64] {
            let out = preview_with_limit(&bomb, &Profile::epson_tm_80(), limit);
            assert!(out.len() <= limit, "{limit}: {out:?}");
        }
        let out = preview_with_limit(&bomb, &Profile::epson_tm_80(), 40);
        assert_eq!(out, "[BARCODE CODE39: AAAAAAAAAAA[TRUNCATED]\n");
        assert_eq!(out.len(), 40);
        assert!(started.elapsed() < std::time::Duration::from_secs(2));
        // Terminated and short: unchanged.
        assert_eq!(preview(b"\x1dk\x04AB\x00"), "[BARCODE CODE39: AB]\n");
        assert_eq!(preview(b"\x1dk\x04AB"), "[BARCODE CODE39: AB]\n");
    }

    #[test]
    fn zero_sized_images_are_ignored() {
        assert_eq!(preview(b"\x1dv0\x00\x00\x00\x05\x00"), "");
        assert_eq!(preview(b"\x1dv0\x00\x02\x00\x00\x00"), "");
        assert!(!preview(b"\x1b*!\x00\x00\n").contains("IMAGE"));
        assert!(!preview(b"\x1dv0\x00\x00\x00\x05\x00x").contains("IMAGE"));
        // Merged strip heights accumulate in u64 with saturation: 65 538 full-height
        // (65 535-row) headers cannot wrap a 32-bit counter.
        let profile = Profile::epson_tm_80();
        let mut p = Preview::new(&profile, PREVIEW_MAX_BYTES);
        for _ in 0..65_538 {
            p.add_image(8, 65_535, ImageKind::Raster);
        }
        assert_eq!(p.finish(), "[IMAGE 8x4295032830]\n");
        let mut p = Preview::new(&profile, PREVIEW_MAX_BYTES);
        p.add_image(8, u64::MAX, ImageKind::Raster);
        p.add_image(8, 2, ImageKind::Raster);
        assert_eq!(p.finish(), format!("[IMAGE 8x{}]\n", u64::MAX));
        // 65 538 one-row strips merge into one image.
        let one_row = b"\x1dv0\x00\x01\x00\x01\x00\x00";
        let mut bytes = Vec::new();
        for _ in 0..65_538 {
            bytes.extend_from_slice(one_row);
        }
        assert_eq!(preview(&bytes), "[IMAGE 8x65538]\n");
    }

    #[test]
    fn receipt_text_cannot_forge_markers() {
        assert_eq!(preview(b"[CUT]\n"), "\\[CUT\\]\n");
        assert_eq!(preview(b"a\\u{1B}b\n"), "a\\\\u{1B}b\n");
        let mut bytes = b"\x1d(k\x0a\x001P0x]\n[CUT".to_vec();
        bytes.extend_from_slice(b"\x1d(k\x03\x001Q0");
        assert_eq!(preview(&bytes), "[QR: x\\]\\u{A}\\[CUT]\n");
    }

    #[test]
    fn control_characters_are_escaped() {
        let mut bytes = b"\x1d(k\x07\x001P0\x1b[2J\x9b".to_vec();
        bytes.extend_from_slice(b"\x1d(k\x03\x001Q0");
        let out = preview(&bytes);
        assert!(!out.contains('\u{1b}'), "{out:?}");
        assert!(out.contains("\\u{1B}\\[2J"), "{out:?}");
        // C1 CSI through UTF-8 mode.
        let out = preview(b"\x1c(C\x02\x000\x02\xc2\x9b31m");
        assert_eq!(out, "\\u{9B}31m\n");
    }

    #[test]
    fn wide_characters_take_two_cells() {
        let out = preview(b"\x1c(C\x02\x000\x02\x1ba\x02\xe6\x9d\xb1\n");
        assert_eq!(out, format!("{}東\n", " ".repeat(46)));
    }

    #[test]
    fn star_qr_and_sunmi_utf8() {
        let out = preview(b"\x1b\x1dyS0\x02\x1b\x1dyD1\x00\x02\x00AB\x1b\x1dyP");
        assert_eq!(out, "[QR: AB]\n");
        let out = preview(b"\x1c&\x1cC\xff\xe6\x9d\xb1\x1c.\x1bt\x00\x82\n");
        assert_eq!(out, "東é\n");
    }

    #[test]
    fn alignment_and_size() {
        let out = preview(b"\x1ba\x01\x1d!\x11AB\n\x1ba\x02xy\n");
        assert_eq!(out, format!("{}AB\n{}xy\n", " ".repeat(22), " ".repeat(44)));
    }
}
