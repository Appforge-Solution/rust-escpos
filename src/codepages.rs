//! Single-byte character tables supported by ESC/POS printers.
//!
//! Every table maps the upper half (`0x80..=0xFF`) of the codepage to Unicode. The data is
//! generated from the Unicode Consortium vendor mapping files, so `Cp852` puts `ő` at `0x8B`,
//! `Cp858` puts `€` at `0xD5` and `Wpc1250` puts `€` at `0x80`, exactly as the printer ROMs do.
//! The lower half is plain printable ASCII (`0x20..=0x7E`) in every table.

use crate::tables;

/// A character table the printer can switch to with `ESC t n` (or UTF-8 mode).
///
/// Which tables a printer has, and under which `ESC t` number, is described by its
/// [`Profile`](crate::Profile).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
#[non_exhaustive]
pub enum CodePage {
    /// IBM PC USA (box drawing, a few Western accents). Factory default of most printers.
    Cp437,
    /// IBM PC Multilingual Latin-1 (Western Europe).
    Cp850,
    /// CP850 with `€` at `0xD5` (replaces the dotless `ı`).
    Cp858,
    /// IBM PC Latin-2: Hungarian, Polish, Czech, Slovak, Croatian, Slovenian, Romanian (cedilla).
    Cp852,
    /// Windows Central European, including Hungarian `ő`/`ű` and `€` at `0x80`.
    Wpc1250,
    /// Windows Cyrillic.
    Wpc1251,
    /// Windows Western European (Latin-1 superset) with `€` at `0x80`.
    Wpc1252,
    /// Windows Greek.
    Wpc1253,
    /// Windows Turkish.
    Wpc1254,
    /// Windows Baltic (Lithuanian, Latvian, Estonian).
    Wpc1257,
    /// IBM PC Cyrillic (Russian, Ukrainian partially).
    Cp866,
    /// IBM PC Greek.
    Cp737,
    /// IBM PC Turkish.
    Cp857,
    /// ISO 8859-2 (Latin-2: Central European, including Hungarian `ő`/`ű`). Rongta RP326 /
    /// RP332 slot 36.
    Iso8859_2,
    /// UTF-8 pass-through, selected with `FS ( C` on printers that support it.
    Utf8,
}

impl CodePage {
    /// Every codepage the crate knows about, in declaration order.
    pub const ALL: [CodePage; 15] = [
        CodePage::Cp437,
        CodePage::Cp850,
        CodePage::Cp858,
        CodePage::Cp852,
        CodePage::Wpc1250,
        CodePage::Wpc1251,
        CodePage::Wpc1252,
        CodePage::Wpc1253,
        CodePage::Wpc1254,
        CodePage::Wpc1257,
        CodePage::Cp866,
        CodePage::Cp737,
        CodePage::Cp857,
        CodePage::Iso8859_2,
        CodePage::Utf8,
    ];

