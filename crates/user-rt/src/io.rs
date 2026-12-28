//! Stack-basierter `BufWriter<N>` (0 Heap!) für `TtyWriteOnly`-Leases aus Ring 3.

use core::fmt;

use crate::syscall::tty_write;

/// Fester Textpuffer auf dem User-Stack (`Default: 256 B`).
pub struct BufWriter<const N: usize = 256> {
    buf: [u8; N],
    len: usize,
}

impl<const N: usize> Default for BufWriter<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BufWriter<N> {
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
        }
    }

    pub fn as_bytes(&self) -> &[u8] {
        &self.buf[..self.len]
    }

    pub fn as_str(&self) -> &str {
        core::str::from_utf8(self.as_bytes()).unwrap_or("")
    }

    pub fn clear(&mut self) {
        self.len = 0;
    }

    /// Überträgt den gesamten Pufferinhalt per `LEASE_READ` an `tty_handle` und leert ihn.
    pub fn flush(&mut self, tty_handle: u32) -> i64 {
        let rc = tty_write(tty_handle, self.as_bytes());
        self.len = 0;
        rc
    }
}

impl<const N: usize> fmt::Write for BufWriter<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        let bytes = s.as_bytes();
        let space = N.saturating_sub(self.len);
        let take = bytes.len().min(space);
        self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
        self.len += take;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Write;

    #[test]
    fn buf_writer_formats_without_heap() {
        let mut w = BufWriter::<64>::new();
        let _ = writeln!(w, "[RING3] val={} ok", 42);
        assert_eq!(w.as_str(), "[RING3] val=42 ok\n");
    }
}
