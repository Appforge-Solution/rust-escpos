//! The fluent [`Receipt`] builder.

use std::fmt;

use crate::barcode::{self, BarcodeOptions, QrOptions, Symbology};
use crate::encoding::{Encoder, FallbackPolicy};
use crate::error::{Error, Result};
use crate::profile::{Buzzer, Cutter, Profile};
use crate::raster::{self, Bitmap, ImageMode, ImageOptions};
use crate::realtime::{DISABLE_DLE_DC4, RealtimeGuard};
use crate::text::{self, Column};

/// Horizontal alignment.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Align {
    /// Flush left. The printer default.
    #[default]
    Left,
    /// Centered.
    Center,
    /// Flush right.
    Right,
}

impl Align {
    const fn code(self) -> u8 {
        match self {
            Self::Left => 0,
            Self::Center => 1,
            Self::Right => 2,
        }
    }
}

/// Built-in printer font.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Font {
    /// 12×24 dots: 48 columns on 80 mm/203 dpi, 42 on 80 mm/180 dpi. The default.
    #[default]
    A,
    /// 9×17 dots: 64 columns on 80 mm/203 dpi, 56 on 80 mm/180 dpi.
    B,
}

/// Cash drawer kick-out connector pin.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum DrawerPin {
    /// Pin 2, used by almost every drawer.
    #[default]
    Pin2,
    /// Pin 5, the second drawer on dual-drawer cables.
    Pin5,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Style {
    bold: bool,
    underline: bool,
    invert: bool,
    width: u8,
    height: u8,
    font: Font,
    align: Align,
}

const INITIAL_STYLE: Style = Style {
    bold: false,
    underline: false,
    invert: false,
    width: 1,
    height: 1,
    font: Font::A,
    align: Align::Left,
};

/// A receipt under construction: chain methods, then call [`build`](Receipt::build).
///
/// Text methods take ordinary UTF-8; codepages are switched automatically. Methods that can
/// only fail on bad input (QR, barcodes, images) return [`Result`]; errors from text, style
/// and layout methods (for example [`FallbackPolicy::Error`] or an impossible
/// [`columns`](Receipt::columns) row) are reported by `build`.
///
/// `Debug` output shows only metadata (profile, byte length, operation count), never the
/// receipt text, so receipts can be logged without leaking customer data.
///
/// ```
/// use appforge_escpos::{preview, Profile, Receipt};
///
/// let bytes = Receipt::new(Profile::epson_tm_58())
///     .title("Bistro Alpha")
///     .rule()
///     .key_value("Espresso", "990 Ft")
///     .bold(true).key_value("ÖSSZESEN", "990 Ft").bold(false)
///     .feed(3)
///     .cut()
///     .build()?;
/// assert!(preview(&bytes).contains("ÖSSZESEN                  990 Ft"));
/// # Ok::<(), appforge_escpos::Error>(())
/// ```
#[must_use = "a Receipt does nothing until it is built and printed"]
pub struct Receipt {
    profile: Profile,
    encoder: Encoder,
    buf: Vec<u8>,
    /// Requested style; alignment is applied lazily at the next line start.
    style: Style,
    /// Alignment the printer is known to use (`None` after raw bytes).
    printer_align: Option<Align>,
    line_open: bool,
    /// Columns (at normal width) already printed on the open line.
    line_cols: usize,
    ops: usize,
    error: Option<Error>,
}

impl fmt::Debug for Receipt {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Receipt")
            .field("profile", &self.profile.name())
            .field("byte_len", &self.buf.len())
            .field("op_count", &self.ops)
            .field("has_error", &self.error.is_some())
            .finish_non_exhaustive()
    }
}

impl Clone for Receipt {
    fn clone(&self) -> Self {
        Self {
            profile: self.profile.clone(),
            encoder: self.encoder.clone(),
            buf: self.buf.clone(),
            style: self.style,
            printer_align: self.printer_align,
            line_open: self.line_open,
            line_cols: self.line_cols,
            ops: self.ops,
            error: self.error.as_ref().map(Error::duplicate),
        }
    }
}