    /// Conventional name of the table, e.g. `"CP852"`.
    #[must_use]
    pub const fn name(self) -> &'static str {
        match self {
            Self::Cp437 => "CP437",
            Self::Cp850 => "CP850",
            Self::Cp858 => "CP858",
            Self::Cp852 => "CP852",
            Self::Wpc1250 => "WPC1250",
            Self::Wpc1251 => "WPC1251",
            Self::Wpc1252 => "WPC1252",
            Self::Wpc1253 => "WPC1253",
            Self::Wpc1254 => "WPC1254",
            Self::Wpc1257 => "WPC1257",
            Self::Cp866 => "CP866",
            Self::Cp737 => "CP737",
            Self::Cp857 => "CP857",
            Self::Iso8859_2 => "ISO8859-2",
            Self::Utf8 => "UTF-8",
        }
    }

    fn table(self) -> Option<&'static [u16; 128]> {
        Some(match self {
            Self::Cp437 => &tables::CP437,
            Self::Cp850 => &tables::CP850,
            Self::Cp858 => &tables::CP858,
            Self::Cp852 => &tables::CP852,
            Self::Wpc1250 => &tables::WPC1250,
            Self::Wpc1251 => &tables::WPC1251,
            Self::Wpc1252 => &tables::WPC1252,
            Self::Wpc1253 => &tables::WPC1253,
            Self::Wpc1254 => &tables::WPC1254,
            Self::Wpc1257 => &tables::WPC1257,
            Self::Cp866 => &tables::CP866,
            Self::Cp737 => &tables::CP737,
            Self::Cp857 => &tables::CP857,
            Self::Iso8859_2 => &tables::ISO8859_2,
            Self::Utf8 => return None,
        })
    }

    /// Returns `true` for [`CodePage::Utf8`].
    #[must_use]
    pub const fn is_utf8(self) -> bool {
        matches!(self, Self::Utf8)
    }

    /// Single byte for `ch` in this table, if the table contains it.
    ///
    /// Printable ASCII maps to itself. Control characters and `DEL` are never encodable.
    /// Always `None` for [`CodePage::Utf8`] (use [`CodePage::can_encode`] instead).
    ///
    /// ```
    /// use appforge_escpos::CodePage;
    /// assert_eq!(CodePage::Cp852.encode('ő'), Some(0x8B));
    /// assert_eq!(CodePage::Cp858.encode('€'), Some(0xD5));
    /// assert_eq!(CodePage::Cp437.encode('ő'), None);
    /// ```
    #[must_use]
    pub fn encode(self, ch: char) -> Option<u8> {
        let table = self.table()?;
        let code = u32::from(ch);
        if (0x20..0x7F).contains(&code) {
            return u8::try_from(code).ok();
        }
        // C0/C1 controls, DEL and astral characters are never in a single-byte table.
        if code < 0xA0 {
            return None;
        }
        let code = u16::try_from(code).ok()?;
        table
            .iter()
            .position(|&u| u == code)
            .and_then(|i| u8::try_from(i + 0x80).ok())
    }

    /// Unicode character printed for `byte`, if the byte is assigned.
    ///
    /// For [`CodePage::Utf8`] only ASCII bytes decode on their own.
    #[must_use]
    pub fn decode(self, byte: u8) -> Option<char> {
        if (0x20..0x7F).contains(&byte) {
            return Some(char::from(byte));
        }
        if byte < 0x80 {
            return None;
        }
        let table = self.table()?;
        let code = table[usize::from(byte - 0x80)];
        if code == 0 {
            None
        } else {
            char::from_u32(u32::from(code))
        }
    }

    /// Returns `true` when `ch` is printable in this table.
    #[must_use]
    pub fn can_encode(self, ch: char) -> bool {
        if self.is_utf8() {
            !ch.is_control()
        } else {
            self.encode(ch).is_some()
        }
    }
}

impl std::fmt::Display for CodePage {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(self.name())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_round_trip_every_assigned_byte() {
        for cp in CodePage::ALL {
            if cp.is_utf8() {
                continue;
            }
            for byte in 0x20..=0xFFu8 {
                if let Some(ch) = cp.decode(byte) {
                    assert_eq!(cp.encode(ch), Some(byte), "{cp} byte {byte:#04X} -> {ch:?}");
                }
            }
        }
    }

    #[test]
    fn well_known_positions() {
        assert_eq!(CodePage::Cp852.encode('ő'), Some(0x8B));
        assert_eq!(CodePage::Cp852.encode('Ő'), Some(0x8A));
        assert_eq!(CodePage::Cp852.encode('ű'), Some(0xFB));
        assert_eq!(CodePage::Cp852.encode('Ű'), Some(0xEB));
        assert_eq!(CodePage::Cp858.encode('€'), Some(0xD5));
        assert_eq!(CodePage::Wpc1250.encode('€'), Some(0x80));
        assert_eq!(CodePage::Wpc1252.encode('€'), Some(0x80));
        assert_eq!(CodePage::Wpc1250.encode('ő'), Some(0xF5));
        assert_eq!(CodePage::Cp437.encode('é'), Some(0x82));
        assert_eq!(CodePage::Cp866.encode('Ж'), Some(0x86));
        assert_eq!(CodePage::Wpc1251.encode('ж'), Some(0xE6));
        assert_eq!(CodePage::Cp737.encode('Ω'), Some(0x97));
        assert_eq!(CodePage::Cp857.encode('ğ'), Some(0xA7));
        assert_eq!(CodePage::Wpc1254.encode('ş'), Some(0xFE));
        assert_eq!(CodePage::Wpc1257.encode('ž'), Some(0xFE));
        assert_eq!(CodePage::Iso8859_2.encode('ő'), Some(0xF5));
        assert_eq!(CodePage::Iso8859_2.encode('Ű'), Some(0xDB));
        assert_eq!(CodePage::Iso8859_2.decode(0x85), None);
    }

    #[test]
    fn controls_are_never_encodable() {
        for cp in CodePage::ALL {
            assert_eq!(cp.encode('\n'), None);
            assert_eq!(cp.encode('\u{1b}'), None);
            assert_eq!(cp.encode('\u{7f}'), None);
            assert_eq!(cp.encode('\u{81}'), None);
        }
        assert_eq!(CodePage::Wpc1252.decode(0x81), None);
    }
}
