//! Kontextsensitive `Tab`-Completion & Live-Syntax-Prüfung (`[UX-01]`).
//!
//! - Im ersten Token: Abgleich gegen die statische `KNOWN_COMMANDS`-Tabelle (`0` I/O beim Tippen!).
//! - Bei Storage-/Mount-Befehlen: Ergänzung registrierter Disk-/Partitionsnamen (`usb0p1`, `sata1p3`, …).
//! - Bei Dateisystem-Befehlen: Ergänzung echter `VfsState`-Pfade (`/boot/efi/...`, Longest-Common-Prefix,
//!   automatisches `/`-Suffix hinter Verzeichnissen).

use alloc::string::String;
use alloc::vec::Vec;

/// Alle gültigen Shell-Basisbefehle (genutzt für Live-Syntax-Färbung & `Tab`-Completion).
pub const KNOWN_COMMANDS: &[&str] = &[
    "acpi",
    "audio",
    "battery",
    "blk",
    "bootchart",
    "capls",
    "cat",
    "cd",
    "clear",
    "clock",
    "cp",
    "cpuid",
    "date",
    "df",
    "disks",
    "dmesg",
    "elfinfo",
    "fps",
    "gpt",
    "gpu",
    "grep",
    "head",
    "heap",
    "help",
    "history",
    "hud",
    "idt",
    "ipcbench",
    "ipctrace",
    "irq",
    "kbd",
    "light",
    "ls",
    "lsblk",
    "lspci",
    "lsusb",
    "mem",
    "mkdir",
    "mount",
    "msr",
    "mv",
    "nvram",
    "pci",
    "poweroff",
    "ps",
    "ptwalk",
    "pwd",
    "reboot",
    "rm",
    "rmdir",
    "run",
    "sched",
    "shutdown",
    "smc",
    "stat",
    "sys",
    "tail",
    "tasks",
    "timer",
    "touch",
    "trap",
    "tty",
    "tz",
    "umount",
    "uptime",
    "usb",
    "utils",
    "version",
    "watch",
    "wc",
    "write",
    "xxd",
];

/// Prüft rein im RAM (`0` Disk-I/O), ob das erste Befehlswort ein bekannter Ring-0- oder
/// per `__discover` registrierter Ring-3-Befehl ist.
pub fn is_known_command(word: &str) -> bool {
    if word.is_empty() {
        return false;
    }
    if crate::shell::registry::COMMAND_REGISTRY
        .lock()
        .has_command(word)
    {
        return true;
    }
    KNOWN_COMMANDS.binary_search(&word).is_ok()
}

/// Berechnet das längste gemeinsame Präfix mehrerer Kandidaten (case-preserving).
pub fn longest_common_prefix(items: &[String]) -> String {
    let Some(first) = items.first() else {
        return String::new();
    };
    let mut prefix = first.clone();
    for item in &items[1..] {
        let mut match_bytes = 0usize;
        for (a, b) in prefix.chars().zip(item.chars()) {
            if a.eq_ignore_ascii_case(&b) {
                match_bytes += a.len_utf8();
            } else {
                break;
            }
        }
        prefix.truncate(match_bytes);
        if prefix.is_empty() {
            break;
        }
    }
    prefix
}

/// Ergebnis eines `Tab`-Vervollständigungsversuchs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum CompletionOutcome {
    None,
    /// Eindeutiger oder gemeinsamer Präfix-Ersatz für `[start_byte..end_byte]`.
    Replace {
        start_byte: usize,
        end_byte: usize,
        replacement: String,
    },
    /// Mehrere passende Kandidaten zur kompakten Anzeige im Konsolenband.
    Choices(Vec<String>),
}

/// Ermittelt die Grenzen `[start..end)` des Tokens an `cursor_byte` sowie das erste Token.
pub fn token_at_cursor(line: &str, cursor_byte: usize) -> (usize, usize, bool) {
    let cur = cursor_byte.min(line.len());
    let mut start = cur;
    while start > 0 {
        let prev = line[..start]
            .char_indices()
            .next_back()
            .map_or(0, |(i, _)| i);
        if line[prev..start].starts_with(char::is_whitespace) {
            break;
        }
        start = prev;
    }
    let is_first = line[..start].trim().is_empty();
    (start, cur, is_first)
}

