//! Verwaltung der bis zu 8 gerichteten TTY-Sessions im Kompass-Workspace.
//!
//! Anordnung rund um `Cmd+A` (Fullscreen, `-2 pt`-Schrift) auf QWERTZ-Tastatur:
//! - `Cmd+W` = NW `(-1, -1)` | `Cmd+E` = N `(0, -1)` (System-Session) | `Cmd+R` = NE `(+1, -1)`
//! - `Cmd+S` = W  `(-1,  0)` | `Cmd+A` = Fullscreen                   | `Cmd+D` = E  `(+1,  0)`
//! - `Cmd+Y` (HID `0x1D`, US `Z`) = SW `(-1, +1)` | `Cmd+X` = S `(0, +1)` | `Cmd+C` = SE `(+1, +1)`

use alloc::alloc::{alloc_zeroed, handle_alloc_error};
use alloc::boxed::Box;
use alloc::string::String;
use core::alloc::Layout;
use core::fmt::Write;

use crate::tty::vim_cmd::WindowCmdMode;
use crate::tty::TtySessionServer;

/// Anzahl fester Kompass-Slots im Workspace.
pub const MAX_SESSIONS: usize = 8;

/// Die 8 Himmelsrichtungen des TTY-Kompass-Workspaces.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
#[repr(u8)]
pub enum CompassDir {
    North = 0,     // Cmd+E (initiale System-Session)
    NorthEast = 1, // Cmd+R
    East = 2,      // Cmd+D
    SouthEast = 3, // Cmd+C
    South = 4,     // Cmd+X
    SouthWest = 5, // Cmd+Y (DE) / Cmd+Z (US), HID-Usage 0x1D
    West = 6,      // Cmd+S
    NorthWest = 7, // Cmd+W
}

impl CompassDir {
    /// Alle 8 Richtungen im Uhrzeigersinn ab Norden.
    pub const ALL: [Self; MAX_SESSIONS] = [
        Self::North,
        Self::NorthEast,
        Self::East,
        Self::SouthEast,
        Self::South,
        Self::SouthWest,
        Self::West,
        Self::NorthWest,
    ];

    /// Slot-Index (`0..8`).
    #[inline]
    pub const fn index(self) -> usize {
        self as usize
    }

    /// Wandelt einen Index `0..8` in eine [`CompassDir`] um.
    #[allow(dead_code)]
    #[inline]
    pub const fn from_index(idx: usize) -> Option<Self> {
        match idx {
            0 => Some(Self::North),
            1 => Some(Self::NorthEast),
            2 => Some(Self::East),
            3 => Some(Self::SouthEast),
            4 => Some(Self::South),
            5 => Some(Self::SouthWest),
            6 => Some(Self::West),
            7 => Some(Self::NorthWest),
            _ => None,
        }
    }

    /// Richtungsvektor `(dx, dy)` in Bildschirmkoordinaten (`+x` = rechts, `+y` = unten).
    #[inline]
    pub const fn vector(self) -> (i8, i8) {
        match self {
            Self::North => (0, -1),
            Self::NorthEast => (1, -1),
            Self::East => (1, 0),
            Self::SouthEast => (1, 1),
            Self::South => (0, 1),
            Self::SouthWest => (-1, 1),
            Self::West => (-1, 0),
            Self::NorthWest => (-1, -1),
        }
    }

