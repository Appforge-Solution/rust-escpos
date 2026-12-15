//! Printer profiles: paper geometry, codepage numbering, command families and limits.

use std::borrow::Cow;

use crate::codepages::CodePage;
use crate::encoding::FallbackPolicy;
use crate::error::{Error, Result};
use crate::raster::{Dither, ImageMode};
use crate::realtime::RealtimeGuard;

/// Epson's `ESC t n` numbering (TM-T20, TM-T88V/VI/VII, TM-m30 class).
const EPSON_TABLES: &[(CodePage, u8)] = &[
    (CodePage::Cp437, 0),
    (CodePage::Cp850, 2),
    (CodePage::Cp858, 19),
    (CodePage::Cp852, 18),
    (CodePage::Wpc1252, 16),
    (CodePage::Wpc1250, 45),
    (CodePage::Cp866, 17),
    (CodePage::Wpc1251, 46),
    (CodePage::Cp737, 14),
    (CodePage::Wpc1253, 47),
    (CodePage::Cp857, 13),
    (CodePage::Wpc1254, 48),
    (CodePage::Wpc1257, 51),
];

/// Tables present under the same numbers on Xprinter and most unbranded Epson-compatible
/// clones. Rongta numbers its tables differently (see [`RONGTA_TABLES`]).
const COMMON_TABLES: &[(CodePage, u8)] = &[
    (CodePage::Cp437, 0),
    (CodePage::Cp850, 2),
    (CodePage::Cp858, 19),
    (CodePage::Cp852, 18),
    (CodePage::Wpc1252, 16),
    (CodePage::Cp866, 17),
];

/// Star printers in ESC/POS emulation: only the slots verified in Star's ESC/POS mode
/// specification (A/B emulation). Star does not use Epson's 13/14 for CP857/CP737.
const STAR_TABLES: &[(CodePage, u8)] = &[
    (CodePage::Cp437, 0),
    (CodePage::Cp850, 2),
    (CodePage::Cp858, 19),
    (CodePage::Cp852, 18),
    (CodePage::Wpc1252, 16),
    (CodePage::Cp866, 17),
];

/// Rongta RP326 / RP332 `ESC t` numbering (as listed by the units' self-test page and the
/// `escpos-printer-db` / `go-escpos` Rongta tables). Slot 7 is CP866 and slot 17 is WPC1253
/// here, unlike Epson and Xprinter where 17 is CP866.
const RONGTA_TABLES: &[(CodePage, u8)] = &[
    (CodePage::Cp437, 0),
    (CodePage::Cp850, 2),
    (CodePage::Cp858, 19),
    (CodePage::Cp852, 18),
    (CodePage::Wpc1252, 16),
    (CodePage::Cp866, 7),
    (CodePage::Wpc1253, 17),
    (CodePage::Cp737, 24),
    (CodePage::Cp857, 29),
    (CodePage::Wpc1254, 25),
    (CodePage::Iso8859_2, 36),
];

/// Epson / Bixolon `GS w` wide-bar widths in dots for narrow widths 2..=6 (Code 39, ITF).
const EPSON_WIDE_BARS: [u8; 5] = [5, 8, 10, 13, 16];

/// Star `GS w` wide-bar widths in dots for narrow widths 2..=6 (3:1 ratio).
const STAR_WIDE_BARS: [u8; 5] = [6, 9, 12, 15, 18];

/// `ESC 3` units per 24-dot `ESC *` band on Star printers: 24 dots at 203 dpi under Star's
/// 1/360" `GS P` default motion unit (24 × 360 / 203 ≈ 43).
const STAR_BAND_FEED_UNITS: u8 = 43;

/// Bixolon SRP-350II / SRP-350III `ESC t` numbering.
const BIXOLON_TABLES: &[(CodePage, u8)] = &[
    (CodePage::Cp437, 0),
    (CodePage::Cp850, 2),
    (CodePage::Cp858, 19),
    (CodePage::Cp852, 18),
    (CodePage::Wpc1252, 16),
    (CodePage::Wpc1250, 47),
    (CodePage::Cp866, 17),
    (CodePage::Wpc1251, 28),
    (CodePage::Cp737, 29),
    (CodePage::Wpc1253, 24),
    (CodePage::Cp857, 37),
    (CodePage::Wpc1254, 25),
    (CodePage::Wpc1257, 26),
];

/// Tables of Sunmi built-in printers (after `FS .` leaves the default Chinese mode).
const SUNMI_TABLES: &[(CodePage, u8)] = &[
    (CodePage::Cp437, 0),
    (CodePage::Cp850, 2),
    (CodePage::Cp858, 19),
    (CodePage::Cp852, 18),
    (CodePage::Wpc1252, 16),
    (CodePage::Cp866, 17),
    (CodePage::Cp857, 13),
    (CodePage::Cp737, 14),
];

/// Print head resolution, which fixes the dot geometry and the vertical motion unit.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Resolution {
    /// 203 dpi (8 dots/mm): 576 dots on 80 mm paper, 384 on 58 mm. Epson TM-T20/TM-m30,
    /// Star TSP, Xprinter, Rongta, Sunmi, most clones. `ESC *` bands feed `ESC 3 24`
    /// (Star profiles override this with 43, see [`Profile::band_feed_units`]).
    #[default]
    Dpi203,
    /// 180 dpi (≈7 dots/mm), vertical motion unit 1/360": 512 dots on 80 mm paper, 360 on
    /// 58 mm, `ESC *` bands feed `ESC 3 48`. Epson TM-T88V/VI/VII, Bixolon SRP-350II/III.
    Dpi180,
}