/// Vervollständigt Befehle rein im RAM (Ring-0-Builtins + dynamisch per `__discover`
/// registrierte Ring-3-Utilities).
pub fn complete_command_word(
    prefix: &str,
    start_byte: usize,
    end_byte: usize,
) -> CompletionOutcome {
    let mut matches: Vec<String> = KNOWN_COMMANDS
        .iter()
        .filter(|c| c.starts_with(prefix))
        .map(|c| String::from(*c))
        .collect();
    crate::shell::registry::COMMAND_REGISTRY
        .lock()
        .collect_matching_names(prefix, &mut matches);
    matches.sort_unstable();
    matches.dedup();
    finalize_matches(matches, prefix, start_byte, end_byte, true)
}

/// Formatiert `matches` zu `Replace` (inkl. Trailing Space bei eindeutigem Befehl) oder `Choices`.
pub fn finalize_matches(
    matches: Vec<String>,
    typed_prefix: &str,
    start_byte: usize,
    end_byte: usize,
    append_space_on_unique: bool,
) -> CompletionOutcome {
    match matches.len() {
        0 => CompletionOutcome::None,
        1 => {
            let mut rep = matches[0].clone();
            if append_space_on_unique && !rep.ends_with('/') {
                rep.push(' ');
            }
            CompletionOutcome::Replace {
                start_byte,
                end_byte,
                replacement: rep,
            }
        }
        _ => {
            let lcp = longest_common_prefix(&matches);
            if lcp.len() > typed_prefix.len() {
                CompletionOutcome::Replace {
                    start_byte,
                    end_byte,
                    replacement: lcp,
                }
            } else {
                CompletionOutcome::Choices(matches)
            }
        }
    }
}

