//! Stufe 2 des Capability-IPC: `100 %` `SMAP`-sichere Hubris Memory Leases (`sys_lease_io` #6).
//!
//! **Sicherheits-Invariante (kein `STAC`/`CLAC` nötig!):**
//! Ring 0 dereferenziert **niemals** rohe Lower-Half-User-Zeiger. Stattdessen werden sowohl
//! Client- als auch Server-Seiten über `walk_user_pte` (`PTE_PRESENT | PTE_USER`, bei
//! Schreibzugriff zusätzlich `PTE_WRITABLE`) validiert und die Daten ausschließlich über die
//! Higher-Half Direct Physical Map (`phys_to_virt(paddr)`) seitenweise kopiert — ohne
//! Kernel-Heap und ohne TLB-Shootdown!

use crate::arch::syscall::USER_CANONICAL_LIMIT;
use crate::proc::elf_cache::FrameBackend;
use crate::proc::handle::{Errno, HandleEntry, ProcessId};
use crate::proc::table::{
    walk_user_pte, LeaseDesc, ProcessState, ProcessTable, LEASE_READ, LEASE_WRITE,
};

/// Richtung: vom Client-Lease in den Server-Puffer lesen (`LEASE_READ`).
pub const LEASE_DIR_READ: u64 = 0;
/// Richtung: aus dem Server-Puffer in den Client-Lease schreiben (`LEASE_WRITE`).
pub const LEASE_DIR_WRITE: u64 = 1;

/// Kopiert `len` Bytes zwischen einem Client-Lease und einem Server-Userpuffer über die
/// Higher-Half Direct Physical Map (`SMAP`-sicher, seitenübergreifend, unaligned-fähig).
#[allow(clippy::too_many_arguments)]
pub fn lease_io_transfer<B: FrameBackend>(
    client_pml4: u64,
    server_pml4: u64,
    lease: &LeaseDesc,
    offset: u32,
    server_buf_vaddr: u64,
    len: u32,
    dir_write: bool,
    max_phys_bits: u8,
    backend: &B,
) -> Result<u32, Errno> {
    // 1. Lease-Rechte prüfen.
    if dir_write {
        if (lease.flags & LEASE_WRITE) == 0 {
            return Err(Errno::LeaseBounds);
        }
    } else if (lease.flags & LEASE_READ) == 0 {
        return Err(Errno::LeaseBounds);
    }

    // 2. Overflow-sichere Bounds-Prüfung (`offset + len <= lease.len`).
    let end_off = offset.checked_add(len).ok_or(Errno::LeaseBounds)?;
    if end_off > lease.len {
        return Err(Errno::LeaseBounds);
    }
    if len == 0 {
        return Ok(0);
    }

    // 3. Kanonische Lower-Half-Grenzen für beide Adressräume prüfen.
    let client_start = lease
        .user_vaddr
        .checked_add(offset as u64)
        .ok_or(Errno::LeaseBounds)?;
    let client_end = client_start
        .checked_add(len as u64)
        .ok_or(Errno::LeaseBounds)?;
    if client_start >= USER_CANONICAL_LIMIT || client_end > USER_CANONICAL_LIMIT {
        return Err(Errno::LeaseBounds);
    }

    let server_end = server_buf_vaddr
        .checked_add(len as u64)
        .ok_or(Errno::LeaseBounds)?;
    if server_buf_vaddr >= USER_CANONICAL_LIMIT || server_end > USER_CANONICAL_LIMIT {
        return Err(Errno::LeaseBounds);
    }

    // 4. Vorab alle beteiligten Seiten in beiden PML4s auf `PTE_USER` (& `PTE_WRITABLE`)
    //    validieren, damit bei einem Fehler kein halber Transfer stattfindet!
    validate_user_range(
        client_pml4,
        client_start,
        len as u64,
        dir_write,
        max_phys_bits,
        backend,
    )?;
    validate_user_range(
        server_pml4,
        server_buf_vaddr,
        len as u64,
        !dir_write,
        max_phys_bits,
        backend,
    )?;

    // 5. Seitenweiser Single-Copy über `phys_to_virt(paddr)` (0 Kernel-Heap, SMAP-immun!).
    let mut done = 0usize;
    let total = len as usize;
    while done < total {
        let c_va = client_start + done as u64;
        let s_va = server_buf_vaddr + done as u64;
        let c_off = (c_va & 0xFFF) as usize;
        let s_off = (s_va & 0xFFF) as usize;
        let chunk = (4096 - c_off).min(4096 - s_off).min(total - done);

        let c_walk =
            walk_user_pte(client_pml4, c_va, max_phys_bits, backend).ok_or(Errno::LeaseBounds)?;
        let s_walk =
            walk_user_pte(server_pml4, s_va, max_phys_bits, backend).ok_or(Errno::LeaseBounds)?;

        let c_virt = (backend.phys_to_virt(c_walk.phys_page) + c_off) as *mut u8;
        let s_virt = (backend.phys_to_virt(s_walk.phys_page) + s_off) as *mut u8;
        unsafe {
            if dir_write {
                core::ptr::copy_nonoverlapping(s_virt as *const u8, c_virt, chunk);
            } else {
                core::ptr::copy_nonoverlapping(c_virt as *const u8, s_virt, chunk);
            }
        }
        done += chunk;
    }

    Ok(len)
}

