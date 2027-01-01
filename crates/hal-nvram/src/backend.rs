//! Read-Only- und Read/Write-Backends für `EFI_RUNTIME_SERVICES::{GetVariable, SetVariable}`.

use core::ffi::c_void;

use ferrum_common::{NvramBootHandoff, NvramVarStatus};

#[cfg(feature = "geo")]
use crate::geo::{cell_center, decode_geo, GeoCoord, GEO_UNKNOWN};
use crate::{
    boot_config::BOOT_DEFAULT, volume::VOLUME_DEFAULT, EfiGuid, FERRUM_CONFIG_GUID,
    VAR_BOOT_CONFIG_UTF16, VAR_CHIME_VOLUME_UTF16, VAR_GEO_POSITION_UTF16,
};
#[cfg(feature = "write")]
use crate::{
    boot_config::{boot_time_code, encode_boot_time, update_boot_time, with_chime, Chime},
    volume::VolumeDebouncer,
    EFI_VAR_NV_BS_RT,
};

const EFI_ERROR_BIT: usize = 1usize << (usize::BITS - 1);
const EFI_BUFFER_TOO_SMALL: usize = EFI_ERROR_BIT | 5;
const EFI_NOT_FOUND: usize = EFI_ERROR_BIT | 14;

/// Fehler beim Lesen oder Schreiben einer EFI-NVRAM-Variable.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum NvramEfiError {
    /// Variable existiert nicht (`EFI_NOT_FOUND`).
    NotFound,
    /// Puffer zu klein (`EFI_BUFFER_TOO_SMALL`).
    BufferTooSmall,
    /// `RuntimeServices`-Funktionszeiger nicht verfügbar (`0`).
    Unavailable,
    /// Leerer Schreibpuffer abgelehnt (schützt vor versehentlichem Löschen).
    EmptyWriteRejected,
    /// Sonstiger UEFI-Statuscode.
    EfiStatus(usize),
}

impl NvramEfiError {
    #[inline]
    pub const fn from_status(status: usize) -> Self {
        match status {
            EFI_NOT_FOUND => Self::NotFound,
            EFI_BUFFER_TOO_SMALL => Self::BufferTooSmall,
            other => Self::EfiStatus(other),
        }
    }
}

/// Rein lesendes NVRAM-Backend (für `ferrum-boot`, Kernel und Host-Mocks).
pub trait NvramReadBackend {
    /// Liest die Variable `name_utf16` unter `FERRUM_CONFIG_GUID` in `buf` und liefert die Byte-Länge.
    fn get_var(&self, name_utf16: *const u16, buf: &mut [u8]) -> Result<usize, NvramEfiError>;
}

/// Typ eines `EFI_RUNTIME_SERVICES::GetVariable`-Funktionszeigers.
pub type EfiGetVariableFn = extern "efiapi" fn(
    variable_name: *const u16,
    vendor_guid: *const EfiGuid,
    attributes: *mut u32,
    data_size: *mut usize,
    data: *mut c_void,
) -> usize;

/// Typ eines `EFI_RUNTIME_SERVICES::SetVariable`-Funktionszeigers.
#[cfg(feature = "write")]
pub type EfiSetVariableFn = extern "efiapi" fn(
    variable_name: *const u16,
    vendor_guid: *const EfiGuid,
    attributes: u32,
    data_size: usize,
    data: *const c_void,
) -> usize;

/// Rein lesendes UEFI-Backend – besitzt keinen `SetVariable`-Zeiger.
#[derive(Clone, Copy)]
pub struct EfiGetVariableReader {
    get_variable_addr: u64,
}

impl EfiGetVariableReader {
    /// Erzeugt einen Read-Only-Reader aus der Funktionszeiger-Adresse (`0` = nicht verfügbar).
    #[inline]
    pub const fn new(get_variable_addr: u64) -> Self {
        Self { get_variable_addr }
    }
}

