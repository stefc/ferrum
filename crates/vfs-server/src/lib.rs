//! Hardwarefreie Mount- & `PeerDead`-Recovery-Logik für `vfs-server.elf` (M12 Phase 5).
//!
//! `vfs-server.elf` besitzt **keinerlei** Hardware-Capabilities (`0` `DeviceMmio`, `0` `DmaMem`,
//! `0` `IrqControl`, `0` `PciDevice`) und spricht ausschließlich per IPC mit `storage-drv.elf`.

#![cfg_attr(not(test), no_std)]

/// `Errno::PeerDead` (identisch zum Kernel-ABI `-2`).
pub const ERRNO_PEER_DEAD: i64 = -2;

/// Zustand eines VFS-Mounts (`FAT32` RO `/boot/efi` oder `exFAT` RW `/mnt/data`).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct VfsMountState {
    pub read_only: bool,
    pub dirty: bool,
    pub storage_generation: u32,
    pub reopen_count: u32,
}

impl VfsMountState {
    pub const fn new(read_only: bool) -> Self {
        Self {
            read_only,
            dirty: false,
            storage_generation: 1,
            reopen_count: 0,
        }
    }

    /// Führt eine Leseoperation gegen `storage-drv.elf` aus; bricht der Aufruf mit
    /// `Err(ERRNO_PEER_DEAD)` ab (z. B. während eines Supervisor-Restarts von `storage-drv.elf`),
    /// wird für Read-Only- oder saubere (`!dirty`) Mounts transparent ein Re-Open ausgeführt
    /// und der Read wiederholt!
    pub fn read_with_peer_dead_recovery<FRead, FReopen>(
        &mut self,
        mut read_fn: FRead,
        mut reopen_fn: FReopen,
    ) -> Result<usize, i64>
    where
        FRead: FnMut(u32) -> Result<usize, i64>,
        FReopen: FnMut() -> Result<u32, i64>,
    {
        match read_fn(self.storage_generation) {
            Ok(n) => Ok(n),
            Err(ERRNO_PEER_DEAD) if self.read_only || !self.dirty => {
                let new_gen = reopen_fn()?;
                self.storage_generation = new_gen;
                self.reopen_count = self.reopen_count.saturating_add(1);
                read_fn(self.storage_generation)
            }
            Err(e) => Err(e),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn recovers_clean_mount_and_retries_read_after_storage_peer_dead() {
        let mut efi_mount = VfsMountState::new(true);
        let attempts = core::cell::Cell::new(0u32);

        // Erster Read trifft auf abgestürzten `storage-drv.elf` (`ERRNO_PEER_DEAD`),
        // Re-Open bindet neue Generation `2` und zweiter Read liefert `512 B`!
        let got = efi_mount
            .read_with_peer_dead_recovery(
                |gen_id| {
                    let a = attempts.get() + 1;
                    attempts.set(a);
                    if gen_id == 1 {
                        Err(ERRNO_PEER_DEAD)
                    } else {
                        Ok(512)
                    }
                },
                || Ok(2),
            )
            .expect("Read-Only-Mount muss PeerDead transparent recovern");
        assert_eq!(got, 512);
        assert_eq!(attempts.get(), 2);
        assert_eq!(efi_mount.storage_generation, 2);
        assert_eq!(efi_mount.reopen_count, 1);

        // Ein Dirty-RW-Mount darf dagegen NICHT blind ohne Cache-Invalidierung wiederholen!
        let mut dirty_exfat = VfsMountState::new(false);
        dirty_exfat.dirty = true;
        let res = dirty_exfat.read_with_peer_dead_recovery(|_| Err(ERRNO_PEER_DEAD), || Ok(3));
        assert_eq!(res, Err(ERRNO_PEER_DEAD));
        assert_eq!(dirty_exfat.reopen_count, 0);
    }
}
