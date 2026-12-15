//! Native QR codes (Epson `GS ( k` model 2 or Star `ESC GS y`) and 1D barcodes (`GS k`,
//! function B), with physical-width and real-time-command validation.

use crate::Align;
use crate::encoding::is_bidi_control;
use crate::error::{Error, Result};
use crate::profile::{Profile, QrCommandFamily};
use crate::realtime::{self, RealtimeGuard};

/// Data codewords per version (1..=40) for error correction L, M, Q, H (ISO/IEC 18004).
const QR_DATA_CODEWORDS: [[u16; 4]; 40] = [
    [19, 16, 13, 9],
    [34, 28, 22, 16],
    [55, 44, 34, 26],
    [80, 64, 48, 36],
    [108, 86, 62, 46],
    [136, 108, 76, 60],
    [156, 124, 88, 66],
    [194, 154, 110, 86],
    [232, 182, 132, 100],
    [274, 216, 154, 122],
    [324, 254, 180, 140],
    [370, 290, 206, 158],
    [428, 334, 244, 180],
    [461, 365, 261, 197],
    [523, 415, 295, 223],
    [589, 453, 325, 253],
    [647, 507, 367, 283],
    [721, 563, 397, 313],
    [795, 627, 445, 341],
    [861, 669, 485, 385],
    [932, 714, 512, 406],
    [1006, 782, 568, 442],
    [1094, 860, 614, 464],
    [1174, 914, 664, 514],
    [1276, 1000, 718, 538],
    [1370, 1062, 754, 596],
    [1468, 1128, 808, 628],
    [1531, 1193, 871, 661],
    [1631, 1267, 911, 701],
    [1735, 1373, 985, 745],
    [1843, 1455, 1033, 793],
    [1955, 1541, 1115, 845],
    [2071, 1631, 1171, 901],
    [2191, 1725, 1231, 961],
    [2306, 1812, 1286, 986],
    [2434, 1914, 1354, 1054],
    [2566, 1992, 1426, 1096],
    [2702, 2102, 1502, 1142],
    [2812, 2216, 1582, 1222],
    [2956, 2334, 1666, 1276],
];

/// Quiet zone on each side of a QR code, in modules.
const QR_QUIET_MODULES: u32 = 4;
/// Quiet zone on each side of a 1D barcode, in narrow modules (EAN/UPC use their own).
const BARCODE_QUIET_MODULES: u32 = 10;

/// QR error-correction level (share of codewords that may be damaged).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum QrErrorCorrection {
    /// ~7 %.
    Low,
    /// ~15 %. The default.
    #[default]
    Medium,
    /// ~25 %.
    Quartile,
    /// ~30 %. Use when printing a logo over the code or on low-quality paper.
    High,
}

impl QrErrorCorrection {
    const fn code(self) -> u8 {
        match self {
            Self::Low => 48,
            Self::Medium => 49,
            Self::Quartile => 50,
            Self::High => 51,
        }
    }

    const fn index(self) -> usize {
        match self {
            Self::Low => 0,
            Self::Medium => 1,
            Self::Quartile => 2,
            Self::High => 3,
        }
    }
}

/// QR code settings.
///
/// ```
/// use appforge_escpos::{QrErrorCorrection, QrOptions};
/// let opts = QrOptions::new().module_size(8).error_correction(QrErrorCorrection::High);
/// # let _ = opts;
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QrOptions {
    module_size: Option<u8>,
    error_correction: QrErrorCorrection,
    align: Align,
}

impl Default for QrOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl QrOptions {
    /// Automatic module size (6 dots, or the largest that fits the paper and the
    /// printer's limit), error correction M, centered.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            module_size: None,
            error_correction: QrErrorCorrection::Medium,
            align: Align::Center,
        }
    }

    /// Dots per module: `1..=16` on Epson, up to 8 on Star and 7 on Bixolon (see
    /// [`Profile::max_qr_module_size`]). An explicit size that makes the symbol wider than
    /// the paper is an error instead of being shrunk.
    #[must_use]
    pub const fn module_size(mut self, dots: u8) -> Self {
        self.module_size = Some(dots);
        self
    }

    /// Error-correction level.
    #[must_use]
    pub const fn error_correction(mut self, level: QrErrorCorrection) -> Self {
        self.error_correction = level;
        self
    }

    /// Horizontal placement (via `ESC a`).
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub(crate) const fn alignment(&self) -> Align {
        self.align
    }
}