/// How the printer is switched into UTF-8 text mode, if at all.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Utf8Mode {
    /// No UTF-8 mode: only the single-byte `ESC t` tables are used. The default.
    #[default]
    None,
    /// Epson `FS ( C` fn 48 (`1C 28 43 02 00 30 02` on, `… 30 01` off). TM-T88VII and
    /// newer Epson models only.
    EpsonFsParenC,
    /// Sunmi `FS & FS C 0xFF` (`1C 26 1C 43 FF`) on, `FS .` (`1C 2E`) back to single-byte.
    SunmiFsC,
}

/// Which command set prints QR codes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum QrCommandFamily {
    /// Epson `GS ( k` model 2 functions 165/167/169/180/181. The default.
    #[default]
    EpsonGsParenK,
    /// Star `ESC GS y S` / `ESC GS y D 1` / `ESC GS y P`.
    StarEscGsY,
    /// The printer has no verified native QR command: `qr()` returns
    /// [`Error::UnsupportedFeature`].
    Unsupported,
}

/// Buzzer command, if the printer has one.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Buzzer {
    /// No buzzer command: `beep()` is a no-op. The default.
    #[default]
    None,
    /// `ESC B n t` (Xprinter, Rongta and most clones).
    EscB,
    /// Star `ESC GS BEL m t1 t2` external buzzer.
    StarEscGsBel,
}

/// Cutter capabilities.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum Cutter {
    /// Full (`GS V 65 0`) and partial (`GS V 66 0`) cuts. The default of [`Cutter`]; the
    /// built-in Bixolon, Star and generic profiles use it.
    #[default]
    FullAndPartial,
    /// Partial cut only: `cut_full()` sends the partial cut. Standard Epson TM-T20/TM-T88
    /// autocutters, Xprinter, Rongta and Sunmi desktop units. Opt a full-cut variant in with
    /// `.with_cutter(Cutter::FullAndPartial)`.
    PartialOnly,
    /// No cutter: `cut()` and `cut_full()` only end the current line.
    None,
}

/// Everything the receipt builder needs to know about a printer model.
///
/// Start from a built-in profile and override what differs:
///
/// ```
/// use appforge_escpos::{CodePage, Dither, Profile};
///
/// let profile = Profile::xprinter_80()
///     .with_codepage(CodePage::Wpc1250, 30) // this unit's self-test lists WPC1250 as 30
///     .with_raster_chunk_height(Some(16))
///     .with_dither(Dither::Atkinson);
/// assert_eq!(profile.columns(), 48);
/// assert_eq!(profile.codepage_for_number(30), Some(CodePage::Wpc1250));
/// ```
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Profile {
    name: Cow<'static, str>,
    paper_width_mm: u16,
    resolution: Resolution,
    dots_per_line: u16,
    columns_font_a: u16,
    columns_font_b: u16,
    band_feed_units: u8,
    codepages: Vec<(CodePage, u8)>,
    utf8: Utf8Mode,
    raster_chunk_height: Option<u16>,
    max_raster_height: u16,
    dither: Dither,
    image_mode: ImageMode,
    fallback: FallbackPolicy,
    cancel_kanji: bool,
    buzzer: Buzzer,
    cutter: Cutter,
    supports_drawer: bool,
    barcode_wide_dots: [u8; 5],
    qr: QrCommandFamily,
    max_qr_module_size: u8,
    realtime_disable: bool,
    realtime_guard: RealtimeGuard,
}

impl Profile {
    fn base(
        name: &'static str,
        paper_mm: u16,
        resolution: Resolution,
        tables: &[(CodePage, u8)],
    ) -> Self {
        let (dots, a, b) = geometry(paper_mm, resolution);
        Self {
            name: Cow::Borrowed(name),
            paper_width_mm: paper_mm,
            resolution,
            dots_per_line: dots,
            columns_font_a: a,
            columns_font_b: b,
            band_feed_units: default_band_feed_units(resolution),
            codepages: tables.to_vec(),
            utf8: Utf8Mode::None,
            raster_chunk_height: Some(256),
            max_raster_height: 2303,
            dither: Dither::FloydSteinberg,
            image_mode: ImageMode::Raster,
            fallback: FallbackPolicy::Transliterate,
            cancel_kanji: false,
            buzzer: Buzzer::None,
            cutter: Cutter::FullAndPartial,
            supports_drawer: true,
            barcode_wide_dots: EPSON_WIDE_BARS,
            qr: QrCommandFamily::EpsonGsParenK,
            max_qr_module_size: 16,
            realtime_disable: false,
            realtime_guard: RealtimeGuard::Safe,
        }
    }

    fn epson(name: &'static str, paper_mm: u16, resolution: Resolution) -> Self {
        Self {
            realtime_disable: true,
            cutter: Cutter::PartialOnly,
            ..Self::base(name, paper_mm, resolution, EPSON_TABLES)
        }
    }

    /// Epson TM-T20 class (TM-T20II/III, TM-m30, TM-T82), 80 mm, 203 dpi: 576 dots,
    /// Font A 48 / Font B 64 columns, full Epson `ESC t` table, `GS ( D` real-time guard,
    /// partial-cut autocutter ([`Cutter::PartialOnly`], TM-T20II TRG p. 21).
    #[must_use]
    pub fn epson_tm_t20() -> Self {
        Self::epson("Epson TM-T20 80mm", 80, Resolution::Dpi203)
    }

