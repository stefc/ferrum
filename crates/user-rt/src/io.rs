//! Stack-basierter Auto-Flush-`BufWriter<N>` (0 Heap!) für `TtySession`-Leases aus Ring 3.
//!
//! Bei Ausgaben größer als `N` Bytes wird der Puffer automatisch in `<= N`-Chunks per
//! `OP_TTY_WRITE` (`LEASE_READ`) an `CAP_TTY_OUT` übertragen, sodass lange Ausgaben
//! (`help`, `cat`, `ls -l`, `dmesg`, `acpi`) ohne Abschneiden gestreamt werden.

use core::fmt;

use crate::syscall::{tty_write, CAP_TTY_OUT};

/// Fester Textpuffer auf dem User-Stack (`Default: 512 B`) mit automatischem Flush-on-Full.
pub struct BufWriter<const N: usize = 512> {
    buf: [u8; N],
    len: usize,
    tty_handle: u32,
    auto_flush: bool,
}

impl<const N: usize> Default for BufWriter<N> {
    fn default() -> Self {
        Self::new()
    }
}

impl<const N: usize> BufWriter<N> {
    /// Erzeugt einen Writer mit Auto-Flush an `CAP_TTY_OUT` (Slot `0`).
    pub const fn new() -> Self {
        Self {
            buf: [0; N],
            len: 0,
            tty_handle: CAP_TTY_OUT,
            auto_flush: true,
        }
    }

    /// Erzeugt einen reinen Puffer ohne Auto-Flush (z. B. für Host-Unit-Tests).
    pub const fn buffered() -> Self {
        Self {
            buf: [0; N],
            len: 0,
            tty_handle: CAP_TTY_OUT,
            auto_flush: false,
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
        if self.len == 0 {
            return 0;
        }
        let rc = tty_write(tty_handle, &self.buf[..self.len]);
        self.len = 0;
        rc
    }

    /// Überträgt den restlichen Puffer an das Standard-TTY-Handle (`CAP_TTY_OUT`).
    pub fn flush_stdout(&mut self) -> i64 {
        let h = self.tty_handle;
        self.flush(h)
    }

    /// Schreibt beliebige Bytes chunkweise (`0` Abschneiden bei `auto_flush == true`).
    pub fn write_all_bytes(&mut self, mut bytes: &[u8]) {
        while !bytes.is_empty() {
            let space = N.saturating_sub(self.len);
            if space == 0 {
                if self.auto_flush {
                    let h = self.tty_handle;
                    let _ = self.flush(h);
                } else {
                    break;
                }
                continue;
            }
            let mut take = bytes.len().min(space);
            if self.auto_flush && N >= 4 && take < bytes.len() && (bytes[take] & 0xC0) == 0x80 {
                let mut adj = take;
                while adj > 0 && (bytes[adj] & 0xC0) == 0x80 {
                    adj -= 1;
                }
                if adj > 0 {
                    take = adj;
                }
            }
            self.buf[self.len..self.len + take].copy_from_slice(&bytes[..take]);
            self.len += take;
            bytes = &bytes[take..];
        }
    }
}

impl<const N: usize> fmt::Write for BufWriter<N> {
    fn write_str(&mut self, s: &str) -> fmt::Result {
        self.write_all_bytes(s.as_bytes());
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use core::fmt::Write;

    #[test]
    fn buf_writer_formats_without_heap() {
        let mut w = BufWriter::<64>::buffered();
        let _ = writeln!(w, "[RING3] val={} ok", 42);
        assert_eq!(w.as_str(), "[RING3] val=42 ok\n");
    }
}
