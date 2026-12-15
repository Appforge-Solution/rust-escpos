//! Bitmap → 1-bit raster conversion and the `GS v 0` / `ESC *` image commands.
//!
//! The pipeline is: alpha-composite over white paper → luminance → aspect-preserving
//! area-average downscale to the printer width → dithering → bit packing → chunked commands.

use std::fmt;

use crate::Align;
use crate::error::{Error, Result};
use crate::realtime::{self, RealtimeGuard};

/// Largest accepted source width or height, in pixels.
pub const MAX_INPUT_DIMENSION: u32 = 16_384;
/// Largest accepted source pixel count (64 megapixels).
pub const MAX_INPUT_PIXELS: u64 = 64 * 1024 * 1024;
/// Largest printed image height in dots (about one metre of paper at 203 dpi). Checked
/// from the header dimensions before any pixel is decoded or resampled.
pub const MAX_OUTPUT_ROWS: u32 = 8_192;
/// Rows in one `ESC *` 24-dot double-density strip.
const STRIP_ROWS: usize = 24;

/// Algorithm used to reduce grey levels to black and white dots.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Dither {
    /// Error diffusion with the classic 7/16, 3/16, 5/16, 1/16 kernel. Best for photos.
    #[default]
    FloydSteinberg,
    /// Bill Atkinson's diffusion (spreads 6/8 of the error): crisper logos, lighter shading.
    Atkinson,
    /// Hard cut-off: luminance below the value prints black. Best for line art and text.
    Threshold(u8),
}

/// Which ESC/POS command transports the image.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum ImageMode {
    /// `GS v 0` raster bit image, split into bands of `raster_chunk_height` rows.
    #[default]
    Raster,
    /// Legacy `ESC *` 24-dot double-density columns, one strip per line feed.
    EscStar,
}

/// Memory layout of the pixels passed to [`Bitmap`].
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum PixelFormat {
    /// One byte of luminance per pixel.
    Luma8,
    /// Luminance + alpha.
    LumaA8,
    /// Red, green, blue.
    Rgb8,
    /// Red, green, blue, alpha (transparent pixels become white paper).
    Rgba8,
}

impl PixelFormat {
    /// Bytes per pixel.
    #[must_use]
    pub const fn channels(self) -> usize {
        match self {
            Self::Luma8 => 1,
            Self::LumaA8 => 2,
            Self::Rgb8 => 3,
            Self::Rgba8 => 4,
        }
    }
}

/// Borrowed, validated pixel buffer. Available without any optional dependency.
///
/// ```
/// use appforge_escpos::{Bitmap, PixelFormat};
///
/// let pixels = vec![0u8; 16 * 8]; // 16×8 black, one luma byte per pixel
/// let bitmap = Bitmap::new(16, 8, &pixels).unwrap();
/// assert_eq!(bitmap.format(), PixelFormat::Luma8);
/// ```
#[derive(Clone, Copy)]
pub struct Bitmap<'a> {
    width: u32,
    height: u32,
    pixels: &'a [u8],
    format: PixelFormat,
}

impl<'a> Bitmap<'a> {
    /// Wraps `pixels`, inferring the format from the buffer length
    /// (`w·h` → luma, `2·w·h` → luma+alpha, `3·w·h` → RGB, `4·w·h` → RGBA).
    ///
    /// # Errors
    ///
    /// [`Error::ImageTooLarge`] beyond the safety limits, [`Error::InvalidBitmap`] when the
    /// length matches no format.
    pub fn new(width: u32, height: u32, pixels: &'a [u8]) -> Result<Self> {
        let count = pixel_count(width, height)?;
        let format = [
            PixelFormat::Luma8,
            PixelFormat::LumaA8,
            PixelFormat::Rgb8,
            PixelFormat::Rgba8,
        ]
        .into_iter()
        .find(|f| count.checked_mul(f.channels()) == Some(pixels.len()))
        .ok_or_else(|| {
            Error::InvalidBitmap(format!(
                "{} bytes do not describe a {width}x{height} luma, luma+alpha, RGB or RGBA image",
                pixels.len()
            ))
        })?;
        Ok(Self {
            width,
            height,
            pixels,
            format,
        })
    }