/// Smallest QR version (1..=40) that holds `data` in a single segment of its densest mode.
fn qr_version(data: &[u8], level: QrErrorCorrection) -> Option<u32> {
    let n = data.len();
    let (bits, counts): (usize, [usize; 3]) = if data.iter().all(u8::is_ascii_digit) {
        (10 * (n / 3) + [0, 4, 7][n % 3], [10, 12, 14])
    } else if data
        .iter()
        .all(|b| b"0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ $%*+-./:".contains(b))
    {
        (11 * (n / 2) + 6 * (n % 2), [9, 11, 13])
    } else {
        (8 * n, [8, 16, 16])
    };
    (1u32..=40).find(|&v| {
        let count_bits = counts[match v {
            1..=9 => 0,
            10..=26 => 1,
            _ => 2,
        }];
        let capacity = usize::from(QR_DATA_CODEWORDS[(v - 1) as usize][level.index()]) * 8;
        4 + count_bits + bits <= capacity
    })
}

/// Rejects QR data that a printer, a scanner's keyboard wedge or a log viewer could
/// interpret as control: C0 controls other than `\t`, `\n`, `\r`, `DEL`, C1 controls and
/// Unicode bidirectional controls. Valid UTF-8 is checked per character (so multi-byte
/// letters such as `€` = `E2 82 AC` stay allowed); other data per byte, where
/// `0x80..=0x9F` are the ISO 8859 C1 controls.
fn validate_qr_data(data: &[u8]) -> Result<()> {
    let control = |code: u32| matches!(code, 0x00..=0x08 | 0x0B | 0x0C | 0x0E..=0x1F | 0x7F..=0x9F);
    let reject = |code: u32, at: usize| {
        Error::InvalidQr(format!(
            "control character U+{code:04X} at byte offset {at} is not allowed in QR data"
        ))
    };
    if let Ok(text) = std::str::from_utf8(data) {
        for (at, ch) in text.char_indices() {
            if is_bidi_control(ch) {
                return Err(Error::ForbiddenCharacter(ch));
            }
            if control(u32::from(ch)) {
                return Err(reject(u32::from(ch), at));
            }
        }
    } else if let Some(at) = data.iter().position(|&b| control(u32::from(b))) {
        return Err(reject(u32::from(data[at]), at));
    }
    Ok(())
}

