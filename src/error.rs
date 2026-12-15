//! Error type shared by every fallible operation in the crate.

use std::fmt;

/// Result alias used throughout the crate.
pub type Result<T, E = Error> = std::result::Result<T, E>;

/// Everything that can go wrong while building or sending a receipt.
#[derive(Debug)]
#[non_exhaustive]
pub enum Error {
    /// Reading from or writing to the printer (or a file) failed.
    Io(std::io::Error),
    /// A character cannot be printed with any codepage of the active profile and the
    /// fallback policy is [`FallbackPolicy::Error`](crate::FallbackPolicy::Error). Also
    /// reported for a combining mark that cannot be composed with its base letter.
    UnmappableCharacter(char),
    /// Text or QR data contains a Unicode bidirectional control character (`U+202A..=U+202E`,
    /// `U+2066..=U+2069`, `U+200E`, `U+200F`, `U+061C`). These can visually reorder what a
    /// customer or a log reader sees, so they are rejected under every
    /// [`FallbackPolicy`](crate::FallbackPolicy) and in UTF-8 mode alike.
    ForbiddenCharacter(char),
    /// A builder argument is outside its documented range.
    InvalidArgument(String),
    /// A column layout cannot be satisfied (no columns, a zero width or weight, fixed
    /// widths plus gaps wider than the line, or arithmetic overflow).
    InvalidLayout(String),
    /// A 1D barcode payload does not satisfy the symbology rules.
    InvalidBarcode {
        /// Symbology the payload was validated against.
        symbology: crate::Symbology,
        /// Human-readable explanation.
        reason: String,
    },
    /// QR code payload is empty or too long for the selected error-correction level.
    InvalidQr(String),
    /// A QR code or barcode, including its quiet zones, is wider than the printable line.
    SymbolTooWide {
        /// Dots the symbol needs, quiet zones included.
        required: u32,
        /// Printable dots per line of the profile.
        available: u16,
    },
    /// The profile does not support the requested feature (for example a QR code on a
    /// printer whose QR command family is unknown).
    UnsupportedFeature(String),
    /// A binary payload (QR data, barcode or image command) would contain a printer
    /// real-time command sequence (`DLE EOT`, `DLE ENQ`, `DLE DC4`) that could not be
    /// neutralised.
    RealtimeCommandInPayload(String),
    /// Pixel buffer length does not match `width × height × channels`.
    InvalidBitmap(String),
    /// Image dimensions exceed the configured safety limits.
    ImageTooLarge {
        /// Offending width in pixels.
        width: u32,
        /// Offending height in pixels.
        height: u32,
    },
    /// The image could not be decoded (PNG/JPEG data was corrupt or unsupported).
    ImageDecode(String),
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(err) => write!(f, "printer I/O error: {err}"),
            Self::UnmappableCharacter(ch) => write!(
                f,
                "character U+{:04X} is not printable with the profile's codepages",
                u32::from(*ch)
            ),
            Self::ForbiddenCharacter(ch) => write!(
                f,
                "character U+{:04X} is a bidirectional control and is never printed",
                u32::from(*ch)
            ),
            Self::InvalidArgument(msg) => write!(f, "invalid argument: {msg}"),
            Self::InvalidLayout(msg) => write!(f, "invalid column layout: {msg}"),
            Self::InvalidBarcode { symbology, reason } => {
                write!(f, "invalid {} barcode: {reason}", symbology.name())
            }
            Self::InvalidQr(msg) => write!(f, "invalid QR code: {msg}"),
            Self::SymbolTooWide {
                required,
                available,
            } => write!(
                f,
                "symbol needs {required} dots including quiet zones, the printer has {available}"
            ),
            Self::UnsupportedFeature(msg) => write!(f, "unsupported by this profile: {msg}"),
            Self::RealtimeCommandInPayload(msg) => {
                write!(f, "payload would contain a real-time command: {msg}")
            }
            Self::InvalidBitmap(msg) => write!(f, "invalid bitmap: {msg}"),
            Self::ImageTooLarge { width, height } => {
                write!(
                    f,
                    "image of {width}x{height} pixels exceeds the safety limits"
                )
            }
            Self::ImageDecode(msg) => write!(f, "image decoding failed: {msg}"),
        }
    }
}

impl Error {
    /// Owned copy for builders that report a stored error more than once.
    pub(crate) fn duplicate(&self) -> Self {
        match self {
            Self::Io(err) => Self::Io(std::io::Error::new(err.kind(), err.to_string())),
            Self::UnmappableCharacter(ch) => Self::UnmappableCharacter(*ch),
            Self::ForbiddenCharacter(ch) => Self::ForbiddenCharacter(*ch),
            Self::InvalidArgument(msg) => Self::InvalidArgument(msg.clone()),
            Self::InvalidLayout(msg) => Self::InvalidLayout(msg.clone()),
            Self::InvalidBarcode { symbology, reason } => Self::InvalidBarcode {
                symbology: *symbology,
                reason: reason.clone(),
            },
            Self::InvalidQr(msg) => Self::InvalidQr(msg.clone()),
            Self::SymbolTooWide {
                required,
                available,
            } => Self::SymbolTooWide {
                required: *required,
                available: *available,
            },
            Self::UnsupportedFeature(msg) => Self::UnsupportedFeature(msg.clone()),
            Self::RealtimeCommandInPayload(msg) => Self::RealtimeCommandInPayload(msg.clone()),
            Self::InvalidBitmap(msg) => Self::InvalidBitmap(msg.clone()),
            Self::ImageTooLarge { width, height } => Self::ImageTooLarge {
                width: *width,
                height: *height,
            },
            Self::ImageDecode(msg) => Self::ImageDecode(msg.clone()),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io(err) => Some(err),
            _ => None,
        }
    }
}

impl From<std::io::Error> for Error {
    fn from(err: std::io::Error) -> Self {
        Self::Io(err)
    }
}