    /// Wraps `pixels` with an explicit format.
    ///
    /// # Errors
    ///
    /// [`Error::ImageTooLarge`] beyond the safety limits, [`Error::InvalidBitmap`] when
    /// `pixels.len() != width × height × channels`.
    pub fn with_format(
        width: u32,
        height: u32,
        pixels: &'a [u8],
        format: PixelFormat,
    ) -> Result<Self> {
        let count = pixel_count(width, height)?;
        if count.checked_mul(format.channels()) != Some(pixels.len()) {
            return Err(Error::InvalidBitmap(format!(
                "expected {} bytes for {width}x{height} {format:?}, got {}",
                count.saturating_mul(format.channels()),
                pixels.len()
            )));
        }
        Ok(Self {
            width,
            height,
            pixels,
            format,
        })
    }

    /// Width in pixels.
    #[must_use]
    pub fn width(&self) -> u32 {
        self.width
    }

    /// Height in pixels.
    #[must_use]
    pub fn height(&self) -> u32 {
        self.height
    }

    /// Pixel layout.
    #[must_use]
    pub fn format(&self) -> PixelFormat {
        self.format
    }

    /// Paper luminance (0 = black, 255 = white) of pixel `i`, composited over white.
    fn luma(&self, i: usize) -> u8 {
        let c = self.format.channels();
        let p = &self.pixels[i * c..i * c + c];
        let (l, a) = match self.format {
            PixelFormat::Luma8 => (u32::from(p[0]), 255),
            PixelFormat::LumaA8 => (u32::from(p[0]), u32::from(p[1])),
            PixelFormat::Rgb8 => (rec601(p[0], p[1], p[2]), 255),
            PixelFormat::Rgba8 => (rec601(p[0], p[1], p[2]), u32::from(p[3])),
        };
        let v = (l * a + 255 * (255 - a) + 127) / 255;
        u8::try_from(v).unwrap_or(u8::MAX)
    }
}

/// Shows dimensions and format only, never pixel bytes.
impl fmt::Debug for Bitmap<'_> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Bitmap")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("format", &self.format)
            .field("byte_len", &self.pixels.len())
            .finish()
    }
}

fn rec601(r: u8, g: u8, b: u8) -> u32 {
    (299 * u32::from(r) + 587 * u32::from(g) + 114 * u32::from(b) + 500) / 1000
}

pub(crate) fn check_dimensions(width: u32, height: u32) -> Result<()> {
    if width == 0 || height == 0 {
        return Err(Error::InvalidBitmap(format!(
            "image dimensions must be non-zero, got {width}x{height}"
        )));
    }
    if width > MAX_INPUT_DIMENSION
        || height > MAX_INPUT_DIMENSION
        || u64::from(width) * u64::from(height) > MAX_INPUT_PIXELS
    {
        return Err(Error::ImageTooLarge { width, height });
    }
    Ok(())
}

fn pixel_count(width: u32, height: u32) -> Result<usize> {
    check_dimensions(width, height)?;
    usize::try_from(u64::from(width) * u64::from(height))
        .map_err(|_| Error::ImageTooLarge { width, height })
}

/// Per-image settings. Unset fields fall back to the active [`Profile`](crate::Profile).
///
/// ```
/// use appforge_escpos::{Align, Dither, ImageMode, ImageOptions};
///
/// let opts = ImageOptions::new()
///     .max_width_dots(256)
///     .dither(Dither::Threshold(140))
///     .mode(ImageMode::EscStar)
///     .align(Align::Left);
/// # let _ = opts;
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ImageOptions {
    max_width_dots: Option<u32>,
    dither: Option<Dither>,
    mode: Option<ImageMode>,
    align: Align,
}

impl Default for ImageOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl ImageOptions {
    /// Centered, full-width, profile dithering and image mode.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            max_width_dots: None,
            dither: None,
            mode: None,
            align: Align::Center,
        }
    }

    /// Caps the printed width (never wider than the paper). Images are never upscaled.
    #[must_use]
    pub const fn max_width_dots(mut self, dots: u32) -> Self {
        self.max_width_dots = Some(dots);
        self
    }

    /// Overrides the profile's dithering algorithm.
    #[must_use]
    pub const fn dither(mut self, dither: Dither) -> Self {
        self.dither = Some(dither);
        self
    }

    /// Overrides the profile's image command.
    #[must_use]
    pub const fn mode(mut self, mode: ImageMode) -> Self {
        self.mode = Some(mode);
        self
    }

    /// Horizontal placement (implemented by padding with white, so it works on every model).
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub(crate) const fn max_width(&self) -> Option<u32> {
        self.max_width_dots
    }

    pub(crate) const fn dither_override(&self) -> Option<Dither> {
        self.dither
    }

    pub(crate) const fn mode_override(&self) -> Option<ImageMode> {
        self.mode
    }

    pub(crate) const fn alignment(&self) -> Align {
        self.align
    }
}