impl NvramReadBackend for EfiGetVariableReader {
    fn get_var(&self, name_utf16: *const u16, buf: &mut [u8]) -> Result<usize, NvramEfiError> {
        if self.get_variable_addr == 0 {
            return Err(NvramEfiError::Unavailable);
        }
        // SAFETY: Adresse stammt aus `EFI_RUNTIME_SERVICES::GetVariable`.
        let get_fn: EfiGetVariableFn =
            unsafe { core::mem::transmute(self.get_variable_addr as usize) };
        let mut attrs: u32 = 0;
        let mut size: usize = buf.len();
        let status = get_fn(
            name_utf16,
            &FERRUM_CONFIG_GUID,
            &mut attrs,
            &mut size,
            buf.as_mut_ptr() as *mut c_void,
        );
        if status == 0 {
            Ok(size)
        } else {
            Err(NvramEfiError::from_status(status))
        }
    }
}

/// Ergebnis des `GeoPosition`-Reads im Kernel.
#[cfg(feature = "geo")]
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct GeoReadResult {
    pub raw_bytes: [u8; 3],
    pub status: NvramVarStatus,
    pub coord: Option<GeoCoord>,
}

/// Plattformunabhängiger NVRAM-Reader.
pub struct NvramReader<B: NvramReadBackend> {
    backend: B,
}

impl<B: NvramReadBackend> NvramReader<B> {
    pub const fn new(backend: B) -> Self {
        Self { backend }
    }

    fn read_exact_u8(&self, name_utf16: *const u16, default: u8) -> (u8, u8, NvramVarStatus) {
        let mut buf = [0u8; 1];
        match self.backend.get_var(name_utf16, &mut buf) {
            Ok(1) => (buf[0], buf[0], NvramVarStatus::Valid),
            Ok(_) | Err(NvramEfiError::BufferTooSmall) => {
                (default, default, NvramVarStatus::Malformed)
            }
            Err(NvramEfiError::NotFound) => (default, default, NvramVarStatus::MissingDefault),
            Err(_) => (default, default, NvramVarStatus::ReadError),
        }
    }

    /// Liest ausschließlich die für den Bootloader benötigten Variablen
    /// (`BootConfig`, `ChimeVolume`). `GeoPosition` wird auf 64-Bit-UEFI bewusst **nicht** gelesen.
    pub fn read_boot_settings(&self) -> NvramBootHandoff {
        let (boot_config, persisted_boot_config, boot_config_status) =
            self.read_exact_u8(VAR_BOOT_CONFIG_UTF16.as_ptr(), BOOT_DEFAULT);
        let (chime_volume, _, chime_volume_status) =
            self.read_exact_u8(VAR_CHIME_VOLUME_UTF16.as_ptr(), VOLUME_DEFAULT);
        let (kb_raw, _, kb_status) = self.read_exact_u8(
            crate::VAR_KEYBOARD_LAYOUT_UTF16.as_ptr(),
            crate::KEYBOARD_LAYOUT_DEFAULT,
        );
        let (keyboard_layout, keyboard_layout_status) =
            if crate::KeyboardLayoutId::from_byte(kb_raw).is_some() {
                (kb_raw, kb_status)
            } else {
                (crate::KEYBOARD_LAYOUT_DEFAULT, NvramVarStatus::Malformed)
            };

        NvramBootHandoff {
            boot_config,
            persisted_boot_config,
            chime_volume,
            boot_config_status,
            chime_volume_status,
            geo_status: NvramVarStatus::MissingDefault,
            geo_preloaded: 0,
            _pad: 0,
            geo_raw: [0xFF, 0xFF, 0xFF],
            keyboard_layout,
            keyboard_layout_status,
            _pad2: [0; 3],
        }
    }

    /// Liest vor `ExitBootServices()` die 3 Rohbytes von `GeoPosition` ohne `h3o`-Abhängigkeit,
    /// damit der Kernel beim frühen Boot keinen `EFI_RUNTIME_SERVICES::GetVariable`-Aufruf mehr
    /// ausführen muss (sowohl auf 32-Bit- als auch auf 64-Bit-Apple-EFI).
    pub fn preload_geo_raw(&self, handoff: &mut NvramBootHandoff) {
        let mut buf = [0u8; 3];
        let (raw, status) = match self
            .backend
            .get_var(VAR_GEO_POSITION_UTF16.as_ptr(), &mut buf)
        {
            Ok(3) => (buf, NvramVarStatus::Valid),
            Ok(_) | Err(NvramEfiError::BufferTooSmall) => {
                ([0xFF, 0xFF, 0xFF], NvramVarStatus::Malformed)
            }
            Err(NvramEfiError::NotFound) => ([0xFF, 0xFF, 0xFF], NvramVarStatus::MissingDefault),
            Err(_) => ([0xFF, 0xFF, 0xFF], NvramVarStatus::ReadError),
        };
        handoff.geo_raw = raw;
        handoff.geo_status = status;
        handoff.geo_preloaded = 1;
    }