impl Receipt {
    /// Starts a receipt with `ESC @` and `ESC R 0` (US character set), then `FS .` when the
    /// profile leaves Chinese mode and `GS ( D` (disable `DLE DC4` real-time commands) on
    /// profiles that support it under [`RealtimeGuard::Safe`].
    pub fn new(profile: Profile) -> Self {
        let mut buf = vec![0x1B, 0x40, 0x1B, 0x52, 0x00];
        if profile.cancel_kanji() {
            buf.extend_from_slice(&[0x1C, 0x2E]);
        }
        if profile.realtime_disable() && profile.realtime_guard() == RealtimeGuard::Safe {
            buf.extend_from_slice(&DISABLE_DLE_DC4);
        }
        Self {
            encoder: Encoder::new(&profile),
            profile,
            buf,
            style: INITIAL_STYLE,
            printer_align: Some(Align::Left),
            line_open: false,
            line_cols: 0,
            ops: 0,
            error: None,
        }
    }

    /// The profile this receipt is laid out for.
    #[must_use]
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Characters per line with the current font and width multiplier.
    #[must_use]
    pub fn line_width(&self) -> usize {
        usize::from(self.profile.columns_for(self.style.font)) / usize::from(self.style.width)
    }

    /// Bytes emitted so far.
    #[must_use]
    pub fn byte_len(&self) -> usize {
        self.buf.len()
    }

    /// Finishes the receipt and returns the ESC/POS byte stream.
    ///
    /// # Errors
    ///
    /// The first error recorded by a text, style, layout or device method (an unprintable
    /// character under [`FallbackPolicy::Error`], a bidirectional control character
    /// ([`Error::ForbiddenCharacter`]), an out-of-range [`size`](Receipt::size), an
    /// impossible [`columns`](Receipt::columns) row, a cash drawer pulse on a profile
    /// without a drawer port).
    pub fn build(&self) -> Result<Vec<u8>> {
        match &self.error {
            Some(err) => Err(err.duplicate()),
            None => Ok(self.buf.clone()),
        }
    }

    // ---------------------------------------------------------------- text

    /// Writes text at the current position without a line break (`\n` breaks lines).
    /// Text that consists only of control characters writes nothing. A pending
    /// [`align`](Receipt::align) takes effect on the first line that starts inside `text`.
    pub fn text(mut self, text: &str) -> Self {
        self.ops += 1;
        let resolved = self.encoder.layout_text(text);
        if resolved.is_empty() {
            return self;
        }
        let cell = usize::from(self.style.width);
        for (index, segment) in resolved.split('\n').enumerate() {
            if index > 0 {
                self.newline_raw();
            }
            if segment.is_empty() {
                continue;
            }
            // Every segment after a `\n` starts a fresh line, so the requested alignment is
            // sent before its first glyph.
            self.begin_line();
            self.write_encoded(segment);
            self.line_open = true;
            self.line_cols += self.encoder.width(segment) * cell;
        }
        self
    }

    /// Writes a line, word-wrapped to the current column width, followed by `LF`. After
    /// [`text`](Receipt::text) it continues the open line and wraps against the room left.
    pub fn line(mut self, text: &str) -> Self {
        self.ops += 1;
        self.push_line(text);
        self
    }

    /// Ends the current line, or prints an empty line when already at a line start.
    pub fn newline(mut self) -> Self {
        self.ops += 1;
        self.newline_raw();
        self
    }

    /// Centered, bold, double-size heading. Previous style is restored afterwards.
    pub fn title(mut self, text: &str) -> Self {
        self.ops += 1;
        self.end_line();
        let saved = self.style;
        self.style.align = Align::Center;
        self.set_bold(true);
        self.set_size(2, 2);
        self.push_line(text);
        self.set_size(saved.width, saved.height);
        self.set_bold(saved.bold);
        self.style.align = saved.align;
        self
    }

