//! Sending receipts to printers over TCP (port 9100), device files or any `io::Write`.

use std::fmt;
use std::fs::{File, OpenOptions};
use std::io::Write;
use std::net::{TcpStream, ToSocketAddrs};
use std::path::Path;
use std::time::Duration;

use crate::error::{Error, Result};
use crate::profile::Profile;
use crate::receipt::Receipt;

/// Connect, read and write timeout used by [`Printer::connect_tcp`].
pub const DEFAULT_TCP_TIMEOUT: Duration = Duration::from_secs(10);

/// A printer connection paired with its [`Profile`].
///
/// ```
/// use appforge_escpos::{Printer, Profile};
///
/// // Any `io::Write` works: a Vec for tests, a serial port, a USB handle...
/// let mut printer = Printer::new(Vec::new(), Profile::generic_58());
/// let receipt = printer.receipt().line("Hello").cut();
/// printer.print(&receipt)?;
/// assert!(printer.get_ref().ends_with(b"Hello\n\x1dVB\x00"));
/// # Ok::<(), appforge_escpos::Error>(())
/// ```
pub struct Printer<W: Write> {
    writer: W,
    profile: Profile,
}

impl<W: Write> fmt::Debug for Printer<W> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("Printer")
            .field("profile", &self.profile.name())
            .finish_non_exhaustive()
    }
}

impl Printer<TcpStream> {
    /// Connects to a network printer (usually `host:9100`) with
    /// [`DEFAULT_TCP_TIMEOUT`] for connecting, reading and writing.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when no resolved address accepts the connection.
    pub fn connect_tcp(addr: impl ToSocketAddrs, profile: Profile) -> Result<Self> {
        Self::connect_tcp_timeout(addr, DEFAULT_TCP_TIMEOUT, profile)
    }

    /// Connects with an explicit timeout, also applied to reads and writes. Enables
    /// `TCP_NODELAY` so short commands (cash drawer, cut) are sent immediately.
    ///
    /// # Errors
    ///
    /// [`Error::InvalidArgument`] for a zero timeout, [`Error::Io`] when connecting fails.
    pub fn connect_tcp_timeout(
        addr: impl ToSocketAddrs,
        timeout: Duration,
        profile: Profile,
    ) -> Result<Self> {
        if timeout.is_zero() {
            return Err(Error::InvalidArgument("timeout must be non-zero".into()));
        }
        let mut last_err = None;
        for candidate in addr.to_socket_addrs()? {
            match TcpStream::connect_timeout(&candidate, timeout) {
                Ok(stream) => {
                    stream.set_nodelay(true)?;
                    stream.set_read_timeout(Some(timeout))?;
                    stream.set_write_timeout(Some(timeout))?;
                    return Ok(Self::new(stream, profile));
                }
                Err(err) => last_err = Some(err),
            }
        }
        Err(Error::Io(last_err.unwrap_or_else(|| {
            std::io::Error::new(
                std::io::ErrorKind::InvalidInput,
                "address resolved to nothing",
            )
        })))
    }
}

impl Printer<File> {
    /// Opens a device file for writing, e.g. `/dev/usb/lp0` on Linux.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the device cannot be opened (missing, or no permission: add the
    /// user to the `lp` group on most distributions).
    pub fn open_device(path: impl AsRef<Path>, profile: Profile) -> Result<Self> {
        let file = OpenOptions::new().write(true).open(path)?;
        Ok(Self::new(file, profile))
    }
}

impl<W: Write> Printer<W> {
    /// Wraps any writer.
    pub fn new(writer: W, profile: Profile) -> Self {
        Self { writer, profile }
    }

    /// The printer's profile.
    #[must_use]
    pub fn profile(&self) -> &Profile {
        &self.profile
    }

    /// Starts a [`Receipt`] laid out for this printer.
    pub fn receipt(&self) -> Receipt {
        Receipt::new(self.profile.clone())
    }

    /// Builds `receipt` and sends it.
    ///
    /// # Errors
    ///
    /// Any deferred builder error, or [`Error::Io`].
    pub fn print(&mut self, receipt: &Receipt) -> Result<()> {
        let bytes = receipt.build()?;
        self.write_all(&bytes)
    }

    /// Sends raw bytes and flushes.
    ///
    /// # Errors
    ///
    /// [`Error::Io`] when the write or flush fails.
    pub fn write_all(&mut self, bytes: &[u8]) -> Result<()> {
        self.writer.write_all(bytes)?;
        self.writer.flush()?;
        Ok(())
    }

    /// Borrows the underlying writer.
    pub fn get_ref(&self) -> &W {
        &self.writer
    }

    /// Mutably borrows the underlying writer.
    pub fn get_mut(&mut self) -> &mut W {
        &mut self.writer
    }

    /// Returns the underlying writer.
    pub fn into_inner(self) -> W {
        self.writer
    }
}