/// Liest einen `LEASE_READ`-Bereich `SMAP`-sicher direkt in einen Ring-0-Puffer
/// (verwendet vom `TtyWriteOnly`-KernelService).
pub fn read_lease_into_kernel_buf<B: FrameBackend>(
    client_pml4: u64,
    lease: &LeaseDesc,
    offset: u32,
    dst: &mut [u8],
    max_phys_bits: u8,
    backend: &B,
) -> Result<usize, Errno> {
    if (lease.flags & LEASE_READ) == 0 {
        return Err(Errno::LeaseBounds);
    }
    let avail = lease.len.saturating_sub(offset) as usize;
    let to_read = avail.min(dst.len());
    if to_read == 0 {
        return Ok(0);
    }
    let client_start = lease
        .user_vaddr
        .checked_add(offset as u64)
        .ok_or(Errno::LeaseBounds)?;
    let client_end = client_start
        .checked_add(to_read as u64)
        .ok_or(Errno::LeaseBounds)?;
    if client_start >= USER_CANONICAL_LIMIT || client_end > USER_CANONICAL_LIMIT {
        return Err(Errno::LeaseBounds);
    }
    validate_user_range(
        client_pml4,
        client_start,
        to_read as u64,
        false,
        max_phys_bits,
        backend,
    )?;

    let mut done = 0usize;
    while done < to_read {
        let va = client_start + done as u64;
        let off = (va & 0xFFF) as usize;
        let chunk = (4096 - off).min(to_read - done);
        let walk =
            walk_user_pte(client_pml4, va, max_phys_bits, backend).ok_or(Errno::LeaseBounds)?;
        let src_ptr = (backend.phys_to_virt(walk.phys_page) + off) as *const u8;
        unsafe {
            core::ptr::copy_nonoverlapping(src_ptr, dst.as_mut_ptr().add(done), chunk);
        }
        done += chunk;
    }
    Ok(to_read)
}