    /// One centered line (alignment is restored afterwards).
    pub fn center(self, text: &str) -> Self {
        self.aligned_line(Align::Center, text)
    }

    /// One right-aligned line (alignment is restored afterwards).
    pub fn right(self, text: &str) -> Self {
        self.aligned_line(Align::Right, text)
    }

    fn aligned_line(mut self, align: Align, text: &str) -> Self {
        self.ops += 1;
        self.end_line();
        let saved = self.style.align;
        self.style.align = align;
        self.push_line(text);
        self.style.align = saved;
        self
    }

    /// `label ........ value` across the full width; both sides wrap cleanly when too long.
    pub fn key_value(mut self, key: &str, value: &str) -> Self {
        self.ops += 1;
        self.end_line();
        let lines = {
            let enc = &self.encoder;
            let (key, value) = (enc.layout_text(key), enc.layout_text(value));
            text::key_value(&key, &value, self.line_width(), &|s| enc.width(s))
        };
        self.write_lines(lines);
        self
    }

    /// One table row. Each cell wraps inside its own column; see [`Column`]. Rows that
    /// cannot fit (no cells, zero widths, fixed widths wider than the line) are reported
    /// as [`Error::InvalidLayout`] by [`build`](Receipt::build).
    ///
    /// ```
    /// use appforge_escpos::{preview, Column, Profile, Receipt};
    ///
    /// let r = Receipt::new(Profile::epson_tm_58())
    ///     .columns(&[Column::left("Lángos"), Column::right("2x").width(3), Column::right("3 980 Ft").width(9)]);
    /// assert!(preview(&r.build()?).starts_with("Lángos              2x  3 980 Ft"));
    /// # Ok::<(), appforge_escpos::Error>(())
    /// ```
    pub fn columns(mut self, cells: &[Column]) -> Self {
        self.ops += 1;
        self.end_line();
        let lines = {
            let enc = &self.encoder;
            let resolved: Vec<Column> = cells
                .iter()
                .map(|c| c.with_text(enc.layout_text(&c.text)))
                .collect();
            text::columns(&resolved, self.line_width(), &|s| enc.width(s))
        };
        match lines {
            Ok(lines) => self.write_lines(lines),
            Err(err) => self.fail(err),
        }
        self
    }

    /// A full-width line of `-`.
    pub fn rule(self) -> Self {
        self.rule_char('-')
    }

    /// A full-width line of `ch` (e.g. `'='`, `'*'`, or `'─'` on CP437/CP850/CP852).
    pub fn rule_char(mut self, ch: char) -> Self {
        self.ops += 1;
        self.end_line();
        let mut buf = [0u8; 4];
        let w = self.encoder.width(ch.encode_utf8(&mut buf)).max(1);
        let line: String = std::iter::repeat_n(ch, self.line_width() / w).collect();
        self.begin_line();
        self.write_encoded(&line);
        self.newline_raw();
        self
    }

    // --------------------------------------------------------------- style

    /// Emphasis (`ESC E`).
    pub fn bold(mut self, on: bool) -> Self {
        self.ops += 1;
        self.set_bold(on);
        self
    }

    /// Underline (`ESC -`).
    pub fn underline(mut self, on: bool) -> Self {
        self.ops += 1;
        if self.style.underline != on {
            self.buf.extend_from_slice(&[0x1B, 0x2D, u8::from(on)]);
            self.style.underline = on;
        }
        self
    }

    /// White-on-black reverse printing (`GS B`).
    pub fn invert(mut self, on: bool) -> Self {
        self.ops += 1;
        if self.style.invert != on {
            self.buf.extend_from_slice(&[0x1D, 0x42, u8::from(on)]);
            self.style.invert = on;
        }
        self
    }

    /// Character width and height multipliers, each `1..=8` (`GS !`).
    pub fn size(mut self, width: u8, height: u8) -> Self {
        self.ops += 1;
        if !(1..=8).contains(&width) || !(1..=8).contains(&height) {
            self.fail(Error::InvalidArgument(format!(
                "size multipliers must be 1..=8, got {width}x{height}"
            )));
            return self;
        }
        self.set_size(width, height);
        self
    }