/// Appends QR commands for `data` in the profile's command family.
pub(crate) fn encode_qr(
    data: &[u8],
    opts: &QrOptions,
    profile: &Profile,
    out: &mut Vec<u8>,
) -> Result<()> {
    let family = profile.qr_command_family();
    if family == QrCommandFamily::Unsupported {
        return Err(Error::UnsupportedFeature(format!(
            "no verified QR command for profile {:?}; set one with with_qr_command_family",
            profile.name()
        )));
    }
    if data.is_empty() {
        return Err(Error::InvalidQr("data must not be empty".into()));
    }
    validate_qr_data(data)?;
    let max_module = profile.max_qr_module_size();
    if let Some(size) = opts.module_size {
        if !(1..=max_module).contains(&size) {
            return Err(Error::InvalidQr(format!(
                "module size must be 1..={max_module} on this printer, got {size}"
            )));
        }
    }
    let Some(version) = qr_version(data, opts.error_correction) else {
        return Err(Error::InvalidQr(format!(
            "{} bytes exceed the version 40 capacity at error correction {:?}",
            data.len(),
            opts.error_correction
        )));
    };
    let modules = 17 + 4 * version + 2 * QR_QUIET_MODULES;
    let available = profile.dots_per_line();
    let fits = |size: u8| modules * u32::from(size) <= u32::from(available);
    let module_size = match opts.module_size {
        Some(size) if fits(size) => size,
        Some(size) => {
            return Err(Error::SymbolTooWide {
                required: modules * u32::from(size),
                available,
            });
        }
        None => (1..=max_module.min(6))
            .rev()
            .find(|&s| fits(s))
            .ok_or(Error::SymbolTooWide {
                required: modules,
                available,
            })?,
    };
    let mut cmd = Vec::with_capacity(data.len() + 40);
    match family {
        QrCommandFamily::EpsonGsParenK => {
            // Function 165: select model 2.
            cmd.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x04, 0x00, 0x31, 0x41, 0x32, 0x00]);
            // Function 167: module size.
            cmd.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x03, 0x00, 0x31, 0x43, module_size]);
            // Function 169: error-correction level.
            cmd.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x03, 0x00, 0x31, 0x45]);
            cmd.push(opts.error_correction.code());
            // Function 180: store data, pL pH = len + 3 (little endian).
            let stored = u16::try_from(data.len() + 3)
                .map_err(|_| Error::InvalidQr("data too long".into()))?
                .to_le_bytes();
            cmd.extend_from_slice(&[0x1D, 0x28, 0x6B, stored[0], stored[1], 0x31, 0x50, 0x30]);
            cmd.extend_from_slice(data);
            // Function 181: print the stored symbol.
            cmd.extend_from_slice(&[0x1D, 0x28, 0x6B, 0x03, 0x00, 0x31, 0x51, 0x30]);
        }
        QrCommandFamily::StarEscGsY => {
            let level = u8::try_from(opts.error_correction.index()).unwrap_or(1);
            // ESC GS y S 0 n: model 2; S 1 n: error correction; S 2 n: cell size.
            cmd.extend_from_slice(&[0x1B, 0x1D, 0x79, 0x53, 0x30, 0x02]);
            cmd.extend_from_slice(&[0x1B, 0x1D, 0x79, 0x53, 0x31, level]);
            cmd.extend_from_slice(&[0x1B, 0x1D, 0x79, 0x53, 0x32, module_size]);
            // ESC GS y D 1 m nL nH d...: store data with automatic mode analysis.
            let len = u16::try_from(data.len())
                .map_err(|_| Error::InvalidQr("data too long".into()))?
                .to_le_bytes();
            cmd.extend_from_slice(&[0x1B, 0x1D, 0x79, 0x44, 0x31, 0x00, len[0], len[1]]);
            cmd.extend_from_slice(data);
            // ESC GS y P: print.
            cmd.extend_from_slice(&[0x1B, 0x1D, 0x79, 0x50]);
        }
        QrCommandFamily::Unsupported => {
            return Err(Error::UnsupportedFeature("no QR command family".into()));
        }
    }
    if profile.realtime_guard() == RealtimeGuard::Safe {
        if let Some(at) = realtime::find(&cmd) {
            return Err(Error::RealtimeCommandInPayload(format!(
                "QR command bytes {:02X} {:02X} at offset {at} would be executed as a \
                 DLE real-time command; QR data containing 10 04, 10 05 or 10 14, or whose \
                 length field spells one (Epson: 1037 or 1293 bytes), cannot be printed \
                 safely; change the payload length by one byte",
                cmd[at],
                cmd[at + 1]
            )));
        }
    }
    out.extend_from_slice(&cmd);
    Ok(())
}

/// 1D barcode symbologies supported through `GS k` function B.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum Symbology {
    /// UPC-A: 11 digits (printer adds the check digit) or 12 digits (check digit verified).
    UpcA,
    /// EAN-13: 12 digits or 13 digits with a valid check digit.
    Ean13,
    /// EAN-8: 7 digits or 8 digits with a valid check digit.
    Ean8,
    /// Code 39: `0-9 A-Z space $ % + - . /`. The printer adds the start/stop `*`; a payload
    /// already wrapped in one pair (`*ABC*`) is accepted and unwrapped.
    Code39,
    /// Interleaved 2 of 5: an even number of digits.
    Itf,
    /// Code 128: printable ASCII. All-digit data of even length and at least 4 digits uses
    /// the dense code set C (except digit pairs that would spell a real-time command,
    /// which switch to code set B); everything else uses code set B.
    Code128,
}

impl Symbology {
    /// Upper-case name used in messages and previews, e.g. `"CODE128"`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::UpcA => "UPC-A",
            Self::Ean13 => "EAN13",
            Self::Ean8 => "EAN8",
            Self::Code39 => "CODE39",
            Self::Itf => "ITF",
            Self::Code128 => "CODE128",
        }
    }

    pub(crate) const fn code(self) -> u8 {
        match self {
            Self::UpcA => 65,
            Self::Ean13 => 67,
            Self::Ean8 => 68,
            Self::Code39 => 69,
            Self::Itf => 70,
            Self::Code128 => 73,
        }
    }

    pub(crate) fn from_code(code: u8) -> Option<Self> {
        Some(match code {
            65 => Self::UpcA,
            67 => Self::Ean13,
            68 => Self::Ean8,
            69 => Self::Code39,
            70 => Self::Itf,
            73 => Self::Code128,
            _ => return None,
        })
    }
}