    /// Epson TM-T20 class on 58 mm paper: 384 dots, Font A 32 / Font B 42 columns.
    #[must_use]
    pub fn epson_tm_t20_58() -> Self {
        Self::epson("Epson TM-T20 58mm", 58, Resolution::Dpi203)
    }

    /// Epson TM-T88V / TM-T88VI / TM-T88VII, 80 mm, 180 dpi: 512 dots, Font A 42 /
    /// Font B 56 columns, vertical motion unit 1/360", partial-cut autocutter
    /// ([`Cutter::PartialOnly`], TM-T88V/VI/VII TRG p. 111). UTF-8 mode is **not** enabled
    /// (TM-T88V/VI lack `FS ( C`); use [`Profile::epson_tm_t88vii`] for the VII.
    #[must_use]
    pub fn epson_tm_t88() -> Self {
        Self::epson("Epson TM-T88 80mm", 80, Resolution::Dpi180)
    }

    /// Epson TM-T88 on 58 mm paper: 360 dots, Font A 30 / Font B 40 columns.
    #[must_use]
    pub fn epson_tm_t88_58() -> Self {
        Self::epson("Epson TM-T88 58mm", 58, Resolution::Dpi180)
    }

    /// Epson TM-T88VII, 80 mm: [`Profile::epson_tm_t88`] plus UTF-8 text through
    /// `FS ( C` for characters no single-byte table has.
    #[must_use]
    pub fn epson_tm_t88vii() -> Self {
        Self {
            utf8: Utf8Mode::EpsonFsParenC,
            ..Self::epson("Epson TM-T88VII 80mm", 80, Resolution::Dpi180)
        }
    }

    /// Alias of [`Profile::epson_tm_t20`]: Epson 203-dpi 80 mm models (576 dots, 48
    /// columns). For the 180-dpi TM-T88 series use [`Profile::epson_tm_t88`].
    #[must_use]
    pub fn epson_tm_80() -> Self {
        Self::epson_tm_t20()
    }

    /// Alias of [`Profile::epson_tm_t20_58`]: Epson 203-dpi 58 mm (384 dots, 32 columns).
    #[must_use]
    pub fn epson_tm_58() -> Self {
        Self::epson_tm_t20_58()
    }

    fn star(name: &'static str, paper_mm: u16, qr: QrCommandFamily) -> Self {
        Self {
            qr,
            max_qr_module_size: 8,
            band_feed_units: STAR_BAND_FEED_UNITS,
            barcode_wide_dots: STAR_WIDE_BARS,
            ..Self::base(name, paper_mm, Resolution::Dpi203, STAR_TABLES)
        }
    }

    /// Star printers in ESC/POS emulation mode (TSP100/TSP143, mC-Print), 80 mm.
    /// Only the verified Star ESC/POS codepage slots, Star `GS w` wide bars, `ESC *` bands
    /// fed with `ESC 3 43`; QR codes are [`QrCommandFamily::Unsupported`] (Star models
    /// differ: some take `GS ( k`, some `ESC GS y`, some neither) until you opt in with
    /// [`with_qr_command_family`](Profile::with_qr_command_family) for your model.
    #[must_use]
    pub fn star_escpos_80() -> Self {
        Self::star("Star ESC/POS 80mm", 80, QrCommandFamily::Unsupported)
    }

    /// Star ESC/POS emulation, 58 mm. See [`Profile::star_escpos_80`].
    #[must_use]
    pub fn star_escpos_58() -> Self {
        Self::star("Star ESC/POS 58mm", 58, QrCommandFamily::Unsupported)
    }

    /// Star TSP650II, 80 mm, 203 dpi, ESC/POS emulation. QR codes use Epson's `GS ( k`
    /// ([`QrCommandFamily::EpsonGsParenK`], cell size 1..=8): the TSP650II supports
    /// `GS ( k` and **not** `ESC GS y` (Star ESC/POS command specification Rev 2.52,
    /// pp. 332 and 337).
    #[must_use]
    pub fn star_tsp650ii() -> Self {
        Self::star("Star TSP650II", 80, QrCommandFamily::EpsonGsParenK)
    }

    /// Star TSP700II, 80 mm, 203 dpi, ESC/POS emulation. QR codes use Star's `ESC GS y`
    /// ([`QrCommandFamily::StarEscGsY`], cell size 1..=8): the TSP700II supports
    /// `ESC GS y` and **not** `GS ( k` (Star ESC/POS command specification Rev 2.52,
    /// pp. 332 and 337).
    #[must_use]
    pub fn star_tsp700ii() -> Self {
        Self::star("Star TSP700II", 80, QrCommandFamily::StarEscGsY)
    }

    /// Bixolon SRP-350II / SRP-350III, 80 mm, 180 dpi: 512 dots, Font A 42 / Font B 56
    /// columns, Bixolon `ESC t` table (WPC1250 47, WPC1251 28, WPC1253 24, WPC1254 25,
    /// WPC1257 26, CP737 29, CP857 37), QR module size up to 7, raster bands up to 4095
    /// rows, no `ESC B` buzzer.
    #[must_use]
    pub fn bixolon_srp350() -> Self {
        Self {
            max_qr_module_size: 7,
            max_raster_height: 4095,
            ..Self::base("Bixolon SRP-350", 80, Resolution::Dpi180, BIXOLON_TABLES)
        }
    }