    /// Font A (default) or the condensed Font B (`ESC M`).
    pub fn font(mut self, font: Font) -> Self {
        self.ops += 1;
        if self.style.font != font {
            self.buf
                .extend_from_slice(&[0x1B, 0x4D, u8::from(font == Font::B)]);
            self.style.font = font;
        }
        self
    }

    /// Alignment for following lines (`ESC a`). Printers only honour `ESC a` at the start
    /// of a line, so the command is sent when the next line begins; calling this in the
    /// middle of a line never affects (or desynchronises) the current line.
    pub fn align(mut self, align: Align) -> Self {
        self.ops += 1;
        self.style.align = align;
        self
    }

    /// Policy for characters no codepage of the profile contains.
    pub fn fallback(mut self, policy: FallbackPolicy) -> Self {
        self.ops += 1;
        self.encoder.set_fallback(policy);
        self
    }

    // ------------------------------------------------------- paper & device

    /// Prints the buffer and feeds `lines` lines (`ESC d n`).
    pub fn feed(mut self, lines: u8) -> Self {
        self.ops += 1;
        self.buf.extend_from_slice(&[0x1B, 0x64, lines]);
        self.line_open = false;
        self.line_cols = 0;
        self
    }

    /// Feeds to the cutter and performs a partial cut (`GS V 66 0`). Ends the line only on
    /// profiles without a cutter.
    pub fn cut(mut self) -> Self {
        self.ops += 1;
        self.end_line();
        if self.profile.cutter() != Cutter::None {
            self.buf.extend_from_slice(&[0x1D, 0x56, 0x42, 0x00]);
        }
        self
    }

    /// Feeds to the cutter and performs a full cut (`GS V 65 0`). Profiles with
    /// [`Cutter::PartialOnly`] get the partial cut, profiles without a cutter nothing.
    pub fn cut_full(mut self) -> Self {
        self.ops += 1;
        self.end_line();
        match self.profile.cutter() {
            Cutter::FullAndPartial => self.buf.extend_from_slice(&[0x1D, 0x56, 0x41, 0x00]),
            Cutter::PartialOnly => self.buf.extend_from_slice(&[0x1D, 0x56, 0x42, 0x00]),
            Cutter::None => {}
        }
        self
    }

    /// Pulses the cash drawer connector (`ESC p m 25 250`: 50 ms on, 500 ms off).
    ///
    /// On profiles without a drawer port ([`Profile::supports_drawer`] is `false`, e.g.
    /// [`Profile::sunmi_58`]) nothing is emitted and [`build`](Receipt::build) reports
    /// [`Error::UnsupportedFeature`].
    pub fn open_cash_drawer(mut self, pin: DrawerPin) -> Self {
        self.ops += 1;
        if !self.profile.supports_drawer() {
            let name = self.profile.name().to_owned();
            self.fail(Error::UnsupportedFeature(format!(
                "profile {name:?} has no cash drawer port; enable one with with_drawer(true)"
            )));
            return self;
        }
        let m = match pin {
            DrawerPin::Pin2 => 0,
            DrawerPin::Pin5 => 1,
        };
        self.buf.extend_from_slice(&[0x1B, 0x70, m, 25, 250]);
        self
    }

    /// Sounds the buzzer once with the profile's [`Buzzer`] command (`ESC B 1 3`, or Star
    /// `ESC GS BEL 1 5 5`); a no-op on profiles without a buzzer command.
    pub fn beep(mut self) -> Self {
        self.ops += 1;
        match self.profile.buzzer() {
            Buzzer::EscB => self.buf.extend_from_slice(&[0x1B, 0x42, 0x01, 0x03]),
            Buzzer::StarEscGsBel => {
                self.buf
                    .extend_from_slice(&[0x1B, 0x1D, 0x07, 0x01, 0x05, 0x05]);
            }
            Buzzer::None => {}
        }
        self
    }