    /// Abwärtskompatibler Alias für `preload_geo_raw`.
    #[cfg(target_pointer_width = "32")]
    pub fn preload_geo_raw_ia32(&self, handoff: &mut NvramBootHandoff) {
        self.preload_geo_raw(handoff);
    }

    /// Dekodiert eine vom 32-Bit-Bootloader vorab gelesene `GeoPosition` (3 Rohbytes).
    #[cfg(feature = "geo")]
    pub fn decode_preloaded_geo(status: NvramVarStatus, raw: [u8; 3]) -> GeoReadResult {
        if status != NvramVarStatus::Valid {
            return GeoReadResult {
                raw_bytes: GEO_UNKNOWN,
                status,
                coord: None,
            };
        }
        match decode_geo(raw) {
            Ok(Some(cell)) => GeoReadResult {
                raw_bytes: raw,
                status: NvramVarStatus::Valid,
                coord: Some(cell_center(cell)),
            },
            Ok(None) => GeoReadResult {
                raw_bytes: GEO_UNKNOWN,
                status: NvramVarStatus::Valid,
                coord: None,
            },
            Err(_) => GeoReadResult {
                raw_bytes: raw,
                status: NvramVarStatus::Malformed,
                coord: None,
            },
        }
    }

    /// Liest und validiert `GeoPosition` (3 Bytes, H3 Res-6) – ausschließlich im Kernel.
    #[cfg(feature = "geo")]
    pub fn read_geo_position(&self) -> GeoReadResult {
        let mut buf = [0u8; 3];
        match self
            .backend
            .get_var(VAR_GEO_POSITION_UTF16.as_ptr(), &mut buf)
        {
            Ok(3) => match decode_geo(buf) {
                Ok(Some(cell)) => GeoReadResult {
                    raw_bytes: buf,
                    status: NvramVarStatus::Valid,
                    coord: Some(cell_center(cell)),
                },
                Ok(None) => GeoReadResult {
                    raw_bytes: GEO_UNKNOWN,
                    status: NvramVarStatus::Valid,
                    coord: None,
                },
                Err(_) => GeoReadResult {
                    raw_bytes: buf,
                    status: NvramVarStatus::Malformed,
                    coord: None,
                },
            },
            Ok(_) | Err(NvramEfiError::BufferTooSmall) => GeoReadResult {
                raw_bytes: GEO_UNKNOWN,
                status: NvramVarStatus::Malformed,
                coord: None,
            },
            Err(NvramEfiError::NotFound) => GeoReadResult {
                raw_bytes: GEO_UNKNOWN,
                status: NvramVarStatus::MissingDefault,
                coord: None,
            },
            Err(_) => GeoReadResult {
                raw_bytes: GEO_UNKNOWN,
                status: NvramVarStatus::ReadError,
                coord: None,
            },
        }
    }
}

/// Schreibfähiges NVRAM-Backend (nur mit Feature `write`, für Kernel & Tests).
#[cfg(feature = "write")]
pub trait NvramWriteBackend: NvramReadBackend {
    /// Schreibt `data` (darf niemals leer sein) unter `FERRUM_CONFIG_GUID` mit Attribut `0x0000_0007`.
    fn set_var(&mut self, name_utf16: *const u16, data: &[u8]) -> Result<(), NvramEfiError>;
}

/// UEFI-Runtime-Backend für den Kernel nach `ExitBootServices()`.
///
/// Ruft bewusst kein `QueryVariableInfo()` auf (Apple EFI 1.10 Kompatibilität).
#[cfg(feature = "write")]
#[derive(Clone, Copy)]
pub struct EfiRuntimeNvramBackend {
    get_variable_addr: u64,
    set_variable_addr: u64,
}

