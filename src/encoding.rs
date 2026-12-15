//! UTF-8 → ESC/POS byte encoding with automatic codepage switching.
//!
//! The [`Encoder`] takes ordinary Rust strings, picks the best codepage of the active
//! [`Profile`] for every run of non-ASCII characters, and emits `ESC t n` only when the
//! printer has to switch tables. Characters no table can print are handled by the
//! [`FallbackPolicy`].

use crate::codepages::CodePage;
use crate::error::{Error, Result};
use crate::profile::{Profile, Utf8Mode};
use crate::tables::{COMPOSITIONS, DECOMPOSITIONS};

/// What to do with a character that none of the profile's codepages contains.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum FallbackPolicy {
    /// Print the closest readable equivalent: `ș → ş` (or `s`), `ő → ö`, `€ → EUR`,
    /// `„ → "`, `— → -`, `ж → zh`, `ł → l`. A Greek or Cyrillic word that no single table
    /// prints completely is romanised as a whole (`Ελλάδα → Ellada`), never letter by
    /// letter. Unknown symbols become `?`. This is the default.
    #[default]
    Transliterate,
    /// Print the given character instead (or `?` if that character is not printable either).
    Replace(char),
    /// Fail with [`Error::UnmappableCharacter`], also for a combining accent that cannot be
    /// composed with its base letter.
    Error,
}

/// Stateful text encoder that tracks the printer's active codepage.
///
/// [`Receipt`](crate::Receipt) uses this internally; it is public for callers who assemble
/// raw byte streams themselves.
///
/// ```
/// use appforge_escpos::{Encoder, Profile};
///
/// let mut enc = Encoder::new(&Profile::epson_tm_80());
/// let mut out = Vec::new();
/// enc.encode_into("Größe 12,50 €", &mut out).unwrap();
/// // ESC t 19 (CP858: ö, ß and € in one table) is emitted once, before the first non-ASCII char.
/// assert_eq!(&out[..6], b"Gr\x1bt\x13\x94");
/// ```
#[derive(Debug, Clone)]
pub struct Encoder {
    codepages: Vec<(CodePage, u8)>,
    utf8: Utf8Mode,
    fallback: FallbackPolicy,
    active: Option<CodePage>,
}

/// Writing system of a letter, for word-level fallback decisions.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Script {
    Greek,
    Cyrillic,
}

fn script(ch: char) -> Option<Script> {
    if !ch.is_alphabetic() {
        return None;
    }
    match u32::from(ch) {
        0x0370..=0x03FF | 0x1F00..=0x1FFF => Some(Script::Greek),
        0x0400..=0x052F => Some(Script::Cyrillic),
        _ => None,
    }
}

impl Encoder {
    /// Creates an encoder for the codepages, UTF-8 mode and fallback policy of `profile`.
    ///
    /// The active codepage starts out unknown, so the first non-ASCII character always
    /// selects its table explicitly.
    #[must_use]
    pub fn new(profile: &Profile) -> Self {
        Self {
            codepages: profile
                .codepages()
                .iter()
                .copied()
                .filter(|(cp, _)| !cp.is_utf8())
                .collect(),
            utf8: profile.utf8_mode(),
            fallback: profile.fallback(),
            active: None,
        }
    }

    /// Changes the fallback policy for subsequent text.
    pub fn set_fallback(&mut self, policy: FallbackPolicy) {
        self.fallback = policy;
    }

    /// Current fallback policy.
    #[must_use]
    pub fn fallback(&self) -> FallbackPolicy {
        self.fallback
    }

    /// Codepage the printer is known to be using, if any.
    #[must_use]
    pub fn active_codepage(&self) -> Option<CodePage> {
        self.active
    }

    /// Forgets the active codepage (call after `ESC @` or after sending raw bytes).
    pub fn reset_state(&mut self) {
        self.active = None;
    }

    fn has_utf8(&self) -> bool {
        self.utf8 != Utf8Mode::None
    }

    /// Returns `true` when `ch` can be printed without a fallback.
    #[must_use]
    pub fn is_printable(&self, ch: char) -> bool {
        is_ascii_printable(ch)
            || (self.has_utf8() && !ch.is_control())
            || self.single_byte_printable(ch)
    }

