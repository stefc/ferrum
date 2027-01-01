//! Cleanroom-Implementierung von `uname` (`[UX-09]` `#11`, `MIT OR Apache-2.0`).
//!
//! Unterstützt `-s`, `-r`, `-v`, `-m`, `-p`, `-i`, `-o`, `-a` (einzeilig) und `-A`/`--all-labeled`
//! (mehrzeilig beschriftet) in kanonischer POSIX-Feldreihenfolge.
//! Gibt im GOP-Terminal `ϜerrumΩΣ` aus und bietet `transliterate_com1_ascii` für die
//! allokationsfreie ASCII-Spiegelung (`ϜerrumΩΣ` -> `FerrumOS`) auf `COM1`.

#![forbid(unsafe_code)]
#![allow(dead_code)]

use alloc::string::String;
use core::fmt::Write;

/// System-Metadaten für `uname`.
#[derive(Clone, Copy, Debug)]
pub struct UnameInfo<'a> {
    /// Kernel-Name (`-s`), im GOP-Terminal `ϜerrumΩΣ`.
    pub sysname: &'a str,
    /// Kernel-Release (`-r`, z. B. `0.13.0+abc1234`).
    pub release: &'a str,
    /// Kernel-Version / Build-Profil (`-v`, z. B. `kernel.a1278 (Ivy AVX 1.0)`).
    pub version: &'a str,
    /// Maschinen-Architektur (`-m`, `x86_64`).
    pub machine: &'a str,
    /// Prozessor-Architektur (`-p`, `x86_64`).
    pub processor: &'a str,
    /// Hardware-Plattform / MacBook-Modell (`-i`, z. B. `MacBookPro9,2 (a1278)`).
    pub hardware_platform: &'a str,
    /// Betriebssystem-Name (`-o`, `ϜerrumΩΣ`).
    pub operating_system: &'a str,
}

/// Bitmaske für `uname`-Feldoptionen.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct UnameFlags {
    pub sysname: bool,
    pub release: bool,
    pub version: bool,
    pub machine: bool,
    pub processor: bool,
    pub hardware_platform: bool,
    pub operating_system: bool,
    pub labeled: bool,
}

impl UnameFlags {
    pub const fn all_inline() -> Self {
        Self {
            sysname: true,
            release: true,
            version: true,
            machine: true,
            processor: true,
            hardware_platform: true,
            operating_system: true,
            labeled: false,
        }
    }

    pub const fn all_labeled() -> Self {
        Self {
            labeled: true,
            ..Self::all_inline()
        }
    }

    pub const fn any_selected(self) -> bool {
        self.sysname
            || self.release
            || self.version
            || self.machine
            || self.processor
            || self.hardware_platform
            || self.operating_system
    }
}

/// Parst `uname`-CLI-Argumente (`-s`, `-r`, `-v`, `-m`, `-p`, `-i`, `-o`, `-a`, `-A`, `--all-labeled`).
pub fn parse_uname_args(args: &str) -> Result<UnameFlags, &'static str> {
    let mut f = UnameFlags::default();
    for tok in args.split_ascii_whitespace() {
        match tok {
            "--all" => f = UnameFlags::all_inline(),
            "--all-labeled" => f = UnameFlags::all_labeled(),
            "--kernel-name" => f.sysname = true,
            "--kernel-release" => f.release = true,
            "--kernel-version" => f.version = true,
            "--machine" => f.machine = true,
            "--processor" => f.processor = true,
            "--hardware-platform" => f.hardware_platform = true,
            "--operating-system" => f.operating_system = true,
            s if s.starts_with('-') && s.len() > 1 && !s.starts_with("--") => {
                for ch in s[1..].chars() {
                    match ch {
                        's' => f.sysname = true,
                        'r' => f.release = true,
                        'v' => f.version = true,
                        'm' => f.machine = true,
                        'p' => f.processor = true,
                        'i' => f.hardware_platform = true,
                        'o' => f.operating_system = true,
                        'a' => f = UnameFlags::all_inline(),
                        'A' => f = UnameFlags::all_labeled(),
                        _ => return Err("uname: unknown option"),
                    }
                }
            }
            _ => return Err("uname: unexpected operand"),
        }
    }
    if !f.any_selected() {
        f.sysname = true;
    }
    Ok(f)
}

