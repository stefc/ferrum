//! Dynamische `CommandRegistry` für per `__discover` gemeldete Ring-3-Utilities (`v0.11.0`).
//!
//! Speist:
//! - direkten Shell-Dispatch ohne `run` (`execute_command`)
//! - dynamische `Tab`-Completion & Live-Syntax-Highlighting (`completion.rs`)
//! - `help` (via `SysInfoReadOnly::OP_SYS_LIST_COMMANDS`) & `utils`
//!
//! **Sicherheits-Invariante (Capability-Firewall):**
//! Jeder per `OP_DISCOVER_BATCH` gemeldete [`CommandDescriptor`] wird gegen die kryptografisch
//! Ed25519-signierte `APP1`-Tabelle desselben ELFs geprüft:
//! `effective_caps = desc.requested_caps & applet_required_caps & CAP_BITS_ALL & !CAP_BIT_DISCOVERY`.
//! Geschützte Ring-0-Builtins (`watch`, `run`, `utils`, `ps`, `capls`, `ipctrace`, `ipcbench`,
//! `trap`, Hardware-Inspektoren) können niemals überschrieben werden.

use alloc::string::String;
use alloc::vec::Vec;

use ferrum_common::uabi::{
    is_valid_command_name, CommandCategory, CommandDescriptor, CompletionKind, CAP_BITS_ALL,
    CAP_BIT_DISCOVERY,
};

use crate::mm::sync::IrqSpinLock;
use crate::proc::elf_cache::ElfObjectId;

/// Obergrenze registrierter Ring-3-Befehle (schützt den Kernel-Heap gegen Spam).
pub const MAX_REGISTERED_COMMANDS: usize = 96;

/// Obergrenze registrierter Utility-ELFs.
pub const MAX_REGISTERED_UTILITIES: usize = 16;

/// Geschützte Ring-0-Builtins und Hardware-Inspektoren, die niemals per `discovery`
/// überlagert werden dürfen (sortiert für `binary_search`).
pub const RING0_BUILTIN_COMMANDS: &[&str] = &[
    "battery", "blk", "capls", "cpuid", "disks", "elfinfo", "gpt", "ipcbench", "ipctrace", "lsblk",
    "lspci", "lsusb", "msr", "pci", "ps", "ptwalk", "run", "smc", "trap", "usb", "utils", "watch",
    "xxd",
];

/// Prüft, ob `name` ein geschützter Ring-0-Builtin- oder Hardware-Inspektor-Befehl ist.
#[inline]
pub fn is_protected_builtin(name: &str) -> bool {
    RING0_BUILTIN_COMMANDS.binary_search(&name).is_ok()
}

/// Metadaten eines geladenen und kryptografisch geprüften Ring-3-Utility-Binaries.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredUtility {
    pub elf_id: ElfObjectId,
    pub name: String,
    pub esp_path: String,
    pub file_bytes: usize,
    pub applet_count: usize,
    pub command_count: usize,
    pub key_id: u32,
}

/// Ein dynamisch über `__discover` registrierter Ring-3-Shell-Befehl.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisteredCommand {
    pub name: String,
    pub utility_name: String,
    pub elf_id: ElfObjectId,
    pub applet_idx: u16,
    pub effective_caps: u32,
    pub category: CommandCategory,
    pub completion_kind: CompletionKind,
    pub flags: u8,
    pub usage: String,
    pub subcommands: String,
}

/// Zentrale, heap-basierte Kommandoregistry des Kernels (`0 B` auf dem `16-KiB`-Kernel-Stack).
pub struct CommandRegistry {
    utilities: Vec<RegisteredUtility>,
    commands: Vec<RegisteredCommand>,
}

impl Default for CommandRegistry {
    fn default() -> Self {
        Self::new()
    }
}

impl CommandRegistry {
    pub const fn new() -> Self {
        Self {
            utilities: Vec::new(),
            commands: Vec::new(),
        }
    }

