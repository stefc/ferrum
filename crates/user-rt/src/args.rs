//! `Parked`-kompatibler Argument- & `cwd`-Reader (`OP_EXEC_GET_ARGS` auf `CAP_STDIO`).

use ferrum_common::uabi::{ExecArgsHeader, MAX_EXEC_ARGS_BYTES};

use crate::syscall::{sys_call_leases, LeaseDesc, CAP_STDIO, LEASE_WRITE, OP_EXEC_GET_ARGS};

/// Stack-basierter Puffer (`512 B`, `0` Heap) für `(verb, args, cwd)` des aktuellen Aufrufs.
pub struct ExecArgsBuf {
    raw: [u8; MAX_EXEC_ARGS_BYTES],
    hdr: ExecArgsHeader,
}

impl Default for ExecArgsBuf {
    fn default() -> Self {
        Self::new()
    }
}

impl ExecArgsBuf {
    pub const fn new() -> Self {
        Self {
            raw: [0; MAX_EXEC_ARGS_BYTES],
            hdr: ExecArgsHeader {
                verb_len: 0,
                args_len: 0,
                cwd_len: 0,
                flags: 0,
                total_len: 0,
                _reserved: 0,
            },
        }
    }

    /// Liest `(verb, args, cwd)` per `SMAP`-sicherem `LEASE_WRITE` aus dem Kernel (`CAP_STDIO`).
    pub fn fetch() -> Self {
        let mut out = Self::new();
        let lease = [LeaseDesc {
            user_vaddr: out.raw.as_mut_ptr() as u64,
            len: MAX_EXEC_ARGS_BYTES as u32,
            flags: LEASE_WRITE,
        }];
        let rep = sys_call_leases(CAP_STDIO, OP_EXEC_GET_ARGS, &lease, [0; 4]);
        if rep.status == 0 {
            let written = (rep.words[0] as usize).min(MAX_EXEC_ARGS_BYTES);
            if written >= 16 {
                if let Some(hdr) = ExecArgsHeader::from_le_bytes(&out.raw[..16]) {
                    let need = 16usize
                        .saturating_add(hdr.verb_len as usize)
                        .saturating_add(hdr.args_len as usize)
                        .saturating_add(hdr.cwd_len as usize);
                    if need <= written {
                        out.hdr = hdr;
                    }
                }
            }
        }
        out
    }

    /// Name/Alias des aufgerufenen Befehls (z. B. `"ls"`, `"tz"`, `"mv"`).
    pub fn verb(&self) -> &str {
        let start = 16;
        let end = start + self.hdr.verb_len as usize;
        core::str::from_utf8(&self.raw[start..end]).unwrap_or("")
    }

    /// Getrimmte Argumentzeile nach dem Befehlsnamen (z. B. `"-la /boot/efi"`).
    pub fn args(&self) -> &str {
        let start = 16 + self.hdr.verb_len as usize;
        let end = start + self.hdr.args_len as usize;
        core::str::from_utf8(&self.raw[start..end]).unwrap_or("")
    }

    /// Aktuelles Arbeitsverzeichnis der aufrufenden Session (z. B. `"/boot/efi"`).
    pub fn cwd(&self) -> &str {
        let start = 16 + self.hdr.verb_len as usize + self.hdr.args_len as usize;
        let end = start + self.hdr.cwd_len as usize;
        core::str::from_utf8(&self.raw[start..end]).unwrap_or("/")
    }
}