/// Formatiert die `uname`-Ausgabe in kanonischer Feldreihenfolge (`-s -r -v -m -p -i -o`).
pub fn format_uname(info: &UnameInfo<'_>, flags: UnameFlags, out: &mut String) {
    if flags.labeled {
        let _ = writeln!(out, "System    : {}", info.sysname);
        let _ = writeln!(out, "Release   : {}", info.release);
        let _ = writeln!(out, "Version   : {}", info.version);
        let _ = writeln!(out, "Machine   : {}", info.machine);
        let _ = writeln!(out, "Processor : {}", info.processor);
        let _ = writeln!(out, "Platform  : {}", info.hardware_platform);
        let _ = writeln!(out, "OS        : {}", info.operating_system);
        return;
    }
    let fields = [
        (flags.sysname, info.sysname),
        (flags.release, info.release),
        (flags.version, info.version),
        (flags.machine, info.machine),
        (flags.processor, info.processor),
        (flags.hardware_platform, info.hardware_platform),
        (flags.operating_system, info.operating_system),
    ];
    let mut first = true;
    for (enabled, val) in fields {
        if !enabled {
            continue;
        }
        if !first {
            out.push(' ');
        }
        out.push_str(val);
        first = false;
    }
    out.push('\n');
}

/// Allokationsfreie Transliteration von `ϜerrumΩΣ` nach ASCII `FerrumOS` für `COM1`-Logs (`AGENTS.md`).
pub fn transliterate_com1_ascii<F: FnMut(u8)>(text: &str, mut emit_byte: F) {
    let mut rest = text;
    while !rest.is_empty() {
        if let Some(after) = rest.strip_prefix("ϜerrumΩΣ") {
            for &b in b"FerrumOS" {
                emit_byte(b);
            }
            rest = after;
            continue;
        }
        let ch = rest.chars().next().unwrap();
        let len = ch.len_utf8();
        match ch {
            'Ϝ' => emit_byte(b'F'),
            'Ω' => emit_byte(b'O'),
            'Σ' => emit_byte(b'S'),
            'µ' => emit_byte(b'u'),
            c if c.is_ascii() => emit_byte(c as u8),
            _ => emit_byte(b'?'),
        }
        rest = &rest[len..];
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use alloc::vec::Vec;

    #[test]
    fn canonical_field_order_labeled_mode_and_com1_ascii_transliteration() {
        let info = UnameInfo {
            sysname: "ϜerrumΩΣ",
            release: "0.13.0+abc1234",
            version: "kernel.a1278",
            machine: "x86_64",
            processor: "x86_64",
            hardware_platform: "MacBookPro9,2",
            operating_system: "ϜerrumΩΣ",
        };

        // Default = -s
        let mut s_def = String::new();
        format_uname(&info, parse_uname_args("").unwrap(), &mut s_def);
        assert_eq!(s_def, "ϜerrumΩΣ\n");

        // Kanonische Reihenfolge -a
        let mut s_all = String::new();
        format_uname(&info, parse_uname_args("-a").unwrap(), &mut s_all);
        assert_eq!(
            s_all,
            "ϜerrumΩΣ 0.13.0+abc1234 kernel.a1278 x86_64 x86_64 MacBookPro9,2 ϜerrumΩΣ\n"
        );

        // Kombinierte Flags (-ms -> immer noch -s vor -m in kanonischer Reihenfolge!)
        let mut s_ms = String::new();
        format_uname(&info, parse_uname_args("-ms").unwrap(), &mut s_ms);
        assert_eq!(s_ms, "ϜerrumΩΣ x86_64\n");

        // Mehrzeilig beschriftet (-A / --all-labeled)
        let mut s_lbl = String::new();
        format_uname(&info, parse_uname_args("-A").unwrap(), &mut s_lbl);
        assert!(s_lbl.contains("System    : ϜerrumΩΣ"));
        assert!(s_lbl.contains("Platform  : MacBookPro9,2"));

        // COM1-ASCII-Transliteration (0 Allokationen)
        let mut com1 = Vec::new();
        transliterate_com1_ascii(&s_all, |b| com1.push(b));
        assert_eq!(
            core::str::from_utf8(&com1).unwrap(),
            "FerrumOS 0.13.0+abc1234 kernel.a1278 x86_64 x86_64 MacBookPro9,2 FerrumOS\n"
        );
        let mut micro = Vec::new();
        transliterate_com1_ascii("42 µs", |b| micro.push(b));
        assert_eq!(core::str::from_utf8(&micro).unwrap(), "42 us");
    }
}