#[cfg(feature = "write")]
impl EfiRuntimeNvramBackend {
    #[inline]
    pub const fn new(get_variable_addr: u64, set_variable_addr: u64) -> Self {
        Self {
            get_variable_addr,
            set_variable_addr,
        }
    }

    /// Schreibt eine beliebige EFI-NVRAM-Variable unter expliziter `guid` & `attrs`
    /// (z. B. Apple `efi-boot-device-data` oder UEFI `BootXXXX`/`BootNext`).
    pub fn set_var_with_guid(
        &mut self,
        name_utf16: *const u16,
        guid: &EfiGuid,
        attrs: u32,
        data: &[u8],
    ) -> Result<(), NvramEfiError> {
        if data.is_empty() {
            return Err(NvramEfiError::EmptyWriteRejected);
        }
        if self.set_variable_addr == 0 {
            return Err(NvramEfiError::Unavailable);
        }
        // SAFETY: Adresse stammt aus `EFI_RUNTIME_SERVICES::SetVariable`.
        let set_fn: EfiSetVariableFn =
            unsafe { core::mem::transmute(self.set_variable_addr as usize) };
        let status = set_fn(
            name_utf16,
            guid,
            attrs,
            data.len(),
            data.as_ptr() as *const c_void,
        );
        if status == 0 {
            Ok(())
        } else {
            Err(NvramEfiError::from_status(status))
        }
    }
}

#[cfg(feature = "write")]
impl NvramReadBackend for EfiRuntimeNvramBackend {
    fn get_var(&self, name_utf16: *const u16, buf: &mut [u8]) -> Result<usize, NvramEfiError> {
        EfiGetVariableReader::new(self.get_variable_addr).get_var(name_utf16, buf)
    }
}

#[cfg(feature = "write")]
impl NvramWriteBackend for EfiRuntimeNvramBackend {
    fn set_var(&mut self, name_utf16: *const u16, data: &[u8]) -> Result<(), NvramEfiError> {
        if data.is_empty() {
            return Err(NvramEfiError::EmptyWriteRejected);
        }
        if self.set_variable_addr == 0 {
            return Err(NvramEfiError::Unavailable);
        }
        // SAFETY: Adresse stammt aus `EFI_RUNTIME_SERVICES::SetVariable`.
        let set_fn: EfiSetVariableFn =
            unsafe { core::mem::transmute(self.set_variable_addr as usize) };
        let status = set_fn(
            name_utf16,
            &FERRUM_CONFIG_GUID,
            EFI_VAR_NV_BS_RT,
            data.len(),
            data.as_ptr() as *const c_void,
        );
        if status == 0 {
            Ok(())
        } else {
            Err(NvramEfiError::from_status(status))
        }
    }
}

/// Ergebnis eines einmaligen Bootdauer-Commits beim Ready-Milestone.
#[cfg(feature = "write")]
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum BootTimeCommitOutcome {
    /// Bereits in diesem Bootvorgang versucht/erledigt.
    AlreadyCommitted,
    /// Keine Änderung nötig (`new_q == 0` oder `|old_q - new_q| < 2`).
    SkippedWithinThreshold { old_q: u8, new_q: u8 },
    /// Erfolgreich ins NVRAM geschrieben.
    Written { old_q: u8, new_q: u8, new_byte: u8 },
    /// `SetVariable` fehlgeschlagen (kein Retry).
    WriteFailed(NvramEfiError),
}

/// Kernel-Store mit Einmal-Guard, 2-Stufen-Hysterese, RMW-Prüfung und Lautstärke-Debounce.
#[cfg(feature = "write")]
pub struct NvramKernelStore<B: NvramWriteBackend> {
    backend: B,
    handoff: NvramBootHandoff,
    boot_time_committed: bool,
    vol_debouncer: VolumeDebouncer,
    pub last_write_error: Option<NvramEfiError>,
}

#[cfg(feature = "write")]
impl<B: NvramWriteBackend> NvramKernelStore<B> {
    pub const fn new(backend: B, handoff: NvramBootHandoff) -> Self {
        Self {
            backend,
            handoff,
            boot_time_committed: false,
            vol_debouncer: VolumeDebouncer::new(handoff.chime_volume),
            last_write_error: None,
        }
    }