impl std::fmt::Display for Symbology {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

/// Where the human-readable interpretation (the digits) is printed.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum HriPosition {
    /// No text.
    None,
    /// Above the bars.
    Above,
    /// Below the bars. The default.
    #[default]
    Below,
    /// Above and below.
    Both,
}

/// 1D barcode settings.
///
/// ```
/// use appforge_escpos::{BarcodeOptions, HriPosition};
/// let opts = BarcodeOptions::new().height(100).module_width(2).hri(HriPosition::None);
/// # let _ = opts;
/// ```
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BarcodeOptions {
    height: u8,
    module_width: Option<u8>,
    hri: HriPosition,
    align: Align,
}

impl Default for BarcodeOptions {
    fn default() -> Self {
        Self::new()
    }
}

impl BarcodeOptions {
    /// Height 80 dots, automatic module width (3, or 2 when 3 is too wide for the paper),
    /// HRI below, centered.
    #[must_use]
    pub const fn new() -> Self {
        Self {
            height: 80,
            module_width: None,
            hri: HriPosition::Below,
            align: Align::Center,
        }
    }

    /// Bar height in dots, `1..=255`.
    #[must_use]
    pub const fn height(mut self, dots: u8) -> Self {
        self.height = dots;
        self
    }

    /// Narrow bar width in dots, `2..=6`. An explicit width that makes the symbol wider
    /// than the paper is an error instead of being reduced.
    #[must_use]
    pub const fn module_width(mut self, dots: u8) -> Self {
        self.module_width = Some(dots);
        self
    }

    /// HRI text position.
    #[must_use]
    pub const fn hri(mut self, position: HriPosition) -> Self {
        self.hri = position;
        self
    }

    /// Horizontal placement (via `ESC a`).
    #[must_use]
    pub const fn align(mut self, align: Align) -> Self {
        self.align = align;
        self
    }

    pub(crate) const fn alignment(&self) -> Align {
        self.align
    }
}

/// Printed width in dots of `payload`, quiet zones included, for narrow/module width `n`
/// and wide-bar width `w` (Code 39 and ITF, from [`Profile::barcode_wide_dots`]).
fn barcode_dots(symbology: Symbology, payload: &[u8], n: u32, w: u32) -> u32 {
    let len = u32::try_from(payload.len()).unwrap_or(u32::MAX);
    let quiet = 2 * BARCODE_QUIET_MODULES * n;
    match symbology {
        // 95 modules + quiet zones of 11/7 (EAN-13) or 9/9 (UPC-A) modules.
        Symbology::Ean13 | Symbology::UpcA => 113 * n,
        // 67 modules + 7/7 quiet zone.
        Symbology::Ean8 => 81 * n,
        // Start + data + stop, each 6 narrow + 3 wide elements + a narrow gap.
        Symbology::Code39 => (len + 2).saturating_mul(7 * n + 3 * w) + quiet,
        // Start (4 narrow), per digit 2 wide + 3 narrow, stop (wide + 2 narrow).
        Symbology::Itf => 4 * n + len.saturating_mul(2 * w + 3 * n) + w + 2 * n + quiet,
        Symbology::Code128 => {
            // Count symbols: `{X` switch codes and `{{` escapes are one symbol each.
            let mut symbols = 1u32; // check symbol
            let mut i = 0;
            while i < payload.len() {
                i += if payload[i] == b'{' { 2 } else { 1 };
                symbols += 1;
            }
            (symbols * 11 + 13) * n + quiet
        }
    }
}