    /// Alias of [`Profile::bixolon_srp350`].
    #[must_use]
    pub fn bixolon_80() -> Self {
        Self::bixolon_srp350()
    }

    /// Bixolon 58 mm, 203 dpi, with the Bixolon `ESC t` table. Check the self-test page:
    /// 58 mm Bixolon families differ more than the 80 mm SRP-350 line.
    #[must_use]
    pub fn bixolon_58() -> Self {
        Self {
            max_qr_module_size: 7,
            max_raster_height: 4095,
            ..Self::base("Bixolon 58mm", 58, Resolution::Dpi203, BIXOLON_TABLES)
        }
    }

    /// Xprinter / unbranded 80 mm (XP-80 series): cancels Chinese mode, 24-row raster
    /// chunks, `ESC B` buzzer, partial cut only. CP866 is slot 17 here; Rongta numbers
    /// its tables differently, use [`Profile::rongta_80`] for those.
    #[must_use]
    pub fn xprinter_80() -> Self {
        Self {
            cutter: Cutter::PartialOnly,
            ..Self::clone_profile("Xprinter 80mm", 80)
        }
    }

    /// Xprinter / unbranded 58 mm: cancels Chinese mode, 24-row raster chunks, `ESC B`
    /// buzzer, partial cut only. For Rongta use [`Profile::rongta_58`].
    #[must_use]
    pub fn xprinter_58() -> Self {
        Self {
            cutter: Cutter::PartialOnly,
            ..Self::clone_profile("Xprinter 58mm", 58)
        }
    }

    /// Rongta RP326 / RP332 class, 80 mm, 203 dpi: cancels Chinese mode, 24-row raster
    /// chunks, `ESC B` buzzer, partial cut only, and Rongta's own `ESC t` numbering
    /// (CP437 0, CP850 2, CP866 7, WPC1252 16, WPC1253 17, CP852 18, CP858 19, CP737 24,
    /// WPC1254 25, CP857 29, ISO8859-2 36).
    #[must_use]
    pub fn rongta_80() -> Self {
        Self {
            cutter: Cutter::PartialOnly,
            codepages: RONGTA_TABLES.to_vec(),
            ..Self::clone_profile("Rongta 80mm", 80)
        }
    }

    /// Rongta 58 mm with the Rongta `ESC t` numbering. See [`Profile::rongta_80`].
    #[must_use]
    pub fn rongta_58() -> Self {
        Self {
            cutter: Cutter::PartialOnly,
            codepages: RONGTA_TABLES.to_vec(),
            ..Self::clone_profile("Rongta 58mm", 58)
        }
    }

    /// Sunmi built-in printer of handheld terminals, 58 mm (V2, P2 class devices): no
    /// cutter ([`Cutter::None`]) and no cash drawer port, so `open_cash_drawer()` makes
    /// [`Receipt::build`](crate::Receipt::build) fail with
    /// [`Error::UnsupportedFeature`]. UTF-8 is available with
    /// `.with_utf8_mode(Utf8Mode::SunmiFsC)`.
    #[must_use]
    pub fn sunmi_58() -> Self {
        Self {
            cancel_kanji: true,
            raster_chunk_height: Some(128),
            cutter: Cutter::None,
            supports_drawer: false,
            ..Self::base("Sunmi 58mm", 58, Resolution::Dpi203, SUNMI_TABLES)
        }
    }

    /// Sunmi desktop built-in printer, 80 mm (T2, K2 class devices): partial-cut
    /// autocutter ([`Cutter::PartialOnly`]) and a cash drawer port. UTF-8 is available
    /// with `.with_utf8_mode(Utf8Mode::SunmiFsC)`.
    #[must_use]
    pub fn sunmi_80() -> Self {
        Self {
            cancel_kanji: true,
            raster_chunk_height: Some(128),
            cutter: Cutter::PartialOnly,
            ..Self::base("Sunmi 80mm", 80, Resolution::Dpi203, SUNMI_TABLES)
        }
    }

    /// Conservative 58 mm profile for unknown ESC/POS printers.
    #[must_use]
    pub fn generic_58() -> Self {
        Self::clone_profile("Generic 58mm", 58)
    }

    /// Conservative 80 mm profile for unknown ESC/POS printers.
    #[must_use]
    pub fn generic_80() -> Self {
        Self::clone_profile("Generic 80mm", 80)
    }

    fn clone_profile(name: &'static str, paper_mm: u16) -> Self {
        Self {
            cancel_kanji: true,
            buzzer: Buzzer::EscB,
            raster_chunk_height: Some(24),
            ..Self::base(name, paper_mm, Resolution::Dpi203, COMMON_TABLES)
        }
    }

    /// Renames the profile (shown in `Debug` output only).
    #[must_use]
    pub fn with_name(mut self, name: impl Into<Cow<'static, str>>) -> Self {
        self.name = name.into();
        self
    }

    /// Sets the paper width and derives dots and columns from the profile's resolution
    /// (203 dpi: 58 mm → 384 dots / 32 columns, 80 mm → 576 / 48; 180 dpi: 58 mm → 360 / 30,
    /// 80 mm → 512 / 42; other widths keep a 10 mm margin).
    #[must_use]
    pub fn with_paper_width_mm(mut self, mm: u16) -> Self {
        let (dots, a, b) = geometry(mm, self.resolution);
        self.paper_width_mm = mm;
        self.dots_per_line = dots;
        self.columns_font_a = a;
        self.columns_font_b = b;
        self
    }