    pub const fn handoff(&self) -> &NvramBootHandoff {
        &self.handoff
    }

    /// Persistiert eine gültige `KeyboardLayout`-ID (`0x00..=0x05`), sofern sie sich vom
    /// aktuellen NVRAM-Zustand unterscheidet. Gibt `Ok(true)` bei tatsächlichem Write zurück.
    pub fn commit_keyboard_layout(&mut self, layout_id: u8) -> Result<bool, NvramEfiError> {
        if crate::KeyboardLayoutId::from_byte(layout_id).is_none() {
            return Err(NvramEfiError::EfiStatus(0x8000_0000_0000_0002));
        }
        if self.handoff.keyboard_layout_status == NvramVarStatus::Valid
            && self.handoff.keyboard_layout == layout_id
        {
            return Ok(false);
        }
        match self
            .backend
            .set_var(crate::VAR_KEYBOARD_LAYOUT_UTF16.as_ptr(), &[layout_id])
        {
            Ok(()) => {
                self.handoff.keyboard_layout = layout_id;
                self.handoff.keyboard_layout_status = NvramVarStatus::Valid;
                self.last_write_error = None;
                Ok(true)
            }
            Err(err) => {
                self.last_write_error = Some(err);
                Err(err)
            }
        }
    }

    /// Speichert die gemessene Bootdauer maximal **einmal** pro Boot und nur bei
    /// `old_q == 0` oder `|old_q - new_q| >= 2`.
    pub fn commit_boot_duration_once(&mut self, measured_ms: u64) -> BootTimeCommitOutcome {
        if self.boot_time_committed {
            return BootTimeCommitOutcome::AlreadyCommitted;
        }
        self.boot_time_committed = true;

        let new_q = encode_boot_time(measured_ms);
        let cached_old_q = boot_time_code(self.handoff.persisted_boot_config);
        // Liegt `new_q` bereits innerhalb der 2-Stufen-Hysterese zum vor `ExitBootServices()`
        // gelesenen Wert, sparen wir auch den post-EBS-`GetVariable`-Aufruf komplett ein.
        if update_boot_time(self.handoff.persisted_boot_config, new_q).is_none() {
            return BootTimeCommitOutcome::SkippedWithinThreshold {
                old_q: cached_old_q,
                new_q,
            };
        }
        // Frischer RMW-Read vor echtem Write, um zwischenzeitliche Änderungen an den Chime-Bits zu bewahren.
        let mut fresh = [0u8; 1];
        let persisted_byte = match self
            .backend
            .get_var(VAR_BOOT_CONFIG_UTF16.as_ptr(), &mut fresh)
        {
            Ok(1) => {
                self.handoff.persisted_boot_config = fresh[0];
                self.handoff.boot_config_status = NvramVarStatus::Valid;
                fresh[0]
            }
            Err(NvramEfiError::NotFound) => self.handoff.persisted_boot_config,
            _ => self.handoff.persisted_boot_config,
        };
        let old_q = boot_time_code(persisted_byte);

        let Some(new_byte) = update_boot_time(persisted_byte, new_q) else {
            return BootTimeCommitOutcome::SkippedWithinThreshold { old_q, new_q };
        };

        match self
            .backend
            .set_var(VAR_BOOT_CONFIG_UTF16.as_ptr(), &[new_byte])
        {
            Ok(()) => {
                self.handoff.persisted_boot_config = new_byte;
                self.handoff.boot_config = new_byte;
                self.handoff.boot_config_status = NvramVarStatus::Valid;
                BootTimeCommitOutcome::Written {
                    old_q,
                    new_q,
                    new_byte,
                }
            }
            Err(e) => {
                self.last_write_error = Some(e);
                BootTimeCommitOutcome::WriteFailed(e)
            }
        }
    }

    /// Aktualisiert die Chime-Bits unter Erhalt der gespeicherten Timing-Bits.
    pub fn set_chime(&mut self, chime: Chime) -> Result<bool, NvramEfiError> {
        let new_byte = with_chime(self.handoff.persisted_boot_config, chime);
        if new_byte == self.handoff.persisted_boot_config {
            return Ok(false);
        }
        self.backend
            .set_var(VAR_BOOT_CONFIG_UTF16.as_ptr(), &[new_byte])?;
        self.handoff.persisted_boot_config = new_byte;
        self.handoff.boot_config = new_byte;
        self.handoff.boot_config_status = NvramVarStatus::Valid;
        Ok(true)
    }