/// Führt eine vollständige kontextsensitive `Tab`-Completion (Befehle, Devices, `Vfs`-Pfade) aus.
#[cfg(any(
    feature = "target-a1181",
    feature = "target-a1278",
    feature = "target-a1425",
    feature = "target-a1502"
))]
pub fn complete_line(
    line: &str,
    cursor_byte: usize,
    vfs: &mut crate::fs::VfsState,
    storage: &mut crate::drivers::storage::BlockSubsystem,
    usb: &mut crate::drivers::usb::UsbSubsystem,
    plat: &mut dyn ferrum_common::HalPlatform,
) -> CompletionOutcome {
    let (start_byte, end_byte, is_first) = token_at_cursor(line, cursor_byte);
    let token = &line[start_byte..end_byte];
    if is_first {
        return complete_command_word(token, start_byte, end_byte);
    }

    let first_cmd = line.split_whitespace().next().unwrap_or("");
    if first_cmd == "run" {
        let mut candidates: Vec<String> = crate::shell::registry::COMMAND_REGISTRY
            .lock()
            .utilities_snapshot()
            .into_iter()
            .map(|u| u.name)
            .collect();
        for legacy in ["date", "faulttest", "mem"] {
            if !candidates.iter().any(|c| c == legacy) {
                candidates.push(String::from(legacy));
            }
        }
        candidates.sort_unstable();
        let matches: Vec<String> = candidates
            .into_iter()
            .filter(|a| a.starts_with(token))
            .collect();
        return finalize_matches(matches, token, start_byte, end_byte, true);
    }
    if first_cmd == "ipctrace" {
        let opts = ["clear", "off", "on"];
        let matches: Vec<String> = opts
            .iter()
            .filter(|o| o.starts_with(token))
            .map(|o| String::from(*o))
            .collect();
        return finalize_matches(matches, token, start_byte, end_byte, true);
    }

    // Dynamische Subcommand-/Device-/Pfad-Hints aus `COMMAND_REGISTRY` (per `__discover` gemeldet).
    let reg_hint = crate::shell::registry::COMMAND_REGISTRY
        .lock()
        .lookup(first_cmd);
    if let Some(ref reg_cmd) = reg_hint {
        if reg_cmd.completion_kind == ferrum_common::uabi::CompletionKind::Subcommands
            && !reg_cmd.subcommands.is_empty()
        {
            let matches: Vec<String> = reg_cmd
                .subcommands
                .split('|')
                .filter(|s| !s.is_empty() && s.starts_with(token))
                .map(String::from)
                .collect();
            if !matches.is_empty() {
                return finalize_matches(matches, token, start_byte, end_byte, true);
            }
        }
    }

    let wants_dev = matches!(first_cmd, "gpt" | "blk" | "mount")
        || reg_hint
            .as_ref()
            .is_some_and(|c| c.completion_kind == ferrum_common::uabi::CompletionKind::BlockDevice);
    let wants_path = matches!(
        first_cmd,
        "cd" | "ls"
            | "cat"
            | "cp"
            | "mv"
            | "stat"
            | "mkdir"
            | "touch"
            | "write"
            | "rm"
            | "rmdir"
            | "umount"
            | "xxd"
            | "elfinfo"
    ) || reg_hint
        .as_ref()
        .is_some_and(|c| c.completion_kind == ferrum_common::uabi::CompletionKind::VfsPath);

    if wants_dev && !(first_cmd == "mount" && token.starts_with('/')) {
        let mut names = Vec::new();
        crate::drivers::storage::collect_device_names(storage, &mut names);
        let matches: Vec<String> = names.into_iter().filter(|n| n.starts_with(token)).collect();
        return finalize_matches(matches, token, start_byte, end_byte, true);
    }

    if !wants_path && !token.starts_with('/') {
        return CompletionOutcome::None;
    }

    let (dir_prefix, name_prefix) = match token.rfind('/') {
        Some(pos) => (&token[..pos + 1], &token[pos + 1..]),
        None => ("", token),
    };
    let search_dir = if dir_prefix.is_empty() {
        String::from(vfs.cwd())
    } else {
        vfs.resolve(dir_prefix)
    };

    let mut entries = Vec::new();
    if vfs
        .read_dir(&search_dir, storage, usb, plat, &mut entries)
        .is_err()
    {
        return CompletionOutcome::None;
    }
    let name_low = name_prefix.to_ascii_lowercase();
    let mut matches: Vec<String> = entries
        .into_iter()
        .filter(|e| e.name_str().to_ascii_lowercase().starts_with(&name_low))
        .map(|e| {
            let ename = e.name_str();
            let mut full = String::with_capacity(dir_prefix.len() + ename.len() + 1);
            full.push_str(dir_prefix);
            full.push_str(ename);
            if e.kind == ferrum_common::uabi_wire::VFS_KIND_DIR {
                full.push('/');
            }
            full
        })
        .collect();
    matches.sort_unstable();
    finalize_matches(matches, token, start_byte, end_byte, false)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn completes_commands_and_computes_lcp() {
        assert!(is_known_command("cat"));
        assert!(is_known_command("lsblk"));
        assert!(!is_known_command("notacmd"));
        assert_eq!(
            complete_command_word("ver", 0, 3),
            CompletionOutcome::Replace {
                start_byte: 0,
                end_byte: 3,
                replacement: String::from("version "),
            }
        );

        assert_eq!(
            complete_command_word("ca", 0, 2),
            CompletionOutcome::Choices(alloc::vec![String::from("capls"), String::from("cat")])
        );
        assert_eq!(
            complete_command_word("cat", 0, 3),
            CompletionOutcome::Replace {
                start_byte: 0,
                end_byte: 3,
                replacement: String::from("cat "),
            }
        );
        let logs = alloc::vec![
            String::from("A1278-20261227-114822-boot.log"),
            String::from("A1278-20261227-120000-boot.log"),
        ];
        assert_eq!(longest_common_prefix(&logs), "A1278-20261227-1");
        assert_eq!(
            finalize_matches(logs, "A1278-", 0, 6, false),
            CompletionOutcome::Replace {
                start_byte: 0,
                end_byte: 6,
                replacement: String::from("A1278-20261227-1"),
            }
        );
        let dirs = alloc::vec![String::from("/boot/efi/")];
        assert_eq!(
            finalize_matches(dirs, "/boot/ef", 0, 8, false),
            CompletionOutcome::Replace {
                start_byte: 0,
                end_byte: 8,
                replacement: String::from("/boot/efi/"),
            }
        );
    }

    #[test]
    fn slash_exit_is_removed_and_version_is_completed() {
        assert!(!is_known_command("/exit"));
        assert!(is_known_command("version"));
        assert!(is_known_command("watch"));
        assert_eq!(
            complete_command_word("ver", 0, 3),
            CompletionOutcome::Replace {
                start_byte: 0,
                end_byte: 3,
                replacement: String::from("version "),
            }
        );
    }
}