    /// Kurzes Kompass-Label für Windrose & Statusmeldungen.
    #[inline]
    pub const fn label(self) -> &'static str {
        match self {
            Self::North => "N",
            Self::NorthEast => "NE",
            Self::East => "E",
            Self::SouthEast => "SE",
            Self::South => "S",
            Self::SouthWest => "SW",
            Self::West => "W",
            Self::NorthWest => "NW",
        }
    }

    /// Tastenkürzel-Hinweis (QWERTZ-Belegung).
    #[inline]
    pub const fn key_hint(self) -> &'static str {
        match self {
            Self::North => "Cmd+E",
            Self::NorthEast => "Cmd+R",
            Self::East => "Cmd+D",
            Self::SouthEast => "Cmd+C",
            Self::South => "Cmd+X",
            Self::SouthWest => "Cmd+Y",
            Self::West => "Cmd+S",
            Self::NorthWest => "Cmd+W",
        }
    }

    /// Nur die initiale Nord-Session (`Cmd+E`) trägt Boot-Diagnose & vollen Telemetrie-Footer.
    #[inline]
    pub const fn is_system_session(self) -> bool {
        matches!(self, Self::North)
    }

    /// Löst einen USB-HID-Usage-Code (ohne Modifier) auf die physische QWERTZ-Kompasstaste auf.
    ///
    /// Süd-West liegt auf HID-Usage `0x1D` (`Y` auf DE-ISO, `Z` auf US-ANSI).
    #[inline]
    pub const fn from_hid_usage(usage: u8) -> Option<Self> {
        match usage {
            0x1A => Some(Self::NorthWest), // W
            0x08 => Some(Self::North),     // E
            0x15 => Some(Self::NorthEast), // R
            0x16 => Some(Self::West),      // S
            0x07 => Some(Self::East),      // D
            0x1D => Some(Self::SouthWest), // Y (DE) / Z (US)
            0x1B => Some(Self::South),     // X
            0x06 => Some(Self::SouthEast), // C
            _ => None,
        }
    }
}

/// Beabsichtigte Zustandsänderung beim Auslösen eines Kompass-Shortcuts.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum CompassIntent {
    /// Die aktuell aktive Session gleitet in Richtung `dir.vector()` aus dem Bild (`active = None`).
    Hide(CompassDir),
    /// Es ist keine Session aktiv; `dir` wird ggf. lazy angelegt und gleitet von `dir.vector()` herein.
    Show(CompassDir),
    /// Zweistufiger Wechsel ohne Überlappung: `from` gleitet nach `-to.vector()` raus, dann `to` von `to.vector()` rein.
    Switch { from: CompassDir, to: CompassDir },
}

/// Eine einzelne, unabhängig gepufferte TTY-Session auf dem Kernel-Heap.
pub struct TtySession {
    pub dir: CompassDir,
    pub server: TtySessionServer,
    pub cwd: String,
    pub dirty_full: bool,
}

impl TtySession {
    /// Alloziert eine neue Session sicher über `alloc_zeroed` + explizite In-Place-Init
    /// (vermeidet sowohl große Stack-Copies als auch `Option`/Enum-Niche-Bugs).
    #[inline(never)]
    pub fn alloc_boxed(dir: CompassDir, initial_cwd: &str) -> Box<Self> {
        let layout = Layout::new::<Self>();
        // SAFETY: `TtySession` ist non-ZST; alle Felder inkl. Enums/`Option` werden
        // explizit per `ptr::write` / `init_in_place` initialisiert.
        let raw = unsafe { alloc_zeroed(layout) as *mut Self };
        if raw.is_null() {
            handle_alloc_error(layout);
        }
        let cwd_str = if initial_cwd.is_empty() {
            String::from("/")
        } else {
            String::from(initial_cwd)
        };
        unsafe {
            core::ptr::addr_of_mut!((*raw).dir).write(dir);
            TtySessionServer::init_in_place(core::ptr::addr_of_mut!((*raw).server));
            core::ptr::addr_of_mut!((*raw).cwd).write(cwd_str);
            core::ptr::addr_of_mut!((*raw).dirty_full).write(true);
            Box::from_raw(raw)
        }
    }
}

/// Aktiver `watch [ms] <cmd>`-Hintergrundjob einer Session (`[UX-08]`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct WatchJob {
    pub command: String,
    pub interval_ms: u64,
    pub next_due_ms: u64,
}

/// Zentraler Verwalter aller 8 lazy-allozierten TTY-Sessions samt Focus-Historie, Fullscreen- & Vim-Zustand.
pub struct SessionManager {
    slots: [Option<Box<TtySession>>; MAX_SESSIONS],
    focus_history: [Option<CompassDir>; MAX_SESSIONS],
    active: Option<CompassDir>,
    fullscreen: bool,
    pub vim_mode: WindowCmdMode,
    vim_status: Option<(String, bool)>,
    vim_rev: u64,
    pub vsplit_peer: Option<CompassDir>,
    pub last_search: Option<String>,
    yank_register: String,
    pub watch_job: Option<(CompassDir, WatchJob)>,
    pub last_rprompt: Option<String>,
}