    /// Leert alle registrierten Utilities und Befehle (für Tests oder Reload).
    #[allow(dead_code)]
    pub fn clear(&mut self) {
        self.utilities.clear();
        self.commands.clear();
    }

    /// Trägt ein verifiziertes Utility-Binary in die Registry ein (ersetzt ggf. denselben Namen).
    pub fn register_utility(&mut self, util: RegisteredUtility) -> Result<(), &'static str> {
        if let Some(existing) = self.utilities.iter_mut().find(|u| u.name == util.name) {
            *existing = util;
            return Ok(());
        }
        if self.utilities.len() >= MAX_REGISTERED_UTILITIES {
            return Err("utility registry full");
        }
        self.utilities.push(util);
        Ok(())
    }

    /// Aktualisiert die registrierte Befehlszahl eines geladenen Utilities nach `__discover`.
    pub fn set_utility_command_count(&mut self, elf_id: ElfObjectId, count: usize) {
        if let Some(u) = self.utilities.iter_mut().find(|u| u.elf_id == elf_id) {
            u.command_count = count;
        }
    }

    /// Registriert einen per `OP_DISCOVER_BATCH` gemeldeten Befehl unter strenger
    /// Capability-Firewall gegen die Ed25519-signierte `APP1`-Tabelle.
    pub fn register_command_checked(
        &mut self,
        elf_id: ElfObjectId,
        utility_name: &str,
        desc: &CommandDescriptor,
        applet_required_caps: u32,
        applet_count: usize,
    ) -> Result<(), &'static str> {
        if self.commands.len() >= MAX_REGISTERED_COMMANDS {
            return Err("command registry full");
        }
        if (desc.applet_idx as usize) >= applet_count {
            return Err("applet_idx out of bounds");
        }
        let name = desc.name_str();
        if !is_valid_command_name(name) {
            return Err("invalid command name");
        }
        if is_protected_builtin(name) {
            return Err("protected ring-0 builtin");
        }
        if self.commands.iter().any(|c| c.name == name) {
            return Err("duplicate command");
        }
        let category = CommandCategory::from_u8(desc.category).ok_or("invalid category")?;
        let completion_kind =
            CompletionKind::from_u8(desc.completion_kind).ok_or("invalid completion_kind")?;

        // Kryptografische Capability-Obergrenze: niemals mehr Rechte als in signiertem `APP1`,
        // und niemals `CAP_BIT_DISCOVERY` für reguläre Befehle!
        let effective_caps =
            desc.requested_caps & applet_required_caps & CAP_BITS_ALL & !CAP_BIT_DISCOVERY;

        self.commands.push(RegisteredCommand {
            name: String::from(name),
            utility_name: String::from(utility_name),
            elf_id,
            applet_idx: desc.applet_idx,
            effective_caps,
            category,
            completion_kind,
            flags: desc.flags,
            usage: String::from(desc.usage_str()),
            subcommands: String::from(desc.subcommands_str()),
        });
        Ok(())
    }

    /// Sucht einen registrierten Ring-3-Befehl anhand seines Namens.
    pub fn lookup(&self, name: &str) -> Option<RegisteredCommand> {
        self.commands.iter().find(|c| c.name == name).cloned()
    }

    /// Sucht ein geladenes Utility anhand seines Kurznamens (z. B. `"coreutils"`, `"fsutils"`).
    pub fn lookup_utility(&self, name: &str) -> Option<RegisteredUtility> {
        self.utilities.iter().find(|u| u.name == name).cloned()
    }

    /// `true`, wenn `name` als Ring-3-Befehl registriert ist.
    pub fn has_command(&self, name: &str) -> bool {
        self.commands.iter().any(|c| c.name == name)
    }

    /// Sammelt alle registrierten Ring-3-Befehle mit Präfix `prefix` (für `Tab`-Completion).
    pub fn collect_matching_names(&self, prefix: &str, out: &mut Vec<String>) {
        for c in &self.commands {
            if c.name.starts_with(prefix) && !out.iter().any(|e| e == &c.name) {
                out.push(c.name.clone());
            }
        }
    }

    /// Liefert Kopien aller registrierten Utilities.
    pub fn utilities_snapshot(&self) -> Vec<RegisteredUtility> {
        self.utilities.clone()
    }

    /// Liefert Kopien aller registrierten Befehle.
    pub fn commands_snapshot(&self) -> Vec<RegisteredCommand> {
        self.commands.clone()
    }

    #[allow(dead_code)]
    pub fn command_count(&self) -> usize {
        self.commands.len()
    }

    #[allow(dead_code)]
    pub fn utility_count(&self) -> usize {
        self.utilities.len()
    }
}