    /// Sets the print head resolution, re-deriving geometry and the `ESC *` band feed
    /// (24 units at 203 dpi, 48 at 180 dpi; call
    /// [`with_band_feed_units`](Profile::with_band_feed_units) afterwards to override).
    #[must_use]
    pub fn with_resolution(mut self, resolution: Resolution) -> Self {
        self.resolution = resolution;
        self.band_feed_units = default_band_feed_units(resolution);
        let mm = self.paper_width_mm;
        self.with_paper_width_mm(mm)
    }

    /// Overrides the printable width in dots (images are scaled to fit it).
    #[must_use]
    pub fn with_dots_per_line(mut self, dots: u16) -> Self {
        self.dots_per_line = dots.max(8);
        self
    }

    /// Overrides the number of Font A columns; Font B gets one third more.
    #[must_use]
    pub fn with_columns(mut self, font_a: u16) -> Self {
        let font_a = font_a.max(1);
        self.columns_font_a = font_a;
        self.columns_font_b = font_a.saturating_mul(4) / 3;
        self
    }

    /// Line feed, in the printer's `ESC 3` motion units, after each 24-dot `ESC *` image
    /// band (`ESC 3 n`): 24 on 203-dpi printers with a 1/203" unit, 48 on Epson TM-T88 and
    /// Bixolon SRP-350 (1/360"), 43 on Star (24 dots at 203 dpi in Star's 1/360" unit).
    #[must_use]
    pub fn with_band_feed_units(mut self, units: u8) -> Self {
        self.band_feed_units = units;
        self
    }

    /// `GS w` wide-bar widths in dots for narrow widths `2, 3, 4, 5, 6` (Code 39 and ITF
    /// width checks). Epson / Bixolon: `[5, 8, 10, 13, 16]`; Star: `[6, 9, 12, 15, 18]`.
    #[must_use]
    pub fn with_barcode_wide_dots(mut self, wide: [u8; 5]) -> Self {
        self.barcode_wide_dots = wide;
        self
    }

    /// Whether the model has a cash drawer port. When `false`, `open_cash_drawer()` makes
    /// [`Receipt::build`](crate::Receipt::build) fail with [`Error::UnsupportedFeature`].
    #[must_use]
    pub fn with_drawer(mut self, supported: bool) -> Self {
        self.supports_drawer = supported;
        self
    }

    /// Puts `codepage` at `ESC t n`.
    ///
    /// A slot holds one table, so any *other* codepage the profile listed under `n` is
    /// removed; if `codepage` was already listed under another number it is renumbered.
    /// Use [`try_with_codepage`](Profile::try_with_codepage) to get an error instead of the
    /// eviction. [`CodePage::Utf8`] is not an `ESC t` table and is ignored here: enable it
    /// with [`with_utf8_mode`](Profile::with_utf8_mode).
    ///
    /// ```
    /// use appforge_escpos::{CodePage, Profile};
    ///
    /// let p = Profile::generic_80().with_codepage(CodePage::Wpc1250, 0);
    /// assert_eq!(p.codepage_for_number(0), Some(CodePage::Wpc1250));
    /// assert_eq!(p.codepage_number(CodePage::Cp437), None); // evicted from slot 0
    /// ```
    #[must_use]
    pub fn with_codepage(mut self, codepage: CodePage, n: u8) -> Self {
        if codepage.is_utf8() {
            return self;
        }
        self.codepages
            .retain(|&(cp, num)| cp == codepage || num != n);
        if let Some(entry) = self.codepages.iter_mut().find(|(cp, _)| *cp == codepage) {
            entry.1 = n;
        } else {
            self.codepages.push((codepage, n));
        }
        self
    }

    /// Like [`with_codepage`](Profile::with_codepage), but fails instead of evicting.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] when slot `n` already holds a different codepage, or for
    /// [`CodePage::Utf8`].
    pub fn try_with_codepage(self, codepage: CodePage, n: u8) -> Result<Self> {
        if codepage.is_utf8() {
            return Err(Error::InvalidArgument(
                "UTF-8 is not an ESC t table; use Profile::with_utf8_mode".into(),
            ));
        }
        if let Some(&(other, _)) = self
            .codepages
            .iter()
            .find(|&&(cp, num)| num == n && cp != codepage)
        {
            return Err(Error::InvalidArgument(format!(
                "ESC t {n} already selects {other}; remove it with without_codepage first"
            )));
        }
        Ok(self.with_codepage(codepage, n))
    }

    /// Replaces the whole codepage table. Order is the tie-break preference; a later entry
    /// for an already used slot replaces the earlier one (see
    /// [`with_codepage`](Profile::with_codepage)).
    #[must_use]
    pub fn with_codepages(mut self, codepages: &[(CodePage, u8)]) -> Self {
        self.codepages.clear();
        for &(cp, n) in codepages {
            self = self.with_codepage(cp, n);
        }
        self
    }

    /// Removes a codepage the printer turns out not to have.
    #[must_use]
    pub fn without_codepage(mut self, codepage: CodePage) -> Self {
        self.codepages.retain(|(cp, _)| *cp != codepage);
        self
    }

    /// Enables (or with [`Utf8Mode::None`] disables) UTF-8 text for characters that no
    /// single-byte table contains. Pick the mode your printer documents.
    #[must_use]
    pub fn with_utf8_mode(mut self, mode: Utf8Mode) -> Self {
        self.utf8 = mode;
        self
    }