impl Default for SessionManager {
    fn default() -> Self {
        Self::new()
    }
}

impl SessionManager {
    /// Erzeugt einen leeren `SessionManager` mit explizit auf `None` gesetzten Slots.
    pub const fn new() -> Self {
        Self {
            slots: [None, None, None, None, None, None, None, None],
            focus_history: [None; MAX_SESSIONS],
            active: None,
            fullscreen: false,
            vim_mode: WindowCmdMode::Prompt,
            vim_status: None,
            vim_rev: 0,
            vsplit_peer: None,
            last_search: None,
            yank_register: String::new(),
            watch_job: None,
            last_rprompt: None,
        }
    }

    /// Initialisiert einen `alloc_zeroed`-Speicherbereich explizit (verhindert Niche-Bugs!).
    ///
    /// # Safety
    /// `dst` muss auf gültigen, ausgerichteten Speicher für `SessionManager` zeigen.
    pub unsafe fn init_in_place(dst: *mut Self) {
        unsafe {
            let slots_ptr = core::ptr::addr_of_mut!((*dst).slots) as *mut Option<Box<TtySession>>;
            let hist_ptr = core::ptr::addr_of_mut!((*dst).focus_history) as *mut Option<CompassDir>;
            for i in 0..MAX_SESSIONS {
                slots_ptr.add(i).write(None);
                hist_ptr.add(i).write(None);
            }
            core::ptr::addr_of_mut!((*dst).active).write(None);
            core::ptr::addr_of_mut!((*dst).fullscreen).write(false);
            core::ptr::addr_of_mut!((*dst).vim_mode).write(WindowCmdMode::Prompt);
            core::ptr::addr_of_mut!((*dst).vim_status).write(None);
            core::ptr::addr_of_mut!((*dst).vim_rev).write(0);
            core::ptr::addr_of_mut!((*dst).vsplit_peer).write(None);
            core::ptr::addr_of_mut!((*dst).last_search).write(None);
            core::ptr::addr_of_mut!((*dst).yank_register).write(String::new());
            core::ptr::addr_of_mut!((*dst).watch_job).write(None);
            core::ptr::addr_of_mut!((*dst).last_rprompt).write(None);
        }
    }

    /// Speichert bis zu `2048 B` im globalen Cross-Session-Yank-Register (`[UX-05]`).
    pub fn set_yank(&mut self, text: &str) {
        let mut cut = text.len().min(2048);
        while cut > 0 && !text.is_char_boundary(cut) {
            cut -= 1;
        }
        self.yank_register.clear();
        self.yank_register.push_str(&text[..cut]);
    }

    #[inline]
    pub fn yank(&self) -> &str {
        self.yank_register.as_str()
    }

    fn remove_from_history(&mut self, dir: CompassDir) {
        let mut out = [None; MAX_SESSIONS];
        let mut n = 0usize;
        for d in self.focus_history.into_iter().flatten() {
            if d != dir && n < MAX_SESSIONS {
                out[n] = Some(d);
                n += 1;
            }
        }
        self.focus_history = out;
    }

    fn push_focus_history(&mut self, dir: CompassDir) {
        self.remove_from_history(dir);
        for slot in &mut self.focus_history {
            if slot.is_none() {
                *slot = Some(dir);
                return;
            }
        }
    }

    /// Liefert die zuletzt fokussierte, noch offene Session außer `excluding`.
    pub fn previous_session(&self, excluding: CompassDir) -> Option<CompassDir> {
        for d in self.focus_history.iter().rev().flatten() {
            if *d != excluding && self.slots[d.index()].is_some() {
                return Some(*d);
            }
        }
        CompassDir::ALL
            .into_iter()
            .find(|&d| d != excluding && self.slots[d.index()].is_some())
    }

    #[inline]
    pub const fn active_dir(&self) -> Option<CompassDir> {
        self.active
    }