/// A packed 1-bit image: rows MSB-first, `1` = black dot.
#[derive(Clone, PartialEq, Eq)]
pub(crate) struct MonoImage {
    pub width: usize,
    pub height: usize,
    pub data: Vec<u8>,
}

impl fmt::Debug for MonoImage {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("MonoImage")
            .field("width", &self.width)
            .field("height", &self.height)
            .field("byte_len", &self.data.len())
            .finish()
    }
}

impl MonoImage {
    pub fn bytes_per_row(&self) -> usize {
        self.width.div_ceil(8)
    }

    fn get(&self, x: usize, y: usize) -> bool {
        self.data[y * self.bytes_per_row() + x / 8] & (0x80 >> (x % 8)) != 0
    }
}

/// Renders `bitmap` to a 1-bit image at most `paper_dots` wide, placed per `align`.
pub(crate) fn render(
    bitmap: &Bitmap<'_>,
    paper_dots: u32,
    max_width: Option<u32>,
    dither: Dither,
    align: Align,
) -> Result<MonoImage> {
    let (sw, sh) = (bitmap.width as usize, bitmap.height as usize);
    let (tw, th) = output_size(bitmap.width, bitmap.height, paper_dots, max_width)?;

    // Horizontal pass: one source row at a time keeps memory at O(sh × tw).
    let mut row_in = vec![0f32; sw];
    let mut horiz = vec![0f32; sh * tw];
    for y in 0..sh {
        for (x, v) in row_in.iter_mut().enumerate() {
            *v = f32::from(bitmap.luma(y * sw + x));
        }
        resample(&row_in, &mut horiz[y * tw..(y + 1) * tw]);
    }
    // Vertical pass, column by column.
    let mut grey = vec![0f32; tw * th];
    let mut col_in = vec![0f32; sh];
    let mut col_out = vec![0f32; th];
    for x in 0..tw {
        for (y, v) in col_in.iter_mut().enumerate() {
            *v = horiz[y * tw + x];
        }
        resample(&col_in, &mut col_out);
        for (y, v) in col_out.iter().enumerate() {
            grey[y * tw + x] = *v;
        }
    }

    let canvas = match align {
        Align::Left => tw,
        Align::Center | Align::Right => (paper_dots as usize).max(tw),
    };
    let offset = match align {
        Align::Left => 0,
        Align::Center => (canvas - tw) / 2,
        Align::Right => canvas - tw,
    };
    Ok(dither_into(&mut grey, tw, th, canvas, offset, dither))
}

/// Printed `(width, height)` in dots of a `width × height` source scaled to fit
/// `paper_dots` (and `max_width`), never upscaled.
///
/// # Errors
///
/// [`Error::ImageTooLarge`] when the printed height exceeds [`MAX_OUTPUT_ROWS`].
pub(crate) fn output_size(
    width: u32,
    height: u32,
    paper_dots: u32,
    max_width: Option<u32>,
) -> Result<(usize, usize)> {
    check_dimensions(width, height)?;
    let (sw, sh) = (u64::from(width), u64::from(height));
    let limit = u64::from(max_width.map_or(paper_dots, |m| m.min(paper_dots)).max(1));
    let tw = sw.min(limit);
    let th = if tw == sw {
        sh
    } else {
        ((sh * tw + sw / 2) / sw).max(1)
    };
    if th > u64::from(MAX_OUTPUT_ROWS) {
        return Err(Error::ImageTooLarge { width, height });
    }
    // Both values are bounded by MAX_INPUT_DIMENSION.
    Ok((
        usize::try_from(tw).unwrap_or(usize::MAX),
        usize::try_from(th).unwrap_or(usize::MAX),
    ))
}