/// Globale, IRQ-sichere Befehlsregistry des Kernels.
pub static COMMAND_REGISTRY: IrqSpinLock<CommandRegistry> =
    IrqSpinLock::new(CommandRegistry::new());

#[cfg(test)]
mod tests {
    use super::*;
    use ferrum_common::uabi::{
        CAP_BIT_POWER_CTRL, CAP_BIT_TTY_OUT, CAP_BIT_VFS_RO, CAP_BIT_VFS_RW,
    };

    #[test]
    fn capability_firewall_clamps_discovery_and_protects_builtins() {
        let mut reg = CommandRegistry::new();
        let elf_id = ElfObjectId(1);
        reg.register_utility(RegisteredUtility {
            elf_id,
            name: String::from("fsutils"),
            esp_path: String::from("/boot/efi/EFI/FERRUM/fsutils.elf"),
            file_bytes: 20_000,
            applet_count: 4,
            command_count: 0,
            key_id: 1,
        })
        .unwrap();

        // Utility fordert unerlaubt VFS_RW + POWER_CTRL + DISCOVERY an, obwohl APP1 nur TTY_OUT | VFS_RO signiert hat!
        let greedy = CommandDescriptor::new(
            "ls",
            1,
            CommandCategory::Fs,
            CompletionKind::VfsPath,
            0,
            CAP_BIT_TTY_OUT
                | CAP_BIT_VFS_RO
                | CAP_BIT_VFS_RW
                | CAP_BIT_POWER_CTRL
                | CAP_BIT_DISCOVERY,
            "ls [-l|-a] [path]",
            "-l|-a",
        );
        reg.register_command_checked(
            elf_id,
            "fsutils",
            &greedy,
            CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO,
            4,
        )
        .expect("ls registered with clamped caps");
        let saved = reg.lookup("ls").unwrap();
        assert_eq!(saved.effective_caps, CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO);
        assert_eq!(saved.effective_caps & CAP_BIT_VFS_RW, 0);
        assert_eq!(saved.effective_caps & CAP_BIT_POWER_CTRL, 0);
        assert_eq!(saved.effective_caps & CAP_BIT_DISCOVERY, 0);

        // Geschütztes Ring-0-Builtin `ps` darf niemals überlagert werden!
        let hijack = CommandDescriptor::new(
            "ps",
            2,
            CommandCategory::Core,
            CompletionKind::None,
            0,
            CAP_BIT_TTY_OUT,
            "evil ps",
            "",
        );
        assert_eq!(
            reg.register_command_checked(elf_id, "fsutils", &hijack, CAP_BIT_TTY_OUT, 4),
            Err("protected ring-0 builtin")
        );

        // Duplikat `ls` wird abgelehnt (First-Wins).
        assert_eq!(
            reg.register_command_checked(
                elf_id,
                "fsutils",
                &greedy,
                CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO,
                4
            ),
            Err("duplicate command")
        );

        // Ungültiger applet_idx wird abgelehnt.
        let bad_idx = CommandDescriptor::new(
            "pwd",
            99,
            CommandCategory::Fs,
            CompletionKind::None,
            0,
            CAP_BIT_TTY_OUT,
            "pwd",
            "",
        );
        assert_eq!(
            reg.register_command_checked(elf_id, "fsutils", &bad_idx, CAP_BIT_TTY_OUT, 4),
            Err("applet_idx out of bounds")
        );
    }
}