    /// Appends raw bytes verbatim. **Not** checked for real-time commands. The tracked
    /// codepage and alignment are reset, so the next non-ASCII character re-selects its
    /// table and the next line re-sends `ESC a`.
    pub fn raw(mut self, bytes: &[u8]) -> Self {
        self.ops += 1;
        self.buf.extend_from_slice(bytes);
        self.encoder.reset_state();
        self.printer_align = None;
        self
    }

    // ------------------------------------------------------ QR & barcodes

    /// Native model 2 QR code, centered, error correction M, module size 6 (or smaller when
    /// the symbol would not fit the paper).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidQr`] for empty or oversized data, [`Error::SymbolTooWide`] when even
    /// module size 1 does not fit, [`Error::UnsupportedFeature`] on profiles without a QR
    /// command, [`Error::RealtimeCommandInPayload`] for data that would trigger a printer
    /// real-time command.
    pub fn qr(self, data: impl AsRef<[u8]>) -> Result<Self> {
        self.qr_with(data, QrOptions::new())
    }

    /// Native QR code with explicit options.
    ///
    /// # Errors
    ///
    /// As [`qr`](Receipt::qr), plus [`Error::InvalidQr`] for a module size outside
    /// `1..=`[`Profile::max_qr_module_size`] and [`Error::SymbolTooWide`] when the chosen
    /// module size makes the symbol (with its 4-module quiet zones) wider than the paper.
    pub fn qr_with(mut self, data: impl AsRef<[u8]>, options: QrOptions) -> Result<Self> {
        let mut cmd = Vec::new();
        barcode::encode_qr(data.as_ref(), &options, &self.profile, &mut cmd)?;
        self.block(options.alignment(), &cmd);
        Ok(self)
    }

    /// 1D barcode with default options (80 dots high, HRI below, centered, module width 3
    /// or 2 to fit the paper).
    ///
    /// # Errors
    ///
    /// [`Error::InvalidBarcode`] when `data` violates the symbology rules,
    /// [`Error::SymbolTooWide`] when the symbol does not fit the paper.
    pub fn barcode(self, data: &str, symbology: Symbology) -> Result<Self> {
        self.barcode_with(data, symbology, BarcodeOptions::new())
    }

    /// 1D barcode with explicit options.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidBarcode`] when `data` or the options are invalid,
    /// [`Error::SymbolTooWide`] when the symbol and its quiet zones are wider than the paper.
    pub fn barcode_with(
        mut self,
        data: &str,
        symbology: Symbology,
        options: BarcodeOptions,
    ) -> Result<Self> {
        let mut cmd = Vec::new();
        barcode::encode_barcode(data, symbology, &options, &self.profile, &mut cmd)?;
        self.block(options.alignment(), &cmd);
        Ok(self)
    }

    // -------------------------------------------------------------- images

    /// Prints raw pixels (luma, luma+alpha, RGB or RGBA, inferred from the length),
    /// centered and scaled to the paper width. Needs no optional dependency.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidBitmap`] or [`Error::ImageTooLarge`].
    pub fn bitmap(self, width: u32, height: u32, pixels: &[u8]) -> Result<Self> {
        let bitmap = Bitmap::new(width, height, pixels)?;
        self.bitmap_with(&bitmap, ImageOptions::new())
    }

    /// Prints a [`Bitmap`] with explicit options.
    ///
    /// # Errors
    ///
    /// [`Error::ImageTooLarge`] when the scaled image is taller than
    /// [`MAX_OUTPUT_ROWS`](crate::raster::MAX_OUTPUT_ROWS). Under [`RealtimeGuard::Safe`],
    /// pixel bytes that would spell a printer real-time command lose one dot each.
    pub fn bitmap_with(mut self, bitmap: &Bitmap<'_>, options: ImageOptions) -> Result<Self> {
        let img = raster::render(
            bitmap,
            u32::from(self.profile.dots_per_line()),
            options.max_width(),
            options.dither_override().unwrap_or(self.profile.dither()),
            options.alignment(),
        )?;
        let mut cmd = Vec::new();
        let guard = self.profile.realtime_guard();
        match options.mode_override().unwrap_or(self.profile.image_mode()) {
            ImageMode::Raster => raster::encode_raster(
                &img,
                self.profile.raster_chunk_height(),
                self.profile.max_raster_height(),
                guard,
                &mut cmd,
            )?,
            ImageMode::EscStar => {
                raster::encode_esc_star(&img, self.profile.band_feed_units(), guard, &mut cmd)?
            }
        }
        // Placement is baked into the pixels, so print with left justification.
        self.block(Align::Left, &cmd);
        Ok(self)
    }