/// Area-average resampling of one line (`dst.len() <= src.len()`).
fn resample(src: &[f32], dst: &mut [f32]) {
    if src.len() == dst.len() {
        dst.copy_from_slice(src);
        return;
    }
    let scale = src.len() as f64 / dst.len() as f64;
    for (i, out) in dst.iter_mut().enumerate() {
        let start = i as f64 * scale;
        let end = start + scale;
        let mut acc = 0f64;
        let mut j = start.floor() as usize;
        while (j as f64) < end && j < src.len() {
            let lo = start.max(j as f64);
            let hi = end.min(j as f64 + 1.0);
            acc += f64::from(src[j]) * (hi - lo);
            j += 1;
        }
        *out = (acc / scale) as f32;
    }
}

fn dither_into(
    grey: &mut [f32],
    w: usize,
    h: usize,
    canvas: usize,
    offset: usize,
    dither: Dither,
) -> MonoImage {
    let bpr = canvas.div_ceil(8);
    let mut data = vec![0u8; bpr * h];
    let mut set = |x: usize, y: usize| {
        let cx = x + offset;
        data[y * bpr + cx / 8] |= 0x80 >> (cx % 8);
    };
    match dither {
        Dither::Threshold(t) => {
            for y in 0..h {
                for x in 0..w {
                    if grey[y * w + x] < f32::from(t) {
                        set(x, y);
                    }
                }
            }
        }
        Dither::FloydSteinberg | Dither::Atkinson => {
            let kernel: &[(isize, usize, f32)] = if dither == Dither::Atkinson {
                &[
                    (1, 0, 0.125),
                    (2, 0, 0.125),
                    (-1, 1, 0.125),
                    (0, 1, 0.125),
                    (1, 1, 0.125),
                    (0, 2, 0.125),
                ]
            } else {
                &[
                    (1, 0, 7.0 / 16.0),
                    (-1, 1, 3.0 / 16.0),
                    (0, 1, 5.0 / 16.0),
                    (1, 1, 1.0 / 16.0),
                ]
            };
            for y in 0..h {
                for x in 0..w {
                    let old = grey[y * w + x].clamp(0.0, 255.0);
                    let black = old < 128.0;
                    if black {
                        set(x, y);
                    }
                    let err = old - if black { 0.0 } else { 255.0 };
                    for &(dx, dy, f) in kernel {
                        let (nx, ny) = (x as isize + dx, y + dy);
                        if nx >= 0 && (nx as usize) < w && ny < h {
                            grey[ny * w + nx as usize] += err * f;
                        }
                    }
                }
            }
        }
    }
    MonoImage {
        width: canvas,
        height: h,
        data,
    }
}

/// Whether a `GS v 0` band height would put `10 04`, `10 05` or `10 14` in `yL yH`.
const fn band_height_is_hazard(rows: usize) -> bool {
    rows & 0xFF == 0x10 && matches!(rows >> 8, 0x04 | 0x05 | 0x14)
}

fn guard_error(what: &str) -> Error {
    Error::RealtimeCommandInPayload(format!(
        "{what} header would contain a DLE real-time command; use a different paper width"
    ))
}

/// `GS v 0 m xL xH yL yH d…` bands of at most `chunk` rows (never more than `max_rows`).
///
/// With [`RealtimeGuard::Safe`], band heights never spell a real-time command and pixel
/// bytes that would are neutralised by clearing one dot.
pub(crate) fn encode_raster(
    img: &MonoImage,
    chunk: Option<u16>,
    max_rows: u16,
    guard: RealtimeGuard,
    out: &mut Vec<u8>,
) -> Result<()> {
    let safe = guard == RealtimeGuard::Safe;
    let bpr = img.bytes_per_row();
    let max_rows = usize::from(max_rows.max(1));
    let chunk = chunk.map_or(img.height, usize::from).clamp(1, max_rows);
    let mut cmd = Vec::with_capacity(img.data.len() + 8 * img.height.div_ceil(chunk));
    let mut y = 0;
    while y < img.height {
        let mut rows = chunk.min(img.height - y);
        if safe && band_height_is_hazard(rows) {
            rows -= 1;
        }
        cmd.extend_from_slice(&[0x1D, 0x76, 0x30, 0x00]);
        push_u16(&mut cmd, bpr);
        push_u16(&mut cmd, rows);
        let start = cmd.len();
        cmd.extend_from_slice(&img.data[y * bpr..(y + rows) * bpr]);
        if safe {
            let prev = cmd[start - 1];
            realtime::defuse_pixels(&mut cmd[start..], prev);
        }
        y += rows;
    }
    if safe && realtime::find(&cmd).is_some() {
        return Err(guard_error("GS v 0"));
    }
    out.extend_from_slice(&cmd);
    Ok(())
}