    /// Number of printer columns `text` occupies once encoded (newlines count as zero).
    ///
    /// Accounts for composed accents, transliterations (`€ → EUR` is three columns when no
    /// table has `€`), zero-width combining marks and double-width CJK characters in UTF-8
    /// mode.
    #[must_use]
    pub fn width(&self, text: &str) -> usize {
        self.layout_text(text)
            .chars()
            .map(|ch| self.glyph_width(ch))
            .sum()
    }

    /// Printer columns of one already resolved glyph.
    pub(crate) fn glyph_width(&self, ch: char) -> usize {
        if ch == '\n' || is_zero_width(ch) {
            0
        } else if self.has_utf8() && is_wide(ch) && !self.single_byte_printable(ch) {
            2
        } else {
            1
        }
    }

    /// The glyphs that will actually be printed for `text`: normalised, composed and with
    /// the fallback policy applied, so layout code measures and wraps what reaches paper
    /// (`€` becomes `EUR` before a cell is wrapped). Under [`FallbackPolicy::Error`]
    /// unprintable characters are kept so that encoding reports them.
    pub(crate) fn layout_text(&self, text: &str) -> String {
        let chars = normalize(text);
        let mut glyphs = Vec::with_capacity(chars.len());
        self.resolve_all(&chars, &mut glyphs, true)
            .map_or_else(|_| chars.iter().collect(), |()| glyphs.iter().collect())
    }

    fn single_byte_printable(&self, ch: char) -> bool {
        is_ascii_printable(ch) || self.codepages.iter().any(|(cp, _)| cp.encode(ch).is_some())
    }

    /// Encodes `text`, appending codepage-switch commands and character bytes to `out`.
    ///
    /// `\n` becomes `LF`. Tabs become spaces, other control characters and the invisible
    /// `U+200B`, `U+FEFF` and `U+00AD` are dropped.
    ///
    /// # Errors
    ///
    /// [`Error::ForbiddenCharacter`] for a Unicode bidirectional control character (under
    /// every policy and in UTF-8 mode), [`Error::UnmappableCharacter`] when the policy is
    /// [`FallbackPolicy::Error`] and a character is not printable. Nothing is appended in
    /// either case.
    pub fn encode_into(&mut self, text: &str, out: &mut Vec<u8>) -> Result<()> {
        let chars = normalize(text);
        let mut glyphs = Vec::with_capacity(chars.len());
        self.resolve_all(&chars, &mut glyphs, false)?;
        let start_len = out.len();
        let start_state = self.active;
        for (i, &ch) in glyphs.iter().enumerate() {
            if ch == '\n' {
                out.push(0x0A);
                continue;
            }
            if is_ascii_printable(ch) {
                out.push(u8::try_from(u32::from(ch)).unwrap_or(b'?'));
                continue;
            }
            let cp = match self.active {
                Some(cp) if cp.can_encode(ch) => cp,
                _ => match self.choose(&glyphs[i..]) {
                    Some(cp) => {
                        self.switch_to(cp, out);
                        cp
                    }
                    None => {
                        // resolve_all() guarantees printability; keep the stream consistent.
                        out.truncate(start_len);
                        self.active = start_state;
                        return Err(Error::UnmappableCharacter(ch));
                    }
                },
            };
            if cp.is_utf8() {
                let mut buf = [0u8; 4];
                out.extend_from_slice(ch.encode_utf8(&mut buf).as_bytes());
            } else if let Some(byte) = cp.encode(ch) {
                out.push(byte);
            }
        }
        Ok(())
    }

    /// Picks the table that prints the longest run of upcoming non-ASCII glyphs.
    fn choose(&self, upcoming: &[char]) -> Option<CodePage> {
        let first = *upcoming.first()?;
        let mut best: Option<(CodePage, usize)> = None;
        for &(cp, _) in &self.codepages {
            if cp.encode(first).is_none() {
                continue;
            }
            let run = upcoming
                .iter()
                .filter(|&&c| c != '\n' && !is_ascii_printable(c))
                .take_while(|&&c| cp.encode(c).is_some())
                .count();
            if best.is_none_or(|(_, len)| run > len) {
                best = Some((cp, run));
            }
        }
        best.map(|(cp, _)| cp)
            .or_else(|| self.has_utf8().then_some(CodePage::Utf8))
    }