    /// Registriert eine Lautstärkeänderung für verzögertes Persistieren (1 s Ruhezeit).
    pub fn set_volume_debounced(&mut self, volume_byte: u8, now_ms: u64) {
        self.handoff.chime_volume = volume_byte;
        self.vol_debouncer.schedule(volume_byte, now_ms);
    }

    /// Schreibt eine fällige Lautstärkeänderung ins NVRAM.
    pub fn poll_volume_write(&mut self, now_ms: u64) -> Result<bool, NvramEfiError> {
        let Some(val) = self.vol_debouncer.poll_ready(now_ms) else {
            return Ok(false);
        };
        self.backend
            .set_var(VAR_CHIME_VOLUME_UTF16.as_ptr(), &[val])?;
        self.vol_debouncer.mark_persisted(val);
        self.handoff.chime_volume = val;
        self.handoff.chime_volume_status = NvramVarStatus::Valid;
        Ok(true)
    }

    /// Erzwingt das sofortige Persistieren einer ausstehenden Lautstärkeänderung.
    pub fn flush_pending_volume(&mut self) -> Result<bool, NvramEfiError> {
        let Some(val) = self.vol_debouncer.flush() else {
            return Ok(false);
        };
        self.backend
            .set_var(VAR_CHIME_VOLUME_UTF16.as_ptr(), &[val])?;
        self.vol_debouncer.mark_persisted(val);
        self.handoff.chime_volume = val;
        self.handoff.chime_volume_status = NvramVarStatus::Valid;
        Ok(true)
    }
}

#[cfg(test)]
mod tests {
    use core::cell::Cell;

    use super::*;

    struct MockNvram {
        boot_config: Option<u8>,
        boot_config_len: usize,
        chime_volume: Option<u8>,
        geo: Option<[u8; 3]>,
        geo_reads: Cell<usize>,
        #[cfg(feature = "write")]
        writes: usize,
        #[cfg(feature = "write")]
        fail_writes: bool,
    }

    impl MockNvram {
        fn empty() -> Self {
            Self {
                boot_config: None,
                boot_config_len: 1,
                chime_volume: None,
                geo: None,
                geo_reads: Cell::new(0),
                #[cfg(feature = "write")]
                writes: 0,
                #[cfg(feature = "write")]
                fail_writes: false,
            }
        }
    }

    fn utf16_eq(a: *const u16, b: &[u16]) -> bool {
        for (i, &ch) in b.iter().enumerate() {
            let cur = unsafe { *a.add(i) };
            if cur != ch {
                return false;
            }
            if ch == 0 {
                return true;
            }
        }
        false
    }

    impl NvramReadBackend for MockNvram {
        fn get_var(&self, name_utf16: *const u16, buf: &mut [u8]) -> Result<usize, NvramEfiError> {
            if utf16_eq(name_utf16, &VAR_BOOT_CONFIG_UTF16) {
                let Some(v) = self.boot_config else {
                    return Err(NvramEfiError::NotFound);
                };
                if self.boot_config_len > buf.len() {
                    return Err(NvramEfiError::BufferTooSmall);
                }
                buf[0] = v;
                return Ok(self.boot_config_len);
            }
            if utf16_eq(name_utf16, &VAR_CHIME_VOLUME_UTF16) {
                let Some(v) = self.chime_volume else {
                    return Err(NvramEfiError::NotFound);
                };
                buf[0] = v;
                return Ok(1);
            }
            if utf16_eq(name_utf16, &VAR_GEO_POSITION_UTF16) {
                self.geo_reads.set(self.geo_reads.get() + 1);
                let Some(g) = self.geo else {
                    return Err(NvramEfiError::NotFound);
                };
                buf[..3].copy_from_slice(&g);
                return Ok(3);
            }
            Err(NvramEfiError::NotFound)
        }
    }