/// Schreibt `src` `SMAP`-sicher aus Ring 0 direkt in einen `LEASE_WRITE`-Bereich des Clients
/// (verwendet von `OP_EXEC_GET_ARGS`, `SysInfoReadOnly`, `VfsGateway`, `KbdGateway`, `HudGateway`).
pub fn write_lease_from_kernel_buf<B: FrameBackend>(
    client_pml4: u64,
    lease: &LeaseDesc,
    offset: u32,
    src: &[u8],
    max_phys_bits: u8,
    backend: &B,
) -> Result<usize, Errno> {
    if (lease.flags & LEASE_WRITE) == 0 {
        return Err(Errno::LeaseBounds);
    }
    let avail = lease.len.saturating_sub(offset) as usize;
    let to_write = avail.min(src.len());
    if to_write == 0 {
        return Ok(0);
    }
    let client_start = lease
        .user_vaddr
        .checked_add(offset as u64)
        .ok_or(Errno::LeaseBounds)?;
    let client_end = client_start
        .checked_add(to_write as u64)
        .ok_or(Errno::LeaseBounds)?;
    if client_start >= USER_CANONICAL_LIMIT || client_end > USER_CANONICAL_LIMIT {
        return Err(Errno::LeaseBounds);
    }
    validate_user_range(
        client_pml4,
        client_start,
        to_write as u64,
        true,
        max_phys_bits,
        backend,
    )?;

    let mut done = 0usize;
    while done < to_write {
        let va = client_start + done as u64;
        let off = (va & 0xFFF) as usize;
        let chunk = (4096 - off).min(to_write - done);
        let walk =
            walk_user_pte(client_pml4, va, max_phys_bits, backend).ok_or(Errno::LeaseBounds)?;
        let dst_ptr = (backend.phys_to_virt(walk.phys_page) + off) as *mut u8;
        unsafe {
            core::ptr::copy_nonoverlapping(src.as_ptr().add(done), dst_ptr, chunk);
        }
        done += chunk;
    }
    Ok(to_write)
}

fn validate_user_range<B: FrameBackend>(
    pml4_phys: u64,
    start: u64,
    len: u64,
    require_write: bool,
    max_phys_bits: u8,
    backend: &B,
) -> Result<(), Errno> {
    let end = start.checked_add(len).ok_or(Errno::LeaseBounds)?;
    let mut page = start & !0xFFF;
    while page < end {
        let walk =
            walk_user_pte(pml4_phys, page, max_phys_bits, backend).ok_or(Errno::LeaseBounds)?;
        if !walk.user || (require_write && !walk.writable) {
            return Err(Errno::LeaseBounds);
        }
        page = page.checked_add(4096).ok_or(Errno::LeaseBounds)?;
    }
    Ok(())
}