    fn switch_to(&mut self, cp: CodePage, out: &mut Vec<u8>) {
        if cp.is_utf8() {
            match self.utf8 {
                // FS ( C pL pH fn=48 m=2 : select UTF-8 character encoding.
                Utf8Mode::EpsonFsParenC => {
                    out.extend_from_slice(&[0x1C, 0x28, 0x43, 0x02, 0x00, 0x30, 0x02]);
                }
                // FS & (double-byte mode) + FS C 0xFF (UTF-8).
                Utf8Mode::SunmiFsC => out.extend_from_slice(&[0x1C, 0x26, 0x1C, 0x43, 0xFF]),
                Utf8Mode::None => {}
            }
        } else {
            if self.active.is_none_or(CodePage::is_utf8) {
                match self.utf8 {
                    // FS ( C pL pH fn=48 m=1 : back to one-byte character codes.
                    Utf8Mode::EpsonFsParenC => {
                        out.extend_from_slice(&[0x1C, 0x28, 0x43, 0x02, 0x00, 0x30, 0x01]);
                    }
                    // FS . : cancel double-byte (UTF-8) mode.
                    Utf8Mode::SunmiFsC => out.extend_from_slice(&[0x1C, 0x2E]),
                    Utf8Mode::None => {}
                }
            }
            let n = self
                .codepages
                .iter()
                .find(|(c, _)| *c == cp)
                .map_or(0, |(_, n)| *n);
            out.extend_from_slice(&[0x1B, 0x74, n]);
        }
        self.active = Some(cp);
    }

    /// Whether one single-byte table (or UTF-8 mode) prints every letter of `run`,
    /// counting the near-identical substitutes of [`equivalent`].
    fn run_is_native(&self, run: &[char]) -> bool {
        if self.has_utf8() {
            return true;
        }
        self.codepages.iter().any(|&(cp, _)| {
            run.iter().all(|&c| {
                cp.encode(c).is_some() || equivalent(c).is_some_and(|e| cp.encode(e).is_some())
            })
        })
    }

    /// Resolves every character of `chars`, applying the fallback policy coherently to
    /// whole Greek and Cyrillic words. `lenient` keeps unprintable characters instead of
    /// failing (used for layout under [`FallbackPolicy::Error`]).
    fn resolve_all(&self, chars: &[char], out: &mut Vec<char>, lenient: bool) -> Result<()> {
        if let Some(&bidi) = chars.iter().find(|&&c| is_bidi_control(c)) {
            return Err(Error::ForbiddenCharacter(bidi));
        }
        let mut i = 0;
        while i < chars.len() {
            let ch = chars[i];
            if ch == '\n' {
                out.push('\n');
                i += 1;
                continue;
            }
            if let Some(s) = script(ch) {
                let end = chars[i..]
                    .iter()
                    .position(|&c| script(c) != Some(s))
                    .map_or(chars.len(), |p| i + p);
                let run = &chars[i..end];
                if !self.run_is_native(run) && self.fallback != FallbackPolicy::Error {
                    for &c in run {
                        self.romanize(c, out)?;
                    }
                    i = end;
                    continue;
                }
                for &c in run {
                    self.resolve_lenient(c, out, lenient)?;
                }
                i = end;
                continue;
            }
            self.resolve_lenient(ch, out, lenient)?;
            i += 1;
        }
        Ok(())
    }

    fn resolve_lenient(&self, ch: char, out: &mut Vec<char>, lenient: bool) -> Result<()> {
        match self.resolve(ch, out, 0) {
            Err(_) if lenient => {
                out.push(ch);
                Ok(())
            }
            other => other,
        }
    }