    /// Decodes a PNG or JPEG (transparent areas print as white paper) and prints it.
    ///
    /// # Errors
    ///
    /// [`Error::ImageDecode`] for corrupt data, [`Error::ImageTooLarge`] beyond the limits.
    #[cfg(feature = "image")]
    #[cfg_attr(docsrs, doc(cfg(feature = "image")))]
    pub fn image_bytes(self, bytes: &[u8]) -> Result<Self> {
        self.image_bytes_with(bytes, ImageOptions::new())
    }

    /// [`image_bytes`](Receipt::image_bytes) with explicit options.
    ///
    /// # Errors
    ///
    /// See [`image_bytes`](Receipt::image_bytes).
    #[cfg(feature = "image")]
    #[cfg_attr(docsrs, doc(cfg(feature = "image")))]
    pub fn image_bytes_with(self, bytes: &[u8], options: ImageOptions) -> Result<Self> {
        let paper = u32::from(self.profile.dots_per_line());
        let img = raster::decode_image(bytes, paper, options.max_width())?;
        self.dynamic_image_with(&img, options)
    }

    /// Reads and prints a PNG or JPEG file.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the file cannot be read, otherwise as
    /// [`image_bytes`](Receipt::image_bytes).
    #[cfg(feature = "image")]
    #[cfg_attr(docsrs, doc(cfg(feature = "image")))]
    pub fn image_file(self, path: impl AsRef<std::path::Path>) -> Result<Self> {
        self.image_file_with(path, ImageOptions::new())
    }

    /// [`image_file`](Receipt::image_file) with explicit options.
    ///
    /// # Errors
    ///
    /// See [`image_file`](Receipt::image_file).
    #[cfg(feature = "image")]
    #[cfg_attr(docsrs, doc(cfg(feature = "image")))]
    pub fn image_file_with(
        self,
        path: impl AsRef<std::path::Path>,
        options: ImageOptions,
    ) -> Result<Self> {
        let path = path.as_ref();
        let max = raster::MAX_INPUT_PIXELS * 4 + (64 << 20);
        let len = std::fs::metadata(path)?.len();
        if len > max {
            return Err(Error::InvalidArgument(format!(
                "{} is {len} bytes, larger than any image the decoder accepts",
                path.display()
            )));
        }
        let bytes = std::fs::read(path)?;
        self.image_bytes_with(&bytes, options)
    }

    /// Prints an already decoded [`image::DynamicImage`].
    ///
    /// # Errors
    ///
    /// [`Error::ImageTooLarge`] beyond the limits.
    #[cfg(feature = "image")]
    #[cfg_attr(docsrs, doc(cfg(feature = "image")))]
    pub fn dynamic_image(self, image: &image::DynamicImage) -> Result<Self> {
        self.dynamic_image_with(image, ImageOptions::new())
    }

    /// [`dynamic_image`](Receipt::dynamic_image) with explicit options.
    ///
    /// # Errors
    ///
    /// See [`dynamic_image`](Receipt::dynamic_image).
    #[cfg(feature = "image")]
    #[cfg_attr(docsrs, doc(cfg(feature = "image")))]
    pub fn dynamic_image_with(
        self,
        image: &image::DynamicImage,
        options: ImageOptions,
    ) -> Result<Self> {
        raster::with_dynamic_image(image, |bitmap| self.bitmap_with(bitmap, options))
    }

