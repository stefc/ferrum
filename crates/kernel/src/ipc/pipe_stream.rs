//! Streaming-fähige `SharedMem`-/`Lease`-Ringpuffer-Pipes ohne `64-KiB`-Limit (`[TD-28]` `#51`).
//!
//! Ersetzt starre Vollpufferung durch einen SPSC-Ringpuffer (`16 KiB`–`32 KiB`) mit Backpressure
//! (`PipeErr::WouldBlock`), sauberem `EOF` (`Ok(0)`) nach Writer-Close und sofortigem `EPIPE`
//! (`PipeErr::BrokenPipe`), sobald der Reader frühzeitig schließt (z. B. `cat big.bin | head -n 5`).

#![forbid(unsafe_code)]
#![allow(dead_code)]

use alloc::vec;
use alloc::vec::Vec;

/// Standardgröße eines SPSC-Pipe-Ringpuffers (`16 KiB`, 4 × 4-KiB-Seiten).
pub const DEFAULT_PIPE_RING_BYTES: usize = 16 * 1024;

/// Fehler beim nicht-blockierenden Schreiben/Lesen auf einer [`PipeStreamRing`].
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PipeErr {
    /// Puffer voll (beim Schreiben) oder leer (beim Lesen, solange Writer offen ist).
    WouldBlock,
    /// Reader-Ende wurde geschlossen -> Writer erhält sofort `EPIPE`.
    BrokenPipe,
}

/// Seitenbasierter SPSC-Pipe-Ringpuffer mit konstantem RAM-Footprint (`16 KiB`).
pub struct PipeStreamRing {
    buf: Vec<u8>,
    head: usize,
    tail: usize,
    len: usize,
    writer_closed: bool,
    reader_closed: bool,
    total_bytes_streamed: u64,
}

impl PipeStreamRing {
    /// Erzeugt einen neuen Ringpuffer mit `cap` Bytes Kapazität (mindestens `256 B`).
    pub fn new(cap: usize) -> Self {
        let c = cap.max(256);
        Self {
            buf: vec![0u8; c],
            head: 0,
            tail: 0,
            len: 0,
            writer_closed: false,
            reader_closed: false,
            total_bytes_streamed: 0,
        }
    }

    #[inline]
    pub fn capacity(&self) -> usize {
        self.buf.len()
    }

    #[inline]
    pub fn readable_len(&self) -> usize {
        self.len
    }

    #[inline]
    pub fn writable_len(&self) -> usize {
        self.buf.len().saturating_sub(self.len)
    }

    #[inline]
    pub fn total_bytes_streamed(&self) -> u64 {
        self.total_bytes_streamed
    }

    #[inline]
    pub fn close_writer(&mut self) {
        self.writer_closed = true;
    }

    #[inline]
    pub fn close_reader(&mut self) {
        self.reader_closed = true;
    }

    #[inline]
    pub fn is_reader_closed(&self) -> bool {
        self.reader_closed
    }

    /// Schreibt bis zu `src.len()` Bytes in den Ringpuffer (mit Backpressure & `EPIPE`).
    pub fn write(&mut self, src: &[u8]) -> Result<usize, PipeErr> {
        if self.reader_closed {
            return Err(PipeErr::BrokenPipe);
        }
        if src.is_empty() {
            return Ok(0);
        }
        let free = self.writable_len();
        if free == 0 {
            return Err(PipeErr::WouldBlock);
        }
        let n = src.len().min(free);
        let cap = self.buf.len();
        let first = n.min(cap - self.tail);
        self.buf[self.tail..self.tail + first].copy_from_slice(&src[..first]);
        let rem = n - first;
        if rem > 0 {
            self.buf[..rem].copy_from_slice(&src[first..n]);
        }
        self.tail = (self.tail + n) % cap;
        self.len += n;
        self.total_bytes_streamed = self.total_bytes_streamed.saturating_add(n as u64);
        Ok(n)
    }

    /// Liest bis zu `dst.len()` Bytes aus dem Ringpuffer (`Ok(0)` = EOF nach Writer-Close).
    pub fn read(&mut self, dst: &mut [u8]) -> Result<usize, PipeErr> {
        if dst.is_empty() {
            return Ok(0);
        }
        if self.len == 0 {
            return if self.writer_closed {
                Ok(0)
            } else {
                Err(PipeErr::WouldBlock)
            };
        }
        let n = dst.len().min(self.len);
        let cap = self.buf.len();
        let first = n.min(cap - self.head);
        dst[..first].copy_from_slice(&self.buf[self.head..self.head + first]);
        let rem = n - first;
        if rem > 0 {
            dst[first..n].copy_from_slice(&self.buf[..rem]);
        }
        self.head = (self.head + n) % cap;
        self.len -= n;
        Ok(n)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn streams_1mib_payload_with_backpressure_and_early_reader_close_epipe() {
        // 1. 1 MiB Durchsatz über konstanten 16-KiB-Ring ohne Datenverlust
        let mut ring = PipeStreamRing::new(DEFAULT_PIPE_RING_BYTES);
        let total_target = 1024usize * 1024;
        let mut written = 0usize;
        let mut read_total = 0usize;
        let mut tx_chunk = [0u8; 4096];
        let mut rx_chunk = [0u8; 3000];
        let mut hit_backpressure = false;

        while read_total < total_target {
            // Burst-Write bis Backpressure (Ring voll) oder Ende erreicht.
            while written < total_target {
                let todo = (total_target - written).min(tx_chunk.len());
                for (i, slot) in tx_chunk[..todo].iter_mut().enumerate() {
                    *slot = ((written + i).wrapping_mul(31) & 0xFF) as u8;
                }
                match ring.write(&tx_chunk[..todo]) {
                    Ok(n) => written += n,
                    Err(PipeErr::WouldBlock) => {
                        hit_backpressure = true;
                        break;
                    }
                    Err(PipeErr::BrokenPipe) => panic!("unerwartetes EPIPE"),
                }
                if written == total_target {
                    ring.close_writer();
                }
            }
            if ring.readable_len() >= 1024 || written == total_target {
                match ring.read(&mut rx_chunk) {
                    Ok(0) => break,
                    Ok(n) => {
                        for (i, &b) in rx_chunk[..n].iter().enumerate() {
                            let exp = ((read_total + i).wrapping_mul(31) & 0xFF) as u8;
                            assert_eq!(b, exp, "Byte-Abweichung bei Offset {}", read_total + i);
                        }
                        read_total += n;
                    }
                    Err(PipeErr::WouldBlock) => {}
                    Err(PipeErr::BrokenPipe) => panic!("unerwartetes EPIPE beim Lesen"),
                }
            }
        }
        assert!(
            hit_backpressure,
            "Backpressure muss bei 1 MiB / 16 KiB auslösen"
        );
        assert_eq!(read_total, total_target);
        assert_eq!(ring.total_bytes_streamed(), total_target as u64);
        assert_eq!(ring.read(&mut rx_chunk), Ok(0));

        // 2. Früher Reader-Close (wie `head -n 5`) -> sofortiges EPIPE für den Writer!
        let mut pipe2 = PipeStreamRing::new(DEFAULT_PIPE_RING_BYTES);
        assert_eq!(pipe2.write(b"line1\nline2\n"), Ok(12));
        pipe2.close_reader();
        assert_eq!(pipe2.write(b"more data"), Err(PipeErr::BrokenPipe));
    }
}