    /// Fallback for one letter of a word no table prints completely.
    fn romanize(&self, ch: char, out: &mut Vec<char>) -> Result<()> {
        match self.fallback {
            FallbackPolicy::Replace(rep) => {
                out.push(if self.is_printable(rep) { rep } else { '?' });
                Ok(())
            }
            _ => {
                let ascii = transliterate(ch).or_else(|| strip_mark(ch).and_then(transliterate));
                match ascii {
                    Some(s) => out.extend(s.chars()),
                    None => self.resolve(ch, out, 0)?,
                }
                Ok(())
            }
        }
    }

    /// Appends printable glyphs for `ch` according to the fallback policy.
    fn resolve(&self, ch: char, out: &mut Vec<char>, depth: u8) -> Result<()> {
        if self.is_printable(ch) {
            out.push(ch);
            return Ok(());
        }
        if is_invisible(ch) {
            return Ok(());
        }
        if is_combining_mark(ch) {
            // An accent that normalisation could not attach to its letter.
            return match self.fallback {
                FallbackPolicy::Error => Err(Error::UnmappableCharacter(ch)),
                _ => Ok(()),
            };
        }
        match self.fallback {
            FallbackPolicy::Error => Err(Error::UnmappableCharacter(ch)),
            FallbackPolicy::Replace(rep) => {
                out.push(if self.is_printable(rep) { rep } else { '?' });
                Ok(())
            }
            FallbackPolicy::Transliterate => {
                if depth > 4 {
                    out.push('?');
                    return Ok(());
                }
                if let Some(eq) = equivalent(ch).filter(|&e| self.is_printable(e)) {
                    out.push(eq);
                } else if let Some(ascii) = transliterate(ch) {
                    for c in ascii.chars() {
                        self.resolve(c, out, depth + 1)?;
                    }
                } else if let Some(base) = strip_mark(ch) {
                    self.resolve(base, out, depth + 1)?;
                } else {
                    out.push('?');
                }
                Ok(())
            }
        }
    }
}

const fn is_ascii_printable(ch: char) -> bool {
    matches!(ch, ' '..='~')
}

pub(crate) fn is_combining_mark(ch: char) -> bool {
    matches!(u32::from(ch), 0x0300..=0x036F | 0x0483..=0x0489 | 0x1AB0..=0x1AFF | 0x1DC0..=0x1DFF | 0x20D0..=0x20FF | 0xFE20..=0xFE2F)
}

/// The twelve Unicode bidirectional control characters (embeddings, overrides, isolates
/// and marks). They are never printed: see [`Error::ForbiddenCharacter`].
pub(crate) const fn is_bidi_control(ch: char) -> bool {
    matches!(
        ch,
        '\u{202A}'..='\u{202E}' | '\u{2066}'..='\u{2069}' | '\u{200E}' | '\u{200F}' | '\u{061C}'
    )
}

/// Invisible characters that carry no meaning on paper and are removed before script runs
/// are detected, so `Ελλάδ\u{200B}α` romanises as one word.
const fn is_discarded(ch: char) -> bool {
    matches!(ch, '\u{200B}' | '\u{FEFF}' | '\u{00AD}')
}

fn is_invisible(ch: char) -> bool {
    matches!(
        ch,
        '\u{00AD}' | '\u{200B}' | '\u{200C}' | '\u{200D}' | '\u{2060}' | '\u{FEFF}'
    ) || matches!(u32::from(ch), 0xFE00..=0xFE0F | 0xE0100..=0xE01EF)
}

/// Characters that occupy no printer column of their own (combining marks, joiners,
/// variation selectors): they belong to the preceding base character.
pub(crate) fn is_zero_width(ch: char) -> bool {
    is_combining_mark(ch) || is_invisible(ch)
}

/// East Asian wide and fullwidth characters (two printer columns in UTF-8 mode).
pub(crate) fn is_wide(ch: char) -> bool {
    matches!(
        u32::from(ch),
        0x1100..=0x115F
            | 0x2E80..=0x303E
            | 0x3041..=0x33FF
            | 0x3400..=0x4DBF
            | 0x4E00..=0x9FFF
            | 0xA000..=0xA4CF
            | 0xAC00..=0xD7A3
            | 0xF900..=0xFAFF
            | 0xFE30..=0xFE4F
            | 0xFF00..=0xFF60
            | 0xFFE0..=0xFFE6
            | 0x1F300..=0x1F64F
            | 0x1F900..=0x1F9FF
            | 0x20000..=0x2FFFD
            | 0x30000..=0x3FFFD
    )
}