/// `ESC 3 n` (`band_feed_units`: one 24-dot band in the printer's `ESC 3` motion units),
/// then per 24-row strip `ESC * 33 nL nH d…` + `LF`, then `ESC 2` to restore the default
/// line spacing.
pub(crate) fn encode_esc_star(
    img: &MonoImage,
    band_feed_units: u8,
    guard: RealtimeGuard,
    out: &mut Vec<u8>,
) -> Result<()> {
    let safe = guard == RealtimeGuard::Safe;
    let mut cmd = vec![0x1B, 0x33, band_feed_units];
    let mut top = 0;
    while top < img.height {
        cmd.extend_from_slice(&[0x1B, 0x2A, 33]);
        push_u16(&mut cmd, img.width);
        let start = cmd.len();
        for x in 0..img.width {
            for band in 0..3 {
                let mut byte = 0u8;
                for bit in 0..8 {
                    let y = top + band * 8 + bit;
                    if y < img.height && img.get(x, y) {
                        byte |= 0x80 >> bit;
                    }
                }
                cmd.push(byte);
            }
        }
        if safe {
            let prev = cmd[start - 1];
            realtime::defuse_pixels(&mut cmd[start..], prev);
        }
        cmd.push(0x0A);
        top += STRIP_ROWS;
    }
    cmd.extend_from_slice(&[0x1B, 0x32]);
    if safe && realtime::find(&cmd).is_some() {
        return Err(guard_error("ESC *"));
    }
    out.extend_from_slice(&cmd);
    Ok(())
}

fn push_u16(out: &mut Vec<u8>, v: usize) {
    let v = u16::try_from(v).unwrap_or(u16::MAX);
    out.extend_from_slice(&v.to_le_bytes());
}

/// Decodes PNG or JPEG bytes with dimension and allocation limits. The printed size is
/// checked against [`MAX_OUTPUT_ROWS`] from the header, before any pixel is decoded.
#[cfg(feature = "image")]
pub(crate) fn decode_image(
    bytes: &[u8],
    paper_dots: u32,
    max_width: Option<u32>,
) -> Result<image::DynamicImage> {
    use image::ImageReader;
    use std::io::Cursor;

    let decode_err = |e: image::ImageError| Error::ImageDecode(e.to_string());
    let (w, h) = ImageReader::new(Cursor::new(bytes))
        .with_guessed_format()?
        .into_dimensions()
        .map_err(decode_err)?;
    output_size(w, h, paper_dots, max_width)?;
    let mut reader = ImageReader::new(Cursor::new(bytes)).with_guessed_format()?;
    let mut limits = image::Limits::default();
    limits.max_image_width = Some(MAX_INPUT_DIMENSION);
    limits.max_image_height = Some(MAX_INPUT_DIMENSION);
    limits.max_alloc = Some(MAX_INPUT_PIXELS * 4 + (64 << 20));
    reader.limits(limits);
    reader.decode().map_err(decode_err)
}