/// Führt `sys_lease_io(reply_cap, lease_idx, offset, buf, len, dir)` (Nr. `6`) aus.
#[allow(clippy::too_many_arguments)]
pub fn handle_sys_lease_io<B: FrameBackend>(
    table: &ProcessTable,
    server_pid: ProcessId,
    reply_handle: u32,
    lease_idx: usize,
    offset: u32,
    server_buf: u64,
    len: u32,
    dir: u64,
    max_phys_bits: u8,
    backend: &B,
) -> Result<u32, Errno> {
    if lease_idx >= 4 || (dir != LEASE_DIR_READ && dir != LEASE_DIR_WRITE) {
        return Err(Errno::InvalidArgs);
    }
    let server = table.get(server_pid).ok_or(Errno::InvalidHandle)?;
    let Some(HandleEntry::ReplyCap { client, token }) = server.handles.get(reply_handle) else {
        return Err(Errno::InvalidHandle);
    };
    let cl = table.get(*client).ok_or(Errno::PeerDead)?;
    if cl.state != ProcessState::ReplyBlocked || cl.ipc_reply_token != *token {
        return Err(Errno::PeerDead);
    }
    if lease_idx >= cl.active_lease_count as usize {
        return Err(Errno::LeaseBounds);
    }
    let lease = cl.active_leases[lease_idx];
    lease_io_transfer(
        cl.pml4_phys,
        server.pml4_phys,
        &lease,
        offset,
        server_buf,
        len,
        dir == LEASE_DIR_WRITE,
        max_phys_bits,
        backend,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::mm::paging::{PTE_NX, PTE_PRESENT, PTE_USER, PTE_WRITABLE};
    use crate::proc::table::map_user_4k;
    use alloc::boxed::Box;
    use alloc::vec::Vec;

    #[repr(C, align(4096))]
    #[derive(Clone, Copy)]
    struct Page4K([u8; 4096]);

    struct HighPhysBackend {
        base_phys: u64,
        arena: Box<[Page4K]>,
        used: Vec<bool>,
    }
    impl HighPhysBackend {
        fn new(pages: usize) -> Self {
            Self {
                base_phys: 0x0000_0001_4000_0000, // 5 GiB (oberhalb 4 GiB!)
                arena: alloc::vec![Page4K([0; 4096]); pages].into_boxed_slice(),
                used: alloc::vec![false; pages],
            }
        }
    }
    impl FrameBackend for HighPhysBackend {
        fn alloc_zeroed_frame(&mut self) -> Option<u64> {
            let idx = self.used.iter().position(|&u| !u)?;
            self.used[idx] = true;
            self.arena[idx].0.fill(0);
            Some(self.base_phys + (idx * 4096) as u64)
        }
        fn free_frame(&mut self, phys: u64) {
            if phys >= self.base_phys {
                let idx = ((phys - self.base_phys) as usize) / 4096;
                if idx < self.used.len() {
                    self.used[idx] = false;
                }
            }
        }
        fn phys_to_virt(&self, phys: u64) -> usize {
            assert!(phys >= self.base_phys);
            (self.arena.as_ptr() as usize) + (phys - self.base_phys) as usize
        }
    }

    #[test]
    fn smap_safe_physmap_lease_io_enforces_bounds_rw_flags_and_above_4gib_pages() {
        let mut backend = HighPhysBackend::new(64);
        let max_pa = 39u8;

        let client_pml4 = backend.alloc_zeroed_frame().unwrap();
        let server_pml4 = backend.alloc_zeroed_frame().unwrap();
        assert!(client_pml4 >= 0x0000_0001_4000_0000);

        // Client: 2 beschreibbare Seiten @ 0x0041_0000..0x0041_2000 + 1 RO-Seite @ 0x0041_3000.
        let c_p0 = backend.alloc_zeroed_frame().unwrap();
        let c_p1 = backend.alloc_zeroed_frame().unwrap();
        let c_ro = backend.alloc_zeroed_frame().unwrap();
        assert!(map_user_4k(
            client_pml4,
            0x0041_0000,
            c_p0,
            PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
            max_pa,
            &mut backend
        ));
        assert!(map_user_4k(
            client_pml4,
            0x0041_1000,
            c_p1,
            PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
            max_pa,
            &mut backend
        ));
        assert!(map_user_4k(
            client_pml4,
            0x0041_3000,
            c_ro,
            PTE_PRESENT | PTE_USER | PTE_NX, // Read-Only PTE!
            max_pa,
            &mut backend
        ));

        // Server: 2 beschreibbare Seiten @ 0x0050_0000..0x0050_2000.
        let s_p0 = backend.alloc_zeroed_frame().unwrap();
        let s_p1 = backend.alloc_zeroed_frame().unwrap();
        assert!(map_user_4k(
            server_pml4,
            0x0050_0000,
            s_p0,
            PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
            max_pa,
            &mut backend
        ));
        assert!(map_user_4k(
            server_pml4,
            0x0050_1000,
            s_p1,
            PTE_PRESENT | PTE_USER | PTE_WRITABLE | PTE_NX,
            max_pa,
            &mut backend
        ));

        // Client-Puffer seitenübergreifend ab Offset 4080 (16 B auf Seite 0 + 32 B auf Seite 1 = 48 B) füllen!
        let mut expected = [0u8; 48];
        for (i, b) in expected.iter_mut().enumerate() {
            *b = (0x30 + i) as u8;
        }
        unsafe {
            core::ptr::copy_nonoverlapping(
                expected.as_ptr(),
                (backend.phys_to_virt(c_p0) + 4080) as *mut u8,
                16,
            );
            core::ptr::copy_nonoverlapping(
                expected[16..].as_ptr(),
                backend.phys_to_virt(c_p1) as *mut u8,
                32,
            );
        }

        // 1. Seitenübergreifender unaligned LEASE_READ in Server-Puffer (ebenfalls unaligned @ +4090).
        let read_lease = LeaseDesc {
            user_vaddr: 0x0041_0000 + 4080,
            len: 48,
            flags: LEASE_READ,
        };
        let n = lease_io_transfer(
            client_pml4,
            server_pml4,
            &read_lease,
            0,
            0x0050_0000 + 4090,
            48,
            false,
            max_pa,
            &backend,
        )
        .expect("cross-page unaligned LEASE_READ");
        assert_eq!(n, 48);

        let mut got = [0u8; 48];
        unsafe {
            core::ptr::copy_nonoverlapping(
                (backend.phys_to_virt(s_p0) + 4090) as *const u8,
                got.as_mut_ptr(),
                6,
            );
            core::ptr::copy_nonoverlapping(
                backend.phys_to_virt(s_p1) as *const u8,
                got[6..].as_mut_ptr(),
                42,
            );
        }
        assert_eq!(got, expected);

        // 2. LEASE_WRITE auf Read-Only-Lease -> LeaseBounds!
        assert_eq!(
            lease_io_transfer(
                client_pml4,
                server_pml4,
                &read_lease,
                0,
                0x0050_0000,
                8,
                true,
                max_pa,
                &backend,
            ),
            Err(Errno::LeaseBounds)
        );

        // 3. LEASE_WRITE auf Read-Only-PTE (selbst wenn Lease LEASE_WRITE erlaubt!) -> LeaseBounds!
        let ro_pte_lease = LeaseDesc {
            user_vaddr: 0x0041_3000,
            len: 16,
            flags: LEASE_READ | LEASE_WRITE,
        };
        assert_eq!(
            lease_io_transfer(
                client_pml4,
                server_pml4,
                &ro_pte_lease,
                0,
                0x0050_0000,
                16,
                true,
                max_pa,
                &backend,
            ),
            Err(Errno::LeaseBounds)
        );

        // 4. u32-/u64-Overflow-Schutz & Kernel-Adress-Abwehr.
        assert_eq!(
            lease_io_transfer(
                client_pml4,
                server_pml4,
                &read_lease,
                u32::MAX - 4,
                0x0050_0000,
                16,
                false,
                max_pa,
                &backend,
            ),
            Err(Errno::LeaseBounds)
        );
        let kernel_lease = LeaseDesc {
            user_vaddr: 0xFFFF_8000_0000_0000,
            len: 8,
            flags: LEASE_READ,
        };
        assert_eq!(
            lease_io_transfer(
                client_pml4,
                server_pml4,
                &kernel_lease,
                0,
                0x0050_0000,
                8,
                false,
                max_pa,
                &backend,
            ),
            Err(Errno::LeaseBounds)
        );

        // 5. Kernel -> Client SMAP-sicheres `write_lease_from_kernel_buf` über Seitengrenze (>= 4 GiB) + RO-PTE-Schutz.
        let write_lease = LeaseDesc {
            user_vaddr: 0x0041_0000 + 4080,
            len: 48,
            flags: LEASE_WRITE,
        };
        let payload = [0x5Au8; 48];
        let written =
            write_lease_from_kernel_buf(client_pml4, &write_lease, 0, &payload, max_pa, &backend)
                .expect("cross-page kernel->user write_lease");
        assert_eq!(written, 48);
        let mut back = [0u8; 48];
        let read_back_lease = LeaseDesc {
            user_vaddr: 0x0041_0000 + 4080,
            len: 48,
            flags: LEASE_READ,
        };
        let got_n = read_lease_into_kernel_buf(
            client_pml4,
            &read_back_lease,
            0,
            &mut back,
            max_pa,
            &backend,
        )
        .expect("read back written lease");
        assert_eq!(got_n, 48);
        assert_eq!(back, payload);

        // RO-PTE muss bei `write_lease_from_kernel_buf` strikt mit `LeaseBounds` abgewiesen werden!
        assert_eq!(
            write_lease_from_kernel_buf(
                client_pml4,
                &ro_pte_lease,
                0,
                &payload[..16],
                max_pa,
                &backend,
            ),
            Err(Errno::LeaseBounds)
        );
    }
}