/// Normalizes line endings and control characters and composes `base + combining mark`
/// sequences (NFD input, as produced by macOS file names) into precomposed characters.
/// A second mark is composed with the result of the first (`o + ̈ + ̄ → ȫ`).
pub(crate) fn normalize(text: &str) -> Vec<char> {
    let mut out: Vec<char> = Vec::with_capacity(text.len());
    for ch in text.chars() {
        match ch {
            '\r' => {}
            '\n' => out.push('\n'),
            '\t' => out.push(' '),
            c if c.is_control() || is_discarded(c) => {}
            c if is_combining_mark(c) => {
                if let Some(composed) = out.last().and_then(|&base| compose(base, c)) {
                    if let Some(last) = out.last_mut() {
                        *last = composed;
                    }
                } else {
                    out.push(c);
                }
            }
            c => out.push(c),
        }
    }
    out
}

fn compose(base: char, mark: char) -> Option<char> {
    COMPOSITIONS
        .binary_search_by(|&(b, m, _)| (b, m).cmp(&(base, mark)))
        .ok()
        .map(|i| COMPOSITIONS[i].2)
}

fn strip_mark(ch: char) -> Option<char> {
    DECOMPOSITIONS
        .binary_search_by(|&(p, _, _)| p.cmp(&ch))
        .ok()
        .map(|i| DECOMPOSITIONS[i].1)
}

/// Visually equivalent characters that are more widely available in printer ROMs.
const fn equivalent(ch: char) -> Option<char> {
    Some(match ch {
        // Romanian comma-below letters → the cedilla forms found in CP852 / WPC1250.
        'ș' => 'ş',
        'Ș' => 'Ş',
        'ț' => 'ţ',
        'Ț' => 'Ţ',
        // Hungarian double acute → diaeresis, the long-standing typewriter convention.
        'ő' => 'ö',
        'Ő' => 'Ö',
        'ű' => 'ü',
        'Ű' => 'Ü',
        // Ukrainian / Belarusian letters missing from CP866.
        'і' => 'i',
        'І' => 'I',
        'ї' => 'ï',
        'Ї' => 'Ï',
        'ґ' => 'г',
        'Ґ' => 'Г',
        // Typographic symbols with close single-byte relatives.
        'µ' => 'μ',
        '\u{2212}' => '-',
        _ => return None,
    })
}