    /// Splits `GS v 0` images into bands of at most `rows` rows (`None` = as few commands
    /// as [`max_raster_height`](Profile::max_raster_height) allows).
    #[must_use]
    pub fn with_raster_chunk_height(mut self, rows: Option<u16>) -> Self {
        self.raster_chunk_height = rows.map(|r| r.max(1));
        self
    }

    /// Largest band height one `GS v 0` command may carry on this model.
    #[must_use]
    pub fn with_max_raster_height(mut self, rows: u16) -> Self {
        self.max_raster_height = rows.max(1);
        self
    }

    /// Default dithering algorithm for images.
    #[must_use]
    pub fn with_dither(mut self, dither: Dither) -> Self {
        self.dither = dither;
        self
    }

    /// Default image command (`GS v 0` raster or legacy `ESC *` columns).
    #[must_use]
    pub fn with_image_mode(mut self, mode: ImageMode) -> Self {
        self.image_mode = mode;
        self
    }

    /// Default policy for characters no codepage can print.
    #[must_use]
    pub fn with_fallback(mut self, policy: FallbackPolicy) -> Self {
        self.fallback = policy;
        self
    }

    /// Whether to send `FS .` after `ESC @` to leave Chinese/Kanji double-byte mode.
    #[must_use]
    pub fn with_cancel_kanji(mut self, cancel: bool) -> Self {
        self.cancel_kanji = cancel;
        self
    }

    /// Buzzer command used by `beep()`.
    #[must_use]
    pub fn with_buzzer(mut self, buzzer: Buzzer) -> Self {
        self.buzzer = buzzer;
        self
    }

    /// Cutter capabilities used by `cut()` and `cut_full()`.
    #[must_use]
    pub fn with_cutter(mut self, cutter: Cutter) -> Self {
        self.cutter = cutter;
        self
    }

    /// QR command family.
    #[must_use]
    pub fn with_qr_command_family(mut self, family: QrCommandFamily) -> Self {
        self.qr = family;
        self
    }

    /// Largest QR module (cell) size the model accepts, clamped to `1..=16`.
    #[must_use]
    pub fn with_max_qr_module_size(mut self, dots: u8) -> Self {
        self.max_qr_module_size = dots.clamp(1, 16);
        self
    }

    /// Whether the model understands Epson `GS ( D` (disable `DLE DC4` real-time commands).
    #[must_use]
    pub fn with_realtime_disable(mut self, supported: bool) -> Self {
        self.realtime_disable = supported;
        self
    }

    /// Real-time command protection for binary payloads (default
    /// [`RealtimeGuard::Safe`]).
    #[must_use]
    pub fn with_realtime_guard(mut self, guard: RealtimeGuard) -> Self {
        self.realtime_guard = guard;
        self
    }

    /// Profile name.
    #[must_use]
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Paper width in millimetres.
    #[must_use]
    pub fn paper_width_mm(&self) -> u16 {
        self.paper_width_mm
    }

    /// Print head resolution.
    #[must_use]
    pub fn resolution(&self) -> Resolution {
        self.resolution
    }

    /// Printable width in dots.
    #[must_use]
    pub fn dots_per_line(&self) -> u16 {
        self.dots_per_line
    }

    /// Characters per line in Font A at normal size.
    #[must_use]
    pub fn columns(&self) -> u16 {
        self.columns_font_a
    }

    /// Characters per line for `font` at normal size.
    #[must_use]
    pub fn columns_for(&self, font: crate::Font) -> u16 {
        match font {
            crate::Font::A => self.columns_font_a,
            crate::Font::B => self.columns_font_b,
        }
    }

    /// `ESC 3 n` value sent before `ESC *` images: motion units per 24-dot band.
    #[must_use]
    pub fn band_feed_units(&self) -> u8 {
        self.band_feed_units
    }

    /// `GS w` wide-bar width in dots for narrow width `module_width` (`2..=6`), or `None`
    /// outside that range.
    #[must_use]
    pub fn barcode_wide_dots(&self, module_width: u8) -> Option<u8> {
        let index = usize::from(module_width.checked_sub(2)?);
        self.barcode_wide_dots.get(index).copied()
    }

    /// Whether the model has a cash drawer port.
    #[must_use]
    pub fn supports_drawer(&self) -> bool {
        self.supports_drawer
    }

    /// `(codepage, ESC t number)` pairs in preference order. Never contains
    /// [`CodePage::Utf8`] and never two entries with the same number.
    #[must_use]
    pub fn codepages(&self) -> &[(CodePage, u8)] {
        &self.codepages
    }

    /// `ESC t` number of `codepage`, if the printer has it.
    #[must_use]
    pub fn codepage_number(&self, codepage: CodePage) -> Option<u8> {
        self.codepages
            .iter()
            .find(|(cp, _)| *cp == codepage)
            .map(|(_, n)| *n)
    }

    /// Codepage selected by `ESC t n` on this printer.
    #[must_use]
    pub fn codepage_for_number(&self, n: u8) -> Option<CodePage> {
        self.codepages
            .iter()
            .find(|(_, num)| *num == n)
            .map(|(cp, _)| *cp)
    }

    /// UTF-8 mode command family ([`Utf8Mode::None`] when UTF-8 is not used).
    #[must_use]
    pub fn utf8_mode(&self) -> Utf8Mode {
        self.utf8
    }

    /// Maximum rows per `GS v 0` command requested by the profile.
    #[must_use]
    pub fn raster_chunk_height(&self) -> Option<u16> {
        self.raster_chunk_height
    }

