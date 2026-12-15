//! # appforge-escpos
//!
//! Print ESC/POS receipts in a few lines of Rust: automatic codepage switching for
//! Hungarian, German, Polish, Czech, Romanian, Cyrillic, Greek and Turkish text, PNG/JPEG
//! logos with dithering, native QR codes, 1D barcodes and a zero-hardware preview decoder.
//!
//! ```no_run
//! use appforge_escpos::{Printer, Profile, Receipt};
//!
//! let mut printer = Printer::connect_tcp("192.168.1.50:9100", Profile::epson_tm_80())?;
//! let receipt = Receipt::new(Profile::epson_tm_80())
//!     .title("Bistro Alpha")
//!     .center("1054 Budapest, Example u. 1.")
//!     .rule()
//!     .key_value("Espresso", "990 Ft")
//!     .key_value("Kürtőskalács (fahéjas)", "1 850 Ft")
//!     .rule()
//!     .bold(true).key_value("ÖSSZESEN", "2 840 Ft").bold(false)
//!     .qr("https://example.org/receipt/42")?
//!     .feed(3)
//!     .cut();
//! printer.print(&receipt)?;
//! # Ok::<(), appforge_escpos::Error>(())
//! ```
//!
//! ## Features
//!
//! - `image` (default): `Receipt::image_bytes`, `Receipt::image_file` and
//!   `Receipt::dynamic_image` through the `image` crate with only the PNG and JPEG
//!   decoders. Without it the crate has **no dependencies**; [`Receipt::bitmap`] still prints
//!   raw pixels.
//!
//! ## How text is encoded
//!
//! Each [`Profile`] lists the codepages the printer has and their `ESC t` numbers. For every
//! run of non-ASCII characters the [`Encoder`] picks the table that covers the longest run,
//! switches only when needed, and applies the [`FallbackPolicy`] to anything no table has.
//!
//! ## Real-time command safety
//!
//! Printers execute `DLE EOT`, `DLE ENQ` and `DLE DC4` (`10 04`, `10 05`, `10 14`) even
//! inside image, QR and barcode data, so a logo could pulse the cash drawer. Under the
//! default [`RealtimeGuard::Safe`] the crate disables `DLE DC4` with `GS ( D` on Epson
//! profiles, clears the one dot that would complete such a sequence in images, routes
//! Code 128 digit pairs around it and rejects QR payloads that contain it. Text methods strip
//! every control character, QR data rejects control bytes other than `\t` `\n` `\r`, and
//! Unicode bidirectional controls fail with [`Error::ForbiddenCharacter`] everywhere. See
//! [`contains_realtime_command`].

#![cfg_attr(docsrs, feature(doc_cfg))]

mod barcode;
mod codepages;
mod encoding;
mod error;
mod preview;
mod profile;
pub mod raster;
mod realtime;
mod receipt;
mod tables;
mod text;
mod transport;

pub use barcode::{BarcodeOptions, HriPosition, QrErrorCorrection, QrOptions, Symbology};
pub use codepages::CodePage;
pub use encoding::{Encoder, FallbackPolicy};
pub use error::{Error, Result};
pub use preview::{PREVIEW_MAX_BYTES, preview, preview_with, preview_with_limit};
pub use profile::{Buzzer, Cutter, Profile, QrCommandFamily, Resolution, Utf8Mode};
pub use raster::{Bitmap, Dither, ImageMode, ImageOptions, PixelFormat};
pub use realtime::{RealtimeGuard, contains_realtime_command};
pub use receipt::{Align, DrawerPin, Font, Receipt};
pub use text::Column;
pub use transport::{DEFAULT_TCP_TIMEOUT, Printer};

#[cfg(feature = "image")]
#[cfg_attr(docsrs, doc(cfg(feature = "image")))]
pub use image;