    // ------------------------------------------------------------ helpers

    fn fail(&mut self, err: Error) {
        if self.error.is_none() {
            self.error = Some(err);
        }
    }

    fn write_encoded(&mut self, text: &str) {
        if let Err(err) = self.encoder.encode_into(text, &mut self.buf) {
            self.fail(err);
        }
    }

    /// Writes already laid-out lines, each starting a fresh line.
    fn write_lines(&mut self, lines: Vec<String>) {
        for l in lines {
            self.begin_line();
            self.write_encoded(&l);
            self.newline_raw();
        }
    }

    fn push_line(&mut self, text: &str) {
        let resolved = self.encoder.layout_text(text);
        let width = self.line_width();
        let lines = {
            let enc = &self.encoder;
            let measure = |s: &str| enc.width(s);
            if self.line_open {
                let start = self.line_cols.div_ceil(usize::from(self.style.width));
                text::wrap_from(&resolved, width, start, &measure)
            } else {
                text::wrap(&resolved, width, &measure)
            }
        };
        let mut lines = lines.into_iter();
        if self.line_open {
            if let Some(first) = lines.next() {
                self.write_encoded(&first);
                self.newline_raw();
            }
        }
        self.write_lines(lines.collect());
    }

    /// Sends the requested alignment when a new line starts and it differs from the
    /// printer's.
    fn begin_line(&mut self) {
        if !self.line_open {
            self.sync_align(self.style.align);
        }
    }

    fn sync_align(&mut self, align: Align) {
        if self.printer_align != Some(align) {
            self.buf.extend_from_slice(&[0x1B, 0x61, align.code()]);
            self.printer_align = Some(align);
        }
    }

    fn newline_raw(&mut self) {
        self.buf.push(0x0A);
        self.line_open = false;
        self.line_cols = 0;
    }

    fn end_line(&mut self) {
        if self.line_open {
            self.newline_raw();
        }
    }

    /// Emits a self-contained command block (QR, barcode, image) at a line start.
    fn block(&mut self, align: Align, cmd: &[u8]) {
        self.ops += 1;
        self.end_line();
        self.sync_align(align);
        self.buf.extend_from_slice(cmd);
        self.sync_align(self.style.align);
    }

    fn set_bold(&mut self, on: bool) {
        if self.style.bold != on {
            self.buf.extend_from_slice(&[0x1B, 0x45, u8::from(on)]);
            self.style.bold = on;
        }
    }