    #[inline]
    pub fn set_active_raw(&mut self, dir: Option<CompassDir>) {
        if let Some(d) = dir {
            self.push_focus_history(d);
        }
        if self.active != dir {
            self.active = dir;
            self.vim_rev = self.vim_rev.wrapping_add(1);
        }
    }

    #[inline]
    pub const fn is_fullscreen(&self) -> bool {
        self.fullscreen
    }

    #[allow(dead_code)]
    #[inline]
    pub fn set_fullscreen(&mut self, fs: bool) {
        if self.fullscreen != fs {
            self.fullscreen = fs;
            self.vim_rev = self.vim_rev.wrapping_add(1);
        }
    }

    #[inline]
    pub fn toggle_fullscreen(&mut self) -> bool {
        self.fullscreen = !self.fullscreen;
        self.vim_rev = self.vim_rev.wrapping_add(1);
        self.fullscreen
    }

    #[inline]
    pub const fn vim_rev(&self) -> u64 {
        self.vim_rev
    }

    #[inline]
    pub fn bump_vim_rev(&mut self) {
        self.vim_rev = self.vim_rev.wrapping_add(1);
    }

    #[inline]
    pub fn vim_status(&self) -> Option<(&str, bool)> {
        self.vim_status.as_ref().map(|(s, err)| (s.as_str(), *err))
    }

    pub fn set_vim_status(&mut self, msg: String, is_error: bool) {
        self.vim_status = Some((msg, is_error));
        self.vim_rev = self.vim_rev.wrapping_add(1);
    }

    pub fn clear_vim_status(&mut self) {
        if self.vim_status.take().is_some() {
            self.vim_rev = self.vim_rev.wrapping_add(1);
        }
    }

    #[allow(dead_code)]
    #[inline]
    pub fn has_session(&self, dir: CompassDir) -> bool {
        self.slots[dir.index()].is_some()
    }

    /// Bitmaske aller aktuell offenen Sessions (Bit `dir.index()` = 1).
    pub fn occupied_mask(&self) -> u8 {
        let mut mask = 0u8;
        for dir in CompassDir::ALL {
            if self.slots[dir.index()].is_some() {
                mask |= 1u8 << dir.index();
            }
        }
        mask
    }

    /// Anzahl der aktuell offenen (im Heap gehaltenen) Sessions.
    pub fn open_count(&self) -> usize {
        self.slots.iter().filter(|s| s.is_some()).count()
    }

    #[inline]
    pub fn get(&self, dir: CompassDir) -> Option<&TtySession> {
        self.slots[dir.index()].as_deref()
    }

    #[inline]
    pub fn get_mut(&mut self, dir: CompassDir) -> Option<&mut TtySession> {
        self.slots[dir.index()].as_deref_mut()
    }

    #[inline]
    pub fn active_session(&self) -> Option<&TtySession> {
        self.active.and_then(|d| self.get(d))
    }

    #[inline]
    pub fn active_session_mut(&mut self) -> Option<&mut TtySession> {
        self.active.and_then(|d| self.get_mut(d))
    }

    /// Arbeitsverzeichnis der aktiven Session (Fallback `"/"`).
    #[inline]
    pub fn active_cwd(&self) -> &str {
        self.active_session().map_or("/", |s| s.cwd.as_str())
    }

    /// Synchronisiert das `cwd` der aktiven Session aus dem `VfsState`.
    pub fn sync_cwd_from_vfs(&mut self, vfs_cwd: &str) {
        if let Some(sess) = self.active_session_mut() {
            if sess.cwd != vfs_cwd {
                sess.cwd.clear();
                sess.cwd.push_str(vfs_cwd);
            }
        }
    }

    /// Liefert die Session in `dir` oder legt sie lazy auf dem Heap an (`inherit_cwd` als Start-`cwd`).
    /// Rückgabe: `(Referenz, wurde_neu_angelegt)`.
    pub fn ensure_session(
        &mut self,
        dir: CompassDir,
        inherit_cwd: &str,
    ) -> (&mut TtySession, bool) {
        let idx = dir.index();
        let created = if self.slots[idx].is_none() {
            self.slots[idx] = Some(TtySession::alloc_boxed(dir, inherit_cwd));
            true
        } else {
            false
        };
        let sess = self.slots[idx]
            .as_deref_mut()
            .expect("session slot populated");
        (sess, created)
    }