/// Appends `GS h`, `GS w`, `GS H` and `GS k m n d…` for `data`.
pub(crate) fn encode_barcode(
    data: &str,
    symbology: Symbology,
    opts: &BarcodeOptions,
    profile: &Profile,
    out: &mut Vec<u8>,
) -> Result<()> {
    let fail = |reason: String| Error::InvalidBarcode { symbology, reason };
    if opts.height == 0 {
        return Err(fail("height must be 1..=255 dots".into()));
    }
    if let Some(width) = opts.module_width {
        if !(2..=6).contains(&width) {
            return Err(fail(format!(
                "module width must be 2..=6 dots, got {width}"
            )));
        }
    }
    let payload = payload(data, symbology).map_err(fail)?;
    let len = u8::try_from(payload.len()).map_err(|_| {
        fail(format!(
            "encoded length {} exceeds 255 bytes",
            payload.len()
        ))
    })?;
    let available = profile.dots_per_line();
    let dots = |n: u8| {
        // The profile's wide-bar table covers 2..=6; fall back to the 3:1 worst case.
        let wide = profile
            .barcode_wide_dots(n)
            .map_or(3 * u32::from(n), u32::from);
        barcode_dots(symbology, &payload, u32::from(n), wide)
    };
    let module_width = match opts.module_width {
        Some(n) if dots(n) <= u32::from(available) => n,
        Some(n) => {
            return Err(Error::SymbolTooWide {
                required: dots(n),
                available,
            });
        }
        None => [3u8, 2]
            .into_iter()
            .find(|&n| dots(n) <= u32::from(available))
            .ok_or(Error::SymbolTooWide {
                required: dots(2),
                available,
            })?,
    };
    let hri = match opts.hri {
        HriPosition::None => 0,
        HriPosition::Above => 1,
        HriPosition::Below => 2,
        HriPosition::Both => 3,
    };
    let mut cmd = Vec::with_capacity(payload.len() + 13);
    cmd.extend_from_slice(&[0x1D, 0x68, opts.height]);
    cmd.extend_from_slice(&[0x1D, 0x77, module_width]);
    cmd.extend_from_slice(&[0x1D, 0x48, hri]);
    cmd.extend_from_slice(&[0x1D, 0x6B, symbology.code(), len]);
    cmd.extend_from_slice(&payload);
    if profile.realtime_guard() == RealtimeGuard::Safe && realtime::find(&cmd).is_some() {
        return Err(Error::RealtimeCommandInPayload(format!(
            "{} barcode bytes would contain a DLE real-time command",
            symbology.name()
        )));
    }
    out.extend_from_slice(&cmd);
    Ok(())
}

/// Code set C values for the digit pair `pair` (`b"16"` → 16).
fn pair_value(pair: &[u8]) -> u8 {
    (pair[0] - b'0') * 10 + (pair[1] - b'0')
}

/// Code 128 payload for an all-digit, even-length string: code set C, except that a pair
/// `16` followed by `04`, `05` or `20` (bytes `10 04`, `10 05`, `10 14`, the real-time
/// commands `DLE EOT`, `DLE ENQ`, `DLE DC4`) is written in code set B.
fn code128_digits(data: &[u8]) -> Vec<u8> {
    let pairs: Vec<u8> = data.chunks(2).map(pair_value).collect();
    let mut out = Vec::with_capacity(pairs.len() + 6);
    let mut set_c: Option<bool> = None;
    for (k, &v) in pairs.iter().enumerate() {
        let hazard = v == 0x10
            && pairs
                .get(k + 1)
                .is_some_and(|n| matches!(n, 0x04 | 0x05 | 0x14));
        if hazard {
            if set_c != Some(false) {
                out.extend_from_slice(b"{B");
                set_c = Some(false);
            }
            out.extend_from_slice(&data[2 * k..2 * k + 2]);
        } else {
            if set_c != Some(true) {
                out.extend_from_slice(b"{C");
                set_c = Some(true);
            }
            out.push(v);
        }
    }
    out
}