    fn set_size(&mut self, width: u8, height: u8) {
        if (self.style.width, self.style.height) != (width, height) {
            let n = ((width - 1) << 4) | (height - 1);
            self.buf.extend_from_slice(&[0x1D, 0x21, n]);
            self.style.width = width;
            self.style.height = height;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const INIT: [u8; 5] = [0x1B, 0x40, 0x1B, 0x52, 0x00];

    fn body(bytes: &[u8]) -> &[u8] {
        let skip = INIT.len() + DISABLE_DLE_DC4.len();
        assert_eq!(&bytes[..5], &INIT);
        &bytes[skip..]
    }

    #[test]
    fn epson_init_selects_us_charset_and_disables_dle_dc4() {
        let bytes = Receipt::new(Profile::epson_tm_80()).build().unwrap();
        assert_eq!(bytes, [&INIT[..], &DISABLE_DLE_DC4].concat());
        let bytes = Receipt::new(Profile::epson_tm_80().with_realtime_guard(RealtimeGuard::Off))
            .build()
            .unwrap();
        assert_eq!(bytes, INIT);
        let bytes = Receipt::new(Profile::generic_80()).build().unwrap();
        assert_eq!(bytes, [&INIT[..], &[0x1C, 0x2E]].concat());
    }

    #[test]
    fn style_commands_only_on_change() {
        let bytes = Receipt::new(Profile::epson_tm_80())
            .bold(false)
            .bold(true)
            .bold(true)
            .size(2, 3)
            .build()
            .unwrap();
        assert_eq!(body(&bytes), [0x1B, 0x45, 1, 0x1D, 0x21, 0x12]);
    }

    #[test]
    fn invalid_size_is_reported_by_build() {
        let r = Receipt::new(Profile::epson_tm_80()).size(9, 1).line("x");
        assert!(matches!(r.build(), Err(Error::InvalidArgument(_))));
        assert!(matches!(r.clone().build(), Err(Error::InvalidArgument(_))));
    }

    #[test]
    fn text_then_block_closes_line() {
        let bytes = Receipt::new(Profile::epson_tm_80())
            .text("a")
            .cut()
            .build()
            .unwrap();
        assert_eq!(body(&bytes), [b'a', 0x0A, 0x1D, 0x56, 0x42, 0x00]);
    }

    #[test]
    fn control_only_text_does_not_open_a_line() {
        let bytes = Receipt::new(Profile::epson_tm_80())
            .text("\u{1b}\u{7}")
            .cut()
            .build()
            .unwrap();
        assert_eq!(body(&bytes), [0x1D, 0x56, 0x42, 0x00]);
    }

    #[test]
    fn mid_line_align_applies_to_the_next_line() {
        let bytes = Receipt::new(Profile::epson_tm_80())
            .text("a")
            .align(Align::Right)
            .line("b")
            .right("c")
            .build()
            .unwrap();
        assert_eq!(body(&bytes), b"ab\n\x1ba\x02c\n");
    }

    #[test]
    fn pending_align_applies_to_lines_started_inside_text() {
        let bytes = Receipt::new(Profile::epson_tm_80())
            .text("x")
            .align(Align::Right)
            .text("\ny")
            .line("z")
            .line("a")
            .build()
            .unwrap();
        assert_eq!(body(&bytes), b"x\n\x1ba\x02yz\na\n");
    }

    #[test]
    fn drawer_requires_a_drawer_port() {
        let r = Receipt::new(Profile::sunmi_58()).open_cash_drawer(DrawerPin::Pin2);
        assert!(matches!(r.build(), Err(Error::UnsupportedFeature(_))));
        let bytes = Receipt::new(Profile::sunmi_58().with_drawer(true))
            .open_cash_drawer(DrawerPin::Pin2)
            .build()
            .unwrap();
        assert!(bytes.ends_with(&[0x1B, 0x70, 0, 25, 250]));
    }

    #[test]
    fn open_line_wraps_against_remaining_room() {
        let p = Profile::epson_tm_80().with_columns(10);
        let bytes = Receipt::new(p)
            .text("12345")
            .line("abc defgh")
            .build()
            .unwrap();
        assert_eq!(body(&bytes), b"12345abc\ndefgh\n");
    }

    #[test]
    fn debug_is_redacted() {
        let r = Receipt::new(Profile::epson_tm_80()).line("Card 4111 1111 1111 1111");
        let dbg = format!("{r:?}");
        assert!(!dbg.contains("4111"), "{dbg}");
        assert!(
            dbg.contains("byte_len") && dbg.contains("op_count: 1"),
            "{dbg}"
        );
    }

    #[test]
    fn cutter_and_buzzer_capabilities() {
        let partial = Receipt::new(Profile::xprinter_80())
            .cut_full()
            .build()
            .unwrap();
        assert!(partial.ends_with(&[0x1D, 0x56, 0x42, 0x00]));
        let none = Receipt::new(Profile::epson_tm_80().with_cutter(Cutter::None))
            .cut()
            .cut_full()
            .build()
            .unwrap();
        assert!(body(&none).is_empty());
        let star = Receipt::new(Profile::star_tsp650ii().with_buzzer(Buzzer::StarEscGsBel))
            .beep()
            .build()
            .unwrap();
        assert!(star.ends_with(&[0x1B, 0x1D, 0x07, 0x01, 0x05, 0x05]));
        let bix = Receipt::new(Profile::bixolon_srp350())
            .beep()
            .build()
            .unwrap();
        assert_eq!(bix, INIT);
    }
}
