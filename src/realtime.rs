//! Protection against printer real-time commands hidden in binary payloads.
//!
//! Epson-compatible printers watch the incoming byte stream for the real-time commands
//! `DLE EOT` (`10 04`), `DLE ENQ` (`10 05`) and `DLE DC4` (`10 14`) *even inside the
//! parameters of other commands*, such as raster image data, QR code data or Code 128
//! code set C values. A logo whose pixels happen to spell `10 14 01 00 01` would pulse the
//! cash drawer; `10 05 02` would clear the receive buffer mid-receipt.
//!
//! With [`RealtimeGuard::Safe`] (the default) the crate:
//!
//! - sends `GS ( D` to disable `DLE DC4` fn 1 (drawer pulse) and fn 2 (power off) on
//!   profiles that support it (Epson);
//! - clears the single dot that would complete a hazardous sequence in raster images;
//! - switches Code 128 from code set C to code set B for digit pairs that would encode
//!   `10 04`, `10 05` or `10 14`;
//! - rejects QR payloads (and any other command) that still contain such a sequence with
//!   [`Error::RealtimeCommandInPayload`](crate::Error::RealtimeCommandInPayload).
//!
//! `DLE EOT` and `DLE ENQ` cannot be disabled on any model, so the byte-level checks run on
//! every profile, with or without `GS ( D`.

/// Whether binary payloads are checked for real-time command sequences.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum RealtimeGuard {
    /// Disable `DLE DC4` with `GS ( D` where supported, neutralise or reject every
    /// `10 04` / `10 05` / `10 14` sequence in generated commands. The default.
    #[default]
    Safe,
    /// Emit payloads unchanged. Only for printers known to ignore real-time commands
    /// (for example with real-time processing switched off in the printer's memory
    /// switches), or when the payload is trusted and verified by the caller.
    Off,
}

/// Second bytes that turn a preceding `DLE` (`0x10`) into a real-time command.
const HAZARD_SECOND: [u8; 3] = [0x04, 0x05, 0x14];

/// `GS ( D pL pH m a1 b1 a2 b2`: m = 20, disable `DLE DC4` fn 1 and fn 2.
pub(crate) const DISABLE_DLE_DC4: [u8; 10] =
    [0x1D, 0x28, 0x44, 0x05, 0x00, 0x14, 0x01, 0x00, 0x02, 0x00];

/// Returns `true` when `bytes` contain `DLE EOT`, `DLE ENQ` or `DLE DC4` (`10 04`,
/// `10 05`, `10 14`), the sequences a printer may execute even inside binary data.
///
/// ```
/// use appforge_escpos::contains_realtime_command;
/// assert!(contains_realtime_command(&[0xFF, 0x10, 0x14, 0x01, 0x00, 0x01]));
/// assert!(!contains_realtime_command(&[0x10, 0x00, 0x14]));
/// ```
#[must_use]
pub fn contains_realtime_command(bytes: &[u8]) -> bool {
    find(bytes).is_some()
}

/// Offset of the first `DLE` that starts a real-time command sequence.
pub(crate) fn find(bytes: &[u8]) -> Option<usize> {
    bytes
        .windows(2)
        .position(|w| w[0] == 0x10 && HAZARD_SECOND.contains(&w[1]))
}

/// Clears the `DLE` bit pattern of every hazardous sequence in pixel data by turning the
/// dots of the offending `0x10` byte white (one dot per hazard). `prev` is the command byte
/// that immediately precedes `data` on the wire; if it is `0x10`, the first data byte is
/// adjusted instead. Returns the number of modified bytes.
pub(crate) fn defuse_pixels(data: &mut [u8], prev: u8) -> usize {
    let mut changed = 0;
    if prev == 0x10 {
        if let Some(first) = data.first_mut() {
            if HAZARD_SECOND.contains(first) {
                *first &= !0x14;
                changed += 1;
            }
        }
    }
    for i in 0..data.len().saturating_sub(1) {
        if data[i] == 0x10 && HAZARD_SECOND.contains(&data[i + 1]) {
            // 0x10 has a single dot set; clearing it can never create a new DLE.
            data[i] = 0x00;
            changed += 1;
        }
    }
    changed
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn finds_all_three_commands() {
        assert_eq!(find(&[1, 0x10, 0x04, 1]), Some(1));
        assert_eq!(find(&[0x10, 0x05, 2]), Some(0));
        assert_eq!(find(&[0, 0, 0x10, 0x14]), Some(2));
        assert_eq!(find(&[0x10, 0x10, 0x10]), None);
        assert!(!contains_realtime_command(&DISABLE_DLE_DC4));
    }

    #[test]
    fn defuse_removes_every_hazard() {
        let mut data = [0x10, 0x14, 0x01, 0x10, 0x10, 0x04, 0x10, 0x05];
        assert_eq!(defuse_pixels(&mut data, 0), 3);
        assert!(!contains_realtime_command(&data));
        assert_eq!(data, [0x00, 0x14, 0x01, 0x10, 0x00, 0x04, 0x00, 0x05]);
        let mut data = [0x14, 0x00];
        assert_eq!(defuse_pixels(&mut data, 0x10), 1);
        assert_eq!(data, [0x00, 0x00]);
    }
}