fn payload(data: &str, symbology: Symbology) -> Result<Vec<u8>, String> {
    if data.is_empty() {
        return Err("data must not be empty".into());
    }
    let digits = data.bytes().all(|b| b.is_ascii_digit());
    let need_digits = |lens: &[usize]| -> Result<(), String> {
        if !digits {
            return Err("only digits 0-9 are allowed".into());
        }
        if !lens.contains(&data.len()) {
            return Err(format!(
                "expected {} digits, got {}",
                lens.iter()
                    .map(ToString::to_string)
                    .collect::<Vec<_>>()
                    .join(" or "),
                data.len()
            ));
        }
        Ok(())
    };
    match symbology {
        Symbology::UpcA => {
            need_digits(&[11, 12])?;
            verify_check_digit(data, 12)?;
            Ok(data.as_bytes().to_vec())
        }
        Symbology::Ean13 => {
            need_digits(&[12, 13])?;
            verify_check_digit(data, 13)?;
            Ok(data.as_bytes().to_vec())
        }
        Symbology::Ean8 => {
            need_digits(&[7, 8])?;
            verify_check_digit(data, 8)?;
            Ok(data.as_bytes().to_vec())
        }
        Symbology::Itf => {
            if !digits {
                return Err("only digits 0-9 are allowed".into());
            }
            if data.len() % 2 != 0 {
                return Err("ITF needs an even number of digits".into());
            }
            Ok(data.as_bytes().to_vec())
        }
        Symbology::Code39 => {
            let inner = match data.strip_prefix('*').and_then(|d| d.strip_suffix('*')) {
                Some(inner) if !inner.is_empty() => inner,
                _ => data,
            };
            if let Some(bad) = inner.chars().find(
                |c| !matches!(c, '0'..='9' | 'A'..='Z' | ' ' | '$' | '%' | '+' | '-' | '.' | '/'),
            ) {
                return Err(if bad == '*' {
                    "`*` is only allowed as a matching start/stop pair around the data".into()
                } else {
                    format!(
                        "character U+{:04X} is not in the Code 39 set (0-9 A-Z space $ % + - . /)",
                        u32::from(bad)
                    )
                });
            }
            Ok(inner.as_bytes().to_vec())
        }
        Symbology::Code128 => {
            if let Some(bad) = data.chars().find(|c| !matches!(c, ' '..='~')) {
                return Err(format!(
                    "character U+{:04X} is outside printable ASCII (code set B)",
                    u32::from(bad)
                ));
            }
            if digits && data.len() % 2 == 0 && data.len() >= 4 {
                Ok(code128_digits(data.as_bytes()))
            } else {
                let mut out = b"{B".to_vec();
                for b in data.bytes() {
                    if b == b'{' {
                        out.push(b'{');
                    }
                    out.push(b);
                }
                Ok(out)
            }
        }
    }
}

/// Verifies the GS1 mod-10 check digit when `data` includes it (`data.len() == full_len`).
fn verify_check_digit(data: &str, full_len: usize) -> Result<(), String> {
    if data.len() != full_len {
        return Ok(());
    }
    let digits: Vec<u32> = data.bytes().map(|b| u32::from(b - b'0')).collect();
    let (body, check) = digits.split_at(full_len - 1);
    let sum: u32 = body
        .iter()
        .rev()
        .enumerate()
        .map(|(i, d)| if i % 2 == 0 { d * 3 } else { *d })
        .sum();
    let expected = (10 - sum % 10) % 10;
    if check[0] == expected {
        Ok(())
    } else {
        Err(format!(
            "check digit {} is wrong, expected {expected}",
            check[0]
        ))
    }
}