/// ASCII spellings for characters without a single-byte equivalent.
#[allow(clippy::too_many_lines)]
const fn transliterate(ch: char) -> Option<&'static str> {
    Some(match ch {
        '\u{00A0}' | '\u{2000}'..='\u{200A}' | '\u{202F}' | '\u{205F}' | '\u{3000}' => " ",
        '‘' | '’' | '‚' | '‛' | '′' | '`' | '´' => "'",
        '“' | '”' | '„' | '‟' | '″' | '«' | '»' => "\"",
        '‹' => "<",
        '›' => ">",
        '‐' | '‑' | '‒' | '–' | '—' | '―' => "-",
        '…' => "...",
        '•' | '‣' | '∙' => "*",
        '·' => ".",
        '€' => "EUR",
        '£' => "GBP",
        '¥' => "JPY",
        '₽' => "RUB",
        '₺' => "TRY",
        '₴' => "UAH",
        '₹' => "INR",
        '¢' => "c",
        '™' => "TM",
        '©' => "(C)",
        '®' => "(R)",
        '°' => "o",
        '×' => "x",
        '÷' => "/",
        '½' => "1/2",
        '¼' => "1/4",
        '¾' => "3/4",
        '‰' => "%o",
        '№' => "No",
        '§' => "S",
        '¶' => "P",
        '¡' => "!",
        '¿' => "?",
        'ß' => "ss",
        'ẞ' => "SS",
        'Ł' => "L",
        'ł' => "l",
        'Đ' | 'Ð' => "D",
        'đ' | 'ð' => "d",
        'Ø' => "O",
        'ø' => "o",
        'Æ' => "AE",
        'æ' => "ae",
        'Œ' => "OE",
        'œ' => "oe",
        'Þ' => "TH",
        'þ' => "th",
        'ı' => "i",
        'Ħ' => "H",
        'ħ' => "h",
        'Ŧ' => "T",
        'ŧ' => "t",
        'ŀ' => "l",
        'Ŀ' => "L",
        // Cyrillic (scholarly-practical romanization).
        'а' => "a",
        'б' => "b",
        'в' => "v",
        'г' => "g",
        'д' => "d",
        'е' | 'э' | 'є' => "e",
        'ё' => "yo",
        'ж' => "zh",
        'з' => "z",
        'и' => "i",
        'й' | 'ы' => "y",
        'к' => "k",
        'л' => "l",
        'м' => "m",
        'н' => "n",
        'о' => "o",
        'п' => "p",
        'р' => "r",
        'с' => "s",
        'т' => "t",
        'у' => "u",
        'ф' => "f",
        'х' => "kh",
        'ц' => "ts",
        'ч' => "ch",
        'ш' => "sh",
        'щ' => "shch",
        'ъ' | 'ь' => "",
        'ю' => "yu",
        'я' => "ya",
        'А' => "A",
        'Б' => "B",
        'В' => "V",
        'Г' => "G",
        'Д' => "D",
        'Е' | 'Э' | 'Є' => "E",
        'Ё' => "Yo",
        'Ж' => "Zh",
        'З' => "Z",
        'И' => "I",
        'Й' | 'Ы' => "Y",
        'К' => "K",
        'Л' => "L",
        'М' => "M",
        'Н' => "N",
        'О' => "O",
        'П' => "P",
        'Р' => "R",
        'С' => "S",
        'Т' => "T",
        'У' => "U",
        'Ф' => "F",
        'Х' => "Kh",
        'Ц' => "Ts",
        'Ч' => "Ch",
        'Ш' => "Sh",
        'Щ' => "Shch",
        'Ъ' | 'Ь' => "",
        'Ю' => "Yu",
        'Я' => "Ya",
        // Greek (ELOT 743 style).
        'α' => "a",
        'β' => "v",
        'γ' => "g",
        'δ' => "d",
        'ε' => "e",
        'ζ' => "z",
        'η' | 'ι' => "i",
        'θ' => "th",
        'κ' => "k",
        'λ' => "l",
        'μ' => "m",
        'ν' => "n",
        'ξ' => "x",
        'ο' | 'ω' => "o",
        'π' => "p",
        'ρ' => "r",
        'σ' | 'ς' => "s",
        'τ' => "t",
        'υ' => "y",
        'φ' => "f",
        'χ' => "ch",
        'ψ' => "ps",
        'Α' => "A",
        'Β' => "V",
        'Γ' => "G",
        'Δ' => "D",
        'Ε' => "E",
        'Ζ' => "Z",
        'Η' | 'Ι' => "I",
        'Θ' => "Th",
        'Κ' => "K",
        'Λ' => "L",
        'Μ' => "M",
        'Ν' => "N",
        'Ξ' => "X",
        'Ο' | 'Ω' => "O",
        'Π' => "P",
        'Ρ' => "R",
        'Σ' => "S",
        'Τ' => "T",
        'Υ' => "Y",
        'Φ' => "F",
        'Χ' => "Ch",
        'Ψ' => "Ps",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ascii_only() -> Profile {
        Profile::generic_80().with_codepages(&[(CodePage::Cp437, 0)])
    }

    #[test]
    fn nfd_input_is_composed() {
        let chars = normalize("A\u{301}rvi\u{301}zt\u{171}ro\u{30B}");
        assert_eq!(chars.iter().collect::<String>(), "Árvíztűrő");
    }

    #[test]
    fn transliteration_chain() {
        let enc = Encoder::new(&ascii_only());
        let mut out = Vec::new();
        for ch in ['ș', 'ő', '€', '„', '—', 'ж', 'ł', 'ǖ'] {
            enc.resolve(ch, &mut out, 0).unwrap();
        }
        // CP437 has ö and ü but not ş: ș falls through to the bare letter.
        assert_eq!(out.iter().collect::<String>(), "söEUR\"-zhlü");
    }

    #[test]
    fn width_counts_transliterations() {
        let enc = Encoder::new(&ascii_only());
        assert_eq!(enc.width("12 €"), 6);
        assert_eq!(enc.width("e\u{301}"), 1);
        assert_eq!(enc.layout_text("€ ł"), "EUR l");
    }

    #[test]
    fn error_policy_rejects_without_side_effects() {
        let mut enc = Encoder::new(&ascii_only().with_fallback(FallbackPolicy::Error));
        let mut out = vec![1];
        assert!(matches!(
            enc.encode_into("ok ő", &mut out),
            Err(Error::UnmappableCharacter('ő'))
        ));
        assert_eq!(out, vec![1]);
    }

    #[test]
    fn error_policy_rejects_stray_combining_marks() {
        let mut enc = Encoder::new(&ascii_only().with_fallback(FallbackPolicy::Error));
        let mut out = Vec::new();
        assert!(matches!(
            enc.encode_into("x\u{0301}", &mut out),
            Err(Error::UnmappableCharacter('\u{0301}'))
        ));
        assert!(out.is_empty());
        // Composable marks are fine under the strict policy.
        enc.encode_into("e\u{0301}", &mut out).unwrap();
        assert_eq!(out, [0x1B, b't', 0, 0x82]);
    }

    #[test]
    fn greek_and_cyrillic_words_fall_back_as_a_whole() {
        let enc = Encoder::new(&ascii_only());
        assert_eq!(enc.layout_text("Ελλάδα Αθήνα"), "Ellada Athina");
        assert_eq!(enc.layout_text("Привет"), "Privet");
        // Lone symbols that CP437 has stay native.
        assert_eq!(enc.layout_text("2π r, α=5"), "2π r, α=5");
        let enc = Encoder::new(&Profile::epson_tm_80());
        assert_eq!(enc.layout_text("Ελλάδα"), "Ελλάδα");
    }

    #[test]
    fn invisible_characters_do_not_split_script_runs() {
        let enc = Encoder::new(&ascii_only());
        assert_eq!(enc.layout_text("Ελλάδ\u{200B}α"), "Ellada");
        assert_eq!(enc.layout_text("При\u{00AD}вет\u{FEFF}"), "Privet");
    }

    #[test]
    fn bidi_controls_are_rejected_in_every_mode() {
        use crate::profile::Utf8Mode;
        for profile in [
            ascii_only(),
            Profile::epson_tm_t88vii(),
            Profile::sunmi_58().with_utf8_mode(Utf8Mode::SunmiFsC),
        ] {
            for bidi in [
                '\u{202A}', '\u{202B}', '\u{202C}', '\u{202D}', '\u{202E}', '\u{2066}', '\u{2067}',
                '\u{2068}', '\u{2069}', '\u{200E}', '\u{200F}', '\u{061C}',
            ] {
                let mut enc = Encoder::new(&profile);
                let mut out = Vec::new();
                let text = format!("a{bidi}b");
                assert!(matches!(
                    enc.encode_into(&text, &mut out),
                    Err(Error::ForbiddenCharacter(c)) if c == bidi
                ));
                assert!(out.is_empty());
            }
        }
    }

    #[test]
    fn sunmi_utf8_command() {
        use crate::profile::Utf8Mode;
        let p = Profile::sunmi_80().with_utf8_mode(Utf8Mode::SunmiFsC);
        let mut enc = Encoder::new(&p);
        let mut out = Vec::new();
        enc.encode_into("é東", &mut out).unwrap();
        assert_eq!(
            out,
            [
                &[0x1C, 0x2E, 0x1B, b't', 0, 0x82][..],
                &[0x1C, 0x26, 0x1C, 0x43, 0xFF, 0xE6, 0x9D, 0xB1]
            ]
            .concat()
        );
    }
}