    #[cfg(feature = "write")]
    impl NvramWriteBackend for MockNvram {
        fn set_var(&mut self, name_utf16: *const u16, data: &[u8]) -> Result<(), NvramEfiError> {
            if data.is_empty() {
                return Err(NvramEfiError::EmptyWriteRejected);
            }
            if self.fail_writes {
                return Err(NvramEfiError::EfiStatus(EFI_ERROR_BIT | 9));
            }
            self.writes += 1;
            if utf16_eq(name_utf16, &VAR_BOOT_CONFIG_UTF16) && data.len() == 1 {
                self.boot_config = Some(data[0]);
                self.boot_config_len = 1;
                return Ok(());
            }
            if utf16_eq(name_utf16, &VAR_CHIME_VOLUME_UTF16) && data.len() == 1 {
                self.chime_volume = Some(data[0]);
                return Ok(());
            }
            Err(NvramEfiError::EfiStatus(EFI_ERROR_BIT | 2))
        }
    }

    #[test]
    fn bootloader_reader_never_reads_geo_and_handles_missing_malformed() {
        let mut mock = MockNvram::empty();
        mock.geo = Some([0x9D, 0x0E, 0x1C]);
        let reader = NvramReader::new(mock);
        let h = reader.read_boot_settings();
        assert_eq!(h.boot_config, BOOT_DEFAULT);
        assert_eq!(h.chime_volume, VOLUME_DEFAULT);
        assert_eq!(h.boot_config_status, NvramVarStatus::MissingDefault);
        assert_eq!(h.chime_volume_status, NvramVarStatus::MissingDefault);
        assert_eq!(reader.backend.geo_reads.get(), 0);

        let mut bad = MockNvram::empty();
        bad.boot_config = Some(0x6E);
        bad.boot_config_len = 2; // Malformed -> BufferTooSmall
        let h2 = NvramReader::new(bad).read_boot_settings();
        assert_eq!(h2.boot_config, BOOT_DEFAULT);
        assert_eq!(h2.boot_config_status, NvramVarStatus::Malformed);
    }

    #[cfg(feature = "write")]
    #[test]
    fn kernel_store_two_step_threshold_and_single_attempt_guard() {
        let mock = MockNvram::empty();
        let handoff = NvramReader::new(mock).read_boot_settings();
        let mut store = NvramKernelStore::new(MockNvram::empty(), handoff);

        // Erstboot schreibt einmal.
        let out = store.commit_boot_duration_once(10_000);
        assert_eq!(
            out,
            BootTimeCommitOutcome::Written {
                old_q: 0,
                new_q: 46,
                new_byte: 0x6E
            }
        );
        assert_eq!(store.backend.writes, 1);
        // Zweiter Aufruf im selben Boot -> ignoriert.
        assert_eq!(
            store.commit_boot_duration_once(60_000),
            BootTimeCommitOutcome::AlreadyCommitted
        );
        assert_eq!(store.backend.writes, 1);

        // Nächster Boot mit 1 Stufe Abweichung (47) -> 0 Writes.
        let mut m2 = MockNvram::empty();
        m2.boot_config = Some(0x6E);
        let h2 = NvramReader::new(MockNvram {
            boot_config: Some(0x6E),
            boot_config_len: 1,
            chime_volume: None,
            geo: None,
            geo_reads: Cell::new(0),
            writes: 0,
            fail_writes: false,
        })
        .read_boot_settings();
        let mut s2 = NvramKernelStore::new(m2, h2);
        assert_eq!(
            s2.commit_boot_duration_once(12_000),
            BootTimeCommitOutcome::SkippedWithinThreshold {
                old_q: 46,
                new_q: 47
            }
        );
        assert_eq!(s2.backend.writes, 0);

        // Schreibfehler -> genau 1 Versuch, kein Panic/Loop.
        let mut m3 = MockNvram::empty();
        m3.fail_writes = true;
        let mut s3 = NvramKernelStore::new(m3, NvramBootHandoff::defaults());
        assert!(matches!(
            s3.commit_boot_duration_once(10_000),
            BootTimeCommitOutcome::WriteFailed(_)
        ));
        assert_eq!(s3.backend.writes, 0);
        assert_eq!(
            s3.commit_boot_duration_once(10_000),
            BootTimeCommitOutcome::AlreadyCommitted
        );
    }
}