/// Human-readable form of a `GS k` function-B payload (used by the preview decoder).
pub(crate) fn describe_payload(symbology: Symbology, payload: &[u8]) -> String {
    if symbology != Symbology::Code128 {
        return String::from_utf8_lossy(payload).into_owned();
    }
    let mut out = String::new();
    let mut set_c = false;
    let mut i = 0;
    while i < payload.len() {
        let b = payload[i];
        if b == b'{' && i + 1 < payload.len() {
            match payload[i + 1] {
                b'C' => set_c = true,
                b'A' | b'B' => set_c = false,
                b'{' => out.push('{'),
                _ => {}
            }
            i += 2;
            continue;
        }
        if set_c {
            out.push_str(&format!("{b:02}"));
        } else {
            out.push(char::from(b));
        }
        i += 1;
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn code128_subsets() {
        assert_eq!(
            payload("12345678", Symbology::Code128).unwrap(),
            b"{C\x0c\x22\x38\x4e"
        );
        assert_eq!(payload("AB{1", Symbology::Code128).unwrap(), b"{BAB{{1");
        assert_eq!(payload("123", Symbology::Code128).unwrap(), b"{B123");
        assert!(payload("Árvíz", Symbology::Code128).is_err());
        assert_eq!(describe_payload(Symbology::Code128, b"{C\x0c\x22"), "1234");
        assert_eq!(describe_payload(Symbology::Code128, b"{BAB{{1"), "AB{1");
    }

    #[test]
    fn check_digits() {
        assert!(payload("5901234123457", Symbology::Ean13).is_ok());
        assert!(payload("5901234123458", Symbology::Ean13).is_err());
        assert!(payload("96385074", Symbology::Ean8).is_ok());
        assert!(payload("036000291452", Symbology::UpcA).is_ok());
        assert!(payload("03600029145", Symbology::UpcA).is_ok());
        assert!(payload("036000291453", Symbology::UpcA).is_err());
    }

    #[test]
    fn qr_lengths() {
        let p = Profile::epson_tm_80();
        let mut out = Vec::new();
        let big = vec![b'a'; 2332];
        assert!(encode_qr(&big, &QrOptions::new(), &p, &mut out).is_err());
        assert!(
            encode_qr(
                &big,
                &QrOptions::new().error_correction(QrErrorCorrection::Low),
                &p,
                &mut out
            )
            .is_ok()
        );
        assert!(encode_qr(b"", &QrOptions::new(), &p, &mut out).is_err());
        assert!(encode_qr(b"x", &QrOptions::new().module_size(17), &p, &mut out).is_err());
    }

    #[test]
    fn qr_versions_match_iso_capacities() {
        use QrErrorCorrection::{High, Low, Medium};
        assert_eq!(qr_version(&[b'a'; 17], Low), Some(1));
        assert_eq!(qr_version(&[b'a'; 18], Low), Some(2));
        assert_eq!(qr_version(&[b'7'; 41], Low), Some(1));
        assert_eq!(qr_version(&[b'7'; 42], Low), Some(2));
        assert_eq!(qr_version(&[b'A'; 25], Low), Some(1));
        assert_eq!(qr_version(&[b'a'; 271], Low), Some(10));
        assert_eq!(qr_version(&[b'a'; 2331], Medium), Some(40));
        assert_eq!(qr_version(&[b'a'; 1274], High), None);
    }

    #[test]
    fn code128_avoids_realtime_pairs() {
        let p = payload("1620010001", Symbology::Code128).unwrap();
        assert_eq!(p, b"{B16{C\x14\x01\x00\x01");
        assert!(!realtime::contains_realtime_command(&p));
        for digits in ["1604", "1605", "991620", "16041605"] {
            let p = payload(digits, Symbology::Code128).unwrap();
            assert!(!realtime::contains_realtime_command(&p), "{digits}");
            assert_eq!(describe_payload(Symbology::Code128, &p), digits);
        }
    }

    #[test]
    fn qr_rejects_control_and_bidi_characters() {
        let p = Profile::epson_tm_80();
        let mut out = Vec::new();
        for bad in [
            &b"pay\x1ba\x02"[..],
            b"\x00",
            b"a\x7f",
            b"\xc2\x9b31m",
            b"\x9b\xff",
            b"\x10\x00",
        ] {
            assert!(
                matches!(
                    encode_qr(bad, &QrOptions::new(), &p, &mut out),
                    Err(Error::InvalidQr(_))
                ),
                "{bad:?}"
            );
        }
        assert!(matches!(
            encode_qr("x\u{202E}y".as_bytes(), &QrOptions::new(), &p, &mut out),
            Err(Error::ForbiddenCharacter('\u{202E}'))
        ));
        assert!(out.is_empty());
        for ok in [
            &b"line1\r\nline2\tend"[..],
            "12,50 €".as_bytes(),
            b"\xe9t\xe9",
        ] {
            assert!(
                encode_qr(ok, &QrOptions::new(), &p, &mut out).is_ok(),
                "{ok:?}"
            );
        }
    }

    #[test]
    fn invalid_barcode_characters_are_reported_by_code_point() {
        let err = payload("abc", Symbology::Code39).unwrap_err();
        assert!(err.contains("U+0061"), "{err}");
        assert!(!err.contains("'a'"), "{err}");
        let err = payload("Árvíz", Symbology::Code128).unwrap_err();
        assert!(err.contains("U+00C1") && !err.contains('Á'), "{err}");
    }

    #[test]
    fn code39_start_stop_pairs() {
        assert_eq!(payload("*ABC*", Symbology::Code39).unwrap(), b"ABC");
        assert!(payload("*ABC", Symbology::Code39).is_err());
        assert!(payload("A*B", Symbology::Code39).is_err());
        assert!(payload("*A*B*", Symbology::Code39).is_err());
        assert!(payload("*", Symbology::Code39).is_err());
        assert!(payload("**", Symbology::Code39).is_err());
    }
}