    /// Hard per-command raster height limit of the model.
    #[must_use]
    pub fn max_raster_height(&self) -> u16 {
        self.max_raster_height
    }

    /// Default dithering algorithm.
    #[must_use]
    pub fn dither(&self) -> Dither {
        self.dither
    }

    /// Default image command.
    #[must_use]
    pub fn image_mode(&self) -> ImageMode {
        self.image_mode
    }

    /// Default fallback policy.
    #[must_use]
    pub fn fallback(&self) -> FallbackPolicy {
        self.fallback
    }

    /// Whether `FS .` is sent after initialisation.
    #[must_use]
    pub fn cancel_kanji(&self) -> bool {
        self.cancel_kanji
    }

    /// Buzzer command family.
    #[must_use]
    pub fn buzzer(&self) -> Buzzer {
        self.buzzer
    }

    /// Whether `beep()` emits anything.
    #[must_use]
    pub fn supports_beep(&self) -> bool {
        self.buzzer != Buzzer::None
    }

    /// Cutter capabilities.
    #[must_use]
    pub fn cutter(&self) -> Cutter {
        self.cutter
    }

    /// QR command family.
    #[must_use]
    pub fn qr_command_family(&self) -> QrCommandFamily {
        self.qr
    }

    /// Largest accepted QR module size.
    #[must_use]
    pub fn max_qr_module_size(&self) -> u8 {
        self.max_qr_module_size
    }

    /// Whether `GS ( D` is sent after initialisation to disable `DLE DC4`.
    #[must_use]
    pub fn realtime_disable(&self) -> bool {
        self.realtime_disable
    }

    /// Real-time command protection mode.
    #[must_use]
    pub fn realtime_guard(&self) -> RealtimeGuard {
        self.realtime_guard
    }
}

impl Default for Profile {
    fn default() -> Self {
        Self::generic_80()
    }
}

const fn default_band_feed_units(resolution: Resolution) -> u8 {
    match resolution {
        Resolution::Dpi203 => 24,
        Resolution::Dpi180 => 48,
    }
}