/// Borrows a decoded image as a [`Bitmap`] without copying when the layout allows it.
#[cfg(feature = "image")]
pub(crate) fn with_dynamic_image<T>(
    img: &image::DynamicImage,
    f: impl FnOnce(&Bitmap<'_>) -> Result<T>,
) -> Result<T> {
    use image::DynamicImage as D;
    let (w, h) = (img.width(), img.height());
    check_dimensions(w, h)?;
    match img {
        D::ImageLuma8(b) => f(&Bitmap::with_format(w, h, b.as_raw(), PixelFormat::Luma8)?),
        D::ImageLumaA8(b) => f(&Bitmap::with_format(w, h, b.as_raw(), PixelFormat::LumaA8)?),
        D::ImageRgb8(b) => f(&Bitmap::with_format(w, h, b.as_raw(), PixelFormat::Rgb8)?),
        D::ImageRgba8(b) => f(&Bitmap::with_format(w, h, b.as_raw(), PixelFormat::Rgba8)?),
        other => {
            let rgba = other.to_rgba8();
            f(&Bitmap::with_format(
                w,
                h,
                rgba.as_raw(),
                PixelFormat::Rgba8,
            )?)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn transparent_pixels_are_white_paper() {
        let px = [0, 0, 0, 0, 0, 0, 0, 255];
        let bmp = Bitmap::new(2, 1, &px).unwrap();
        assert_eq!(bmp.format(), PixelFormat::Rgba8);
        assert_eq!(bmp.luma(0), 255);
        assert_eq!(bmp.luma(1), 0);
    }

    #[test]
    fn downscale_preserves_aspect() {
        let px = vec![0u8; 1000 * 500];
        let bmp = Bitmap::new(1000, 500, &px).unwrap();
        let img = render(&bmp, 384, None, Dither::Threshold(128), Align::Left).unwrap();
        assert_eq!((img.width, img.height), (384, 192));
        assert!(img.data.iter().all(|&b| b == 0xFF));
    }

    #[test]
    fn floyd_steinberg_mid_grey_is_half_black() {
        let px = vec![128u8; 64 * 64];
        let bmp = Bitmap::new(64, 64, &px).unwrap();
        for d in [Dither::FloydSteinberg, Dither::Atkinson] {
            let img = render(&bmp, 384, None, d, Align::Left).unwrap();
            let black: u32 = img.data.iter().map(|b| b.count_ones()).sum();
            assert!((1500..2600).contains(&black), "{d:?}: {black}");
        }
    }

    #[test]
    fn center_padding() {
        let px = vec![0u8; 8];
        let bmp = Bitmap::new(8, 1, &px).unwrap();
        let img = render(&bmp, 32, None, Dither::Threshold(128), Align::Center).unwrap();
        assert_eq!(img.data, vec![0x00, 0x0F, 0xF0, 0x00]);
        let img = render(&bmp, 32, None, Dither::Threshold(128), Align::Right).unwrap();
        assert_eq!(img.data, vec![0x00, 0x00, 0x00, 0xFF]);
    }

    #[test]
    fn rejects_bad_buffers() {
        assert!(matches!(
            Bitmap::new(3, 3, &[0; 10]),
            Err(Error::InvalidBitmap(_))
        ));
        assert!(matches!(
            Bitmap::new(0, 3, &[]),
            Err(Error::InvalidBitmap(_))
        ));
        assert!(matches!(
            Bitmap::new(MAX_INPUT_DIMENSION + 1, 1, &[]),
            Err(Error::ImageTooLarge { .. })
        ));
    }

    #[test]
    fn debug_never_shows_pixels() {
        let px = [0x10u8, 0x14, 0x01, 0x00];
        let bmp = Bitmap::new(4, 1, &px).unwrap();
        let dbg = format!("{bmp:?}");
        assert!(
            dbg.contains("byte_len: 4") && !dbg.contains("pixels"),
            "{dbg}"
        );
    }

    #[test]
    fn band_heights_avoid_realtime_headers() {
        let img = MonoImage {
            width: 8,
            height: 1100,
            data: vec![0; 1100],
        };
        let mut out = Vec::new();
        encode_raster(&img, None, 2303, RealtimeGuard::Safe, &mut out).unwrap();
        assert!(!realtime::contains_realtime_command(&out));
        let img = MonoImage {
            width: 8,
            height: 1040,
            data: vec![0; 1040],
        };
        let mut out = Vec::new();
        encode_raster(&img, None, 2303, RealtimeGuard::Safe, &mut out).unwrap();
        assert!(!realtime::contains_realtime_command(&out));
        assert_eq!(&out[..8], &[0x1D, b'v', b'0', 0, 1, 0, 0x0F, 0x04]);
        let mut out = Vec::new();
        encode_raster(&img, Some(256), 100, RealtimeGuard::Off, &mut out).unwrap();
        assert_eq!(&out[..8], &[0x1D, b'v', b'0', 0, 1, 0, 100, 0]);
    }
}