    /// Schließt eine Session endgültig und gibt ihren Heap-Speicher sofort frei (`drop`).
    /// Falls `dir` aktiv war, kommt automatisch die zuletzt fokussierte übrige Session
    /// in den Vordergrund (oder `None`, falls keine Session mehr offen ist).
    pub fn close_session(&mut self, dir: CompassDir) -> bool {
        let removed = self.slots[dir.index()].take().is_some();
        self.remove_from_history(dir);
        if self.active == Some(dir) {
            self.active = self.previous_session(dir);
            self.vim_mode = WindowCmdMode::Prompt;
            self.vim_status = None;
            self.vim_rev = self.vim_rev.wrapping_add(1);
        }
        removed
    }

    /// Berechnet die gewünschte Transition für einen `Cmd+<Richtung>`- oder `:north`-Aufruf.
    pub fn resolve_compass_intent(&self, target: CompassDir) -> CompassIntent {
        match self.active {
            Some(cur) if cur == target => CompassIntent::Hide(target),
            Some(cur) => CompassIntent::Switch {
                from: cur,
                to: target,
            },
            None => CompassIntent::Show(target),
        }
    }

    /// Formatiert eine kompakte Übersicht aller offenen Sessions für `:sessions` / `:ls`.
    pub fn format_session_list(&self, out: &mut String) {
        let open = self.open_count();
        let _ = writeln!(
            out,
            "\x1b[1;38;5;222m[SESSIONS]\x1b[0m {}/{} aktiv (fullscreen={}):",
            open, MAX_SESSIONS, self.fullscreen
        );
        if open == 0 {
            let _ = writeln!(out, "  (keine offenen Sessions)");
            return;
        }
        for dir in CompassDir::ALL {
            if let Some(sess) = self.get(dir) {
                let mark = if self.active == Some(dir) { "*" } else { " " };
                let role = if dir.is_system_session() {
                    "sys"
                } else {
                    "tty"
                };
                let _ = writeln!(
                    out,
                    "  {} {:<2} ({}) [{}] lines={} cwd={} state={}",
                    mark,
                    dir.label(),
                    dir.key_hint(),
                    role,
                    sess.server.line_count(),
                    sess.cwd,
                    sess.server.session_state().as_str()
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn qwertz_compass_hid_mapping_and_vectors() {
        assert_eq!(
            CompassDir::from_hid_usage(0x1A),
            Some(CompassDir::NorthWest)
        );
        assert_eq!(CompassDir::from_hid_usage(0x08), Some(CompassDir::North));
        assert_eq!(
            CompassDir::from_hid_usage(0x15),
            Some(CompassDir::NorthEast)
        );
        assert_eq!(CompassDir::from_hid_usage(0x16), Some(CompassDir::West));
        assert_eq!(CompassDir::from_hid_usage(0x07), Some(CompassDir::East));
        // QWERTZ: Y physisch links neben X = HID-Usage 0x1D (auf US = Z)
        assert_eq!(
            CompassDir::from_hid_usage(0x1D),
            Some(CompassDir::SouthWest)
        );
        assert_eq!(CompassDir::from_hid_usage(0x1B), Some(CompassDir::South));
        assert_eq!(
            CompassDir::from_hid_usage(0x06),
            Some(CompassDir::SouthEast)
        );
        assert_eq!(CompassDir::from_hid_usage(0x04), None); // Cmd+A ist Fullscreen
        assert_eq!(CompassDir::from_hid_usage(0x14), None); // Cmd+Q ist Close
        assert_eq!(CompassDir::from_hid_usage(0x50), None); // Cmd+Left bleibt Home
        assert_eq!(CompassDir::from_hid_usage(0x4F), None); // Cmd+Right bleibt End

        assert_eq!(CompassDir::North.vector(), (0, -1));
        assert_eq!(CompassDir::South.vector(), (0, 1));
        assert_eq!(CompassDir::SouthWest.vector(), (-1, 1));
        assert!(CompassDir::North.is_system_session());
        assert!(!CompassDir::South.is_system_session());
    }

    #[test]
    fn create_switch_cwd_inherit_close_all_and_reuse() {
        let mut mgr = SessionManager::new();
        assert_eq!(mgr.open_count(), 0);
        assert_eq!(mgr.occupied_mask(), 0);
        assert_eq!(mgr.active_cwd(), "/");

        // Initiale Nord-Session anlegen (System-Session).
        let (n, created) = mgr.ensure_session(CompassDir::North, "/");
        assert!(created);
        n.server.push_log_str("boot-n\n");
        n.cwd = String::from("/boot/efi");
        mgr.set_active_raw(Some(CompassDir::North));
        assert_eq!(mgr.occupied_mask(), 0b0000_0001);

        // Toggle-Hide auf aktiver Richtung.
        assert_eq!(
            mgr.resolve_compass_intent(CompassDir::North),
            CompassIntent::Hide(CompassDir::North)
        );
        // Wechsel N -> S.
        assert_eq!(
            mgr.resolve_compass_intent(CompassDir::South),
            CompassIntent::Switch {
                from: CompassDir::North,
                to: CompassDir::South
            }
        );

        // Neue Session S erbt das aktuelle cwd von N.
        let inherit = String::from(mgr.active_cwd());
        let (s, created_s) = mgr.ensure_session(CompassDir::South, &inherit);
        assert!(created_s);
        assert_eq!(s.cwd, "/boot/efi");
        s.server.push_log_str("work-s\n");
        s.cwd = String::from("/mnt/usb");
        mgr.set_active_raw(Some(CompassDir::South));

        // Zurück nach N: alter Scrollback und altes cwd bleiben exakt erhalten!
        let (n2, created_n2) =
            mgr.ensure_session(CompassDir::North, &String::from(mgr.active_cwd()));
        assert!(!created_n2);
        assert_eq!(n2.cwd, "/boot/efi");
        assert_eq!(n2.server.iter_recent_lines(1).next(), Some("boot-n"));

        // S schließen -> zuletzt aktive Session N kommt sofort in den Vordergrund!
        assert!(mgr.close_session(CompassDir::South));
        assert!(!mgr.close_session(CompassDir::South));
        assert_eq!(mgr.open_count(), 1);
        assert_eq!(mgr.active_dir(), Some(CompassDir::North));
        // N (letzte Session) schließen -> leerer Desktop!
        assert!(mgr.close_session(CompassDir::North));
        assert_eq!(mgr.open_count(), 0);
        assert_eq!(mgr.active_dir(), None);
        assert_eq!(mgr.occupied_mask(), 0);

        // Show nach leerem Desktop startet mit Fallback "/".
        assert_eq!(
            mgr.resolve_compass_intent(CompassDir::NorthWest),
            CompassIntent::Show(CompassDir::NorthWest)
        );
        let fallback_cwd = String::from(mgr.active_cwd());
        let (nw, created_nw) = mgr.ensure_session(CompassDir::NorthWest, &fallback_cwd);
        assert!(created_nw);
        assert_eq!(nw.cwd, "/");

        // Erneut N öffnen -> frische Session, keine Altlasten.
        let (n_fresh, created_n_fresh) = mgr.ensure_session(CompassDir::North, "/");
        assert!(created_n_fresh);
        assert_eq!(n_fresh.server.line_count(), 0);
    }

    #[test]
    fn alloc_zeroed_init_in_place_leaves_all_options_none() {
        let layout = Layout::new::<SessionManager>();
        let raw = unsafe { alloc_zeroed(layout) as *mut SessionManager };
        assert!(!raw.is_null());
        unsafe {
            SessionManager::init_in_place(raw);
            let mgr = Box::from_raw(raw);
            assert_eq!(mgr.active_dir(), None);
            assert_eq!(mgr.open_count(), 0);
            assert!(!mgr.is_fullscreen());
            assert_eq!(mgr.vim_mode, WindowCmdMode::Prompt);
            assert_eq!(mgr.vim_status(), None);
        }
    }
}