fn geometry(mm: u16, resolution: Resolution) -> (u16, u16, u16) {
    match (resolution, mm) {
        (Resolution::Dpi203, 58) => (384, 32, 42),
        (Resolution::Dpi203, 80) => (576, 48, 64),
        (Resolution::Dpi180, 58) => (360, 30, 40),
        (Resolution::Dpi180, 80) => (512, 42, 56),
        (resolution, _) => {
            let printable_mm = u32::from(mm.saturating_sub(10).max(1));
            let dots = match resolution {
                Resolution::Dpi203 => printable_mm * 8,
                Resolution::Dpi180 => printable_mm * 1800 / 254,
            };
            let dots = u16::try_from(dots.max(8)).unwrap_or(u16::MAX);
            (dots, (dots / 12).max(1), (dots / 9).max(1))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn geometry_matches_common_paper() {
        assert_eq!(Profile::epson_tm_58().dots_per_line(), 384);
        assert_eq!(Profile::epson_tm_58().columns(), 32);
        assert_eq!(Profile::epson_tm_80().dots_per_line(), 576);
        assert_eq!(Profile::epson_tm_80().columns_for(crate::Font::B), 64);
        assert_eq!(
            Profile::generic_80().with_paper_width_mm(58),
            Profile::generic_58().with_name("Generic 80mm")
        );
    }

    #[test]
    fn tm_t88_is_180_dpi() {
        let p = Profile::epson_tm_t88();
        assert_eq!(
            (
                p.dots_per_line(),
                p.columns(),
                p.columns_for(crate::Font::B)
            ),
            (512, 42, 56)
        );
        assert_eq!(p.band_feed_units(), 48);
        assert_eq!(p.cutter(), Cutter::PartialOnly);
        assert_eq!(p.utf8_mode(), Utf8Mode::None);
        let p = Profile::epson_tm_t88_58();
        assert_eq!(
            (
                p.dots_per_line(),
                p.columns(),
                p.columns_for(crate::Font::B)
            ),
            (360, 30, 40)
        );
        assert_eq!(
            Profile::epson_tm_t88vii().utf8_mode(),
            Utf8Mode::EpsonFsParenC
        );
        let t20 = Profile::epson_tm_t20();
        assert_eq!((t20.dots_per_line(), t20.columns()), (576, 48));
        assert_eq!(t20.band_feed_units(), 24);
        assert_eq!(t20.cutter(), Cutter::PartialOnly);
        let bix = Profile::bixolon_srp350();
        assert_eq!((bix.dots_per_line(), bix.columns()), (512, 42));
        assert_eq!(bix.band_feed_units(), 48);
        assert_eq!(Profile::star_tsp700ii().band_feed_units(), 43);
        assert_eq!(Profile::star_escpos_58().band_feed_units(), 43);
        assert_eq!(Profile::sunmi_80().band_feed_units(), 24);
        assert_eq!(
            Profile::epson_tm_t88()
                .with_resolution(Resolution::Dpi203)
                .band_feed_units(),
            24
        );
    }

    #[test]
    fn epson_numbers() {
        let p = Profile::epson_tm_80();
        assert_eq!(p.codepage_number(CodePage::Cp852), Some(18));
        assert_eq!(p.codepage_number(CodePage::Cp858), Some(19));
        assert_eq!(p.codepage_number(CodePage::Wpc1250), Some(45));
        assert_eq!(p.codepage_for_number(16), Some(CodePage::Wpc1252));
    }

    #[test]
    fn star_has_only_verified_slots() {
        let p = Profile::star_escpos_80();
        assert_eq!(p.codepage_for_number(13), None);
        assert_eq!(p.codepage_for_number(14), None);
        assert_eq!(p.qr_command_family(), QrCommandFamily::Unsupported);
        assert_eq!(
            Profile::star_tsp650ii().qr_command_family(),
            QrCommandFamily::EpsonGsParenK
        );
        assert_eq!(
            Profile::star_tsp700ii().qr_command_family(),
            QrCommandFamily::StarEscGsY
        );
        assert_eq!(
            Profile::star_escpos_58().qr_command_family(),
            QrCommandFamily::Unsupported
        );
    }

    #[test]
    fn wide_bar_tables_are_vendor_specific() {
        assert_eq!(Profile::epson_tm_t88().barcode_wide_dots(6), Some(16));
        assert_eq!(Profile::bixolon_srp350().barcode_wide_dots(2), Some(5));
        assert_eq!(Profile::star_tsp700ii().barcode_wide_dots(6), Some(18));
        assert_eq!(Profile::star_tsp700ii().barcode_wide_dots(1), None);
        assert_eq!(Profile::star_tsp700ii().barcode_wide_dots(7), None);
    }

    #[test]
    fn rongta_has_its_own_slots() {
        let p = Profile::rongta_80();
        for (cp, n) in [
            (CodePage::Cp437, 0),
            (CodePage::Cp850, 2),
            (CodePage::Cp866, 7),
            (CodePage::Wpc1252, 16),
            (CodePage::Wpc1253, 17),
            (CodePage::Cp852, 18),
            (CodePage::Cp858, 19),
            (CodePage::Cp737, 24),
            (CodePage::Wpc1254, 25),
            (CodePage::Cp857, 29),
            (CodePage::Iso8859_2, 36),
        ] {
            assert_eq!(p.codepage_number(cp), Some(n), "{cp}");
        }
        assert_eq!(p.codepages().len(), 11);
        assert_eq!(Profile::rongta_58().dots_per_line(), 384);
        assert_eq!(
            Profile::xprinter_80().codepage_number(CodePage::Cp866),
            Some(17)
        );
    }

    #[test]
    fn cutter_and_drawer_capabilities() {
        for p in [
            Profile::epson_tm_t20(),
            Profile::epson_tm_t20_58(),
            Profile::epson_tm_t88(),
            Profile::epson_tm_t88_58(),
            Profile::epson_tm_t88vii(),
            Profile::sunmi_80(),
            Profile::xprinter_80(),
            Profile::rongta_80(),
        ] {
            assert_eq!(p.cutter(), Cutter::PartialOnly, "{}", p.name());
            assert!(p.supports_drawer(), "{}", p.name());
        }
        let sunmi = Profile::sunmi_58();
        assert_eq!(sunmi.cutter(), Cutter::None);
        assert!(!sunmi.supports_drawer());
        assert_eq!(Profile::star_tsp700ii().cutter(), Cutter::FullAndPartial);
    }

    #[test]
    fn overrides() {
        let p = Profile::generic_80()
            .with_codepage(CodePage::Wpc1250, 30)
            .with_codepage(CodePage::Cp852, 9)
            .without_codepage(CodePage::Cp866);
        assert_eq!(p.codepage_number(CodePage::Wpc1250), Some(30));
        assert_eq!(p.codepage_number(CodePage::Cp852), Some(9));
        assert_eq!(p.codepage_number(CodePage::Cp866), None);
        assert_eq!(Profile::xprinter_58().raster_chunk_height(), Some(24));
    }

    #[test]
    fn duplicate_slots_are_evicted_or_rejected() {
        let p = Profile::generic_80().with_codepage(CodePage::Wpc1250, 0);
        assert_eq!(p.codepage_for_number(0), Some(CodePage::Wpc1250));
        assert_eq!(p.codepage_number(CodePage::Cp437), None);
        assert_eq!(p.codepages().iter().filter(|(_, n)| *n == 0).count(), 1);
        assert!(matches!(
            Profile::generic_80().try_with_codepage(CodePage::Wpc1250, 0),
            Err(Error::InvalidArgument(_))
        ));
        assert!(
            Profile::generic_80()
                .try_with_codepage(CodePage::Wpc1250, 45)
                .is_ok()
        );
        assert!(
            Profile::generic_80()
                .try_with_codepage(CodePage::Utf8, 0)
                .is_err()
        );
        let p = Profile::generic_80().with_codepages(&[
            (CodePage::Cp437, 0),
            (CodePage::Cp852, 0),
            (CodePage::Utf8, 9),
        ]);
        assert_eq!(p.codepages(), &[(CodePage::Cp852, 0)]);
    }

    #[test]
    fn bixolon_table_is_complete() {
        let p = Profile::bixolon_srp350();
        for (cp, n) in [
            (CodePage::Wpc1253, 24),
            (CodePage::Wpc1254, 25),
            (CodePage::Wpc1257, 26),
            (CodePage::Wpc1251, 28),
            (CodePage::Cp737, 29),
            (CodePage::Cp857, 37),
            (CodePage::Wpc1250, 47),
        ] {
            assert_eq!(p.codepage_number(cp), Some(n), "{cp}");
        }
        assert_eq!(p.max_qr_module_size(), 7);
        assert_eq!(p.max_raster_height(), 4095);
        assert!(!p.supports_beep());
    }
}
