//! Vim-ähnlicher `Esc`-Normal- & `:`-Befehlsmodus mit Scrollback-Suche (`/pattern`,
//! `n`/`N`), Navigation (`j`/`k`, `Ctrl+U`/`Ctrl+D`, `gg`/`G`), Cross-Session-Yank
//! (`yy` / `:yank` / `p`) sowie `:vsplit`/`:vclose` (`[UX-05]`, `[UX-08]`).

use alloc::string::String;

use crate::input::DecodedKey;
use crate::tty::manager::CompassDir;

/// Maximale Länge einer `:`-Befehls- oder `/`-Suchzeile.
const MAX_CMD_LEN: usize = 64;

/// Aktiver Eingabemodus für das Fenster- & Session-Management.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WindowCmdMode {
    #[default]
    Prompt,
    Normal {
        pending_g: bool,
        pending_y: bool,
    },
    Command(String),
    Search(String),
}

/// Geparster `:`-Befehl aus dem Vim-Befehlsmodus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VimCmd {
    Quit,
    ToggleFullscreen,
    Compass(CompassDir),
    VSplit(CompassDir),
    VClose,
    YankOut,
    Search(String),
    Hide,
    ListSessions,
    Clear,
    Reboot,
    SetHexMode(bool),
    Noop,
    Unknown(String),
}

/// Ergebnis der Verarbeitung einer Taste oder eines seriellen Bytes im Vim-Modus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VimKeyOutcome {
    /// Nicht konsumiert (normal an die `LineDiscipline` durchreichen).
    Passthrough,
    /// Taste wurde im `Normal`- oder `Command`-Modus geschluckt.
    Consumed,
    /// Modus oder Befehlszeile wurden geändert (Neuzeichnen nötig).
    ModeChanged,
    /// Ein vollständiger `:`-Befehl oder `/`-Suchausdruck wurde bestätigt.
    Execute(VimCmd),
    /// Relatives Scrollen im Scrollback (`+1` = älter/hoch, `-1` = neuer/runter).
    ScrollLines(i32),
    /// Halbe Seite nach oben (`true`) oder unten (`false`).
    ScrollHalfPage(bool),
    /// `gg` – zur ältesten Scrollback-Zeile.
    ScrollTop,
    /// `G` – zurück zum Live-Prompt.
    ScrollBottom,
    /// `n` (`true`) / `N` (`false`) – nächster/vorheriger Suchtreffer.
    SearchNext(bool),
    /// `yy` – letzte Ausgabezeile ins Cross-Session-Yank-Register kopieren.
    YankLine,
    /// `p` – Cross-Session-Yank-Register in den aktiven Prompt einfügen.
    PasteYank,
}

fn parse_dir_token(tok: &str) -> Option<CompassDir> {
    match tok {
        "north" | "n" => Some(CompassDir::North),
        "northeast" | "ne" => Some(CompassDir::NorthEast),
        "east" | "e" => Some(CompassDir::East),
        "southeast" | "se" => Some(CompassDir::SouthEast),
        "south" | "s" => Some(CompassDir::South),
        "southwest" | "sw" => Some(CompassDir::SouthWest),
        "west" | "w" => Some(CompassDir::West),
        "northwest" | "nw" => Some(CompassDir::NorthWest),
        _ => None,
    }
}

/// Smartcase-Prüfung: Großbuchstabe im Muster → case-sensitive, sonst case-insensitive.
pub fn smartcase_contains(haystack: &str, pattern: &str) -> bool {
    if pattern.is_empty() {
        return false;
    }
    let case_sensitive = pattern.chars().any(|c| c.is_uppercase());
    if case_sensitive {
        haystack.contains(pattern)
    } else {
        let pat_low: String = pattern.chars().flat_map(char::to_lowercase).collect();
        let hay_low: String = haystack.chars().flat_map(char::to_lowercase).collect();
        hay_low.contains(pat_low.as_str())
    }
}

/// Parst einen `:`-Befehl inkl. aller Kurzbefehle/Aliase (führendes `:` optional).
pub fn parse_vim_command(raw: &str) -> VimCmd {
    let trimmed = raw.trim().strip_prefix(':').unwrap_or(raw.trim()).trim();
    if trimmed.is_empty() {
        return VimCmd::Noop;
    }
    if let Some(arg) = trimmed
        .strip_prefix("vsplit ")
        .or_else(|| trimmed.strip_prefix("vs "))
    {
        if let Some(dir) = parse_dir_token(arg.trim()) {
            return VimCmd::VSplit(dir);
        }
        return VimCmd::Unknown(String::from(trimmed));
    }
    match trimmed {
        "quit" | "q" => VimCmd::Quit,
        "fullscreen" | "fs" | "full" => VimCmd::ToggleFullscreen,
        "vclose" | "only" => VimCmd::VClose,
        "yank" | "yank out" => VimCmd::YankOut,
        "north" | "n" => VimCmd::Compass(CompassDir::North),
        "northeast" | "ne" => VimCmd::Compass(CompassDir::NorthEast),
        "east" | "e" => VimCmd::Compass(CompassDir::East),
        "southeast" | "se" => VimCmd::Compass(CompassDir::SouthEast),
        "south" | "s" => VimCmd::Compass(CompassDir::South),
        "southwest" | "sw" => VimCmd::Compass(CompassDir::SouthWest),
        "west" | "w" => VimCmd::Compass(CompassDir::West),
        "northwest" | "nw" => VimCmd::Compass(CompassDir::NorthWest),
        "hide" | "close" => VimCmd::Hide,
        "sessions" | "ls" => VimCmd::ListSessions,
        "clear" => VimCmd::Clear,
        "reboot" => VimCmd::Reboot,
        "hex" => VimCmd::SetHexMode(true),
        "rect" => VimCmd::SetHexMode(false),
        other => VimCmd::Unknown(String::from(other)),
    }
}

/// Verarbeitet eine dekodierte USB-HID-Taste im aktuellen [`WindowCmdMode`].
pub fn apply_key_to_vim_mode(mode: &mut WindowCmdMode, key: DecodedKey) -> VimKeyOutcome {
    match mode {
        WindowCmdMode::Prompt => {
            if key == DecodedKey::Escape {
                *mode = WindowCmdMode::Normal {
                    pending_g: false,
                    pending_y: false,
                };
                VimKeyOutcome::ModeChanged
            } else {
                VimKeyOutcome::Passthrough
            }
        }
        WindowCmdMode::Normal {
            pending_g,
            pending_y,
        } => {
            let was_g = *pending_g;
            let was_y = *pending_y;
            *pending_g = false;
            *pending_y = false;
            match key {
                DecodedKey::Unicode(':') => {
                    *mode = WindowCmdMode::Command(String::new());
                    VimKeyOutcome::ModeChanged
                }
                DecodedKey::Unicode('/') => {
                    *mode = WindowCmdMode::Search(String::new());
                    VimKeyOutcome::ModeChanged
                }
                DecodedKey::Unicode('i' | 'a') | DecodedKey::Enter | DecodedKey::Escape => {
                    *mode = WindowCmdMode::Prompt;
                    VimKeyOutcome::ModeChanged
                }
                DecodedKey::Unicode('j') => VimKeyOutcome::ScrollLines(-1),
                DecodedKey::Unicode('k') => VimKeyOutcome::ScrollLines(1),
                DecodedKey::Control(0x15) => VimKeyOutcome::ScrollHalfPage(true),
                DecodedKey::Control(0x04) => VimKeyOutcome::ScrollHalfPage(false),
                DecodedKey::Unicode('g') => {
                    if was_g {
                        VimKeyOutcome::ScrollTop
                    } else {
                        *pending_g = true;
                        VimKeyOutcome::Consumed
                    }
                }
                DecodedKey::Unicode('G') => VimKeyOutcome::ScrollBottom,
                DecodedKey::Unicode('n') => VimKeyOutcome::SearchNext(true),
                DecodedKey::Unicode('N') => VimKeyOutcome::SearchNext(false),
                DecodedKey::Unicode('y') => {
                    if was_y {
                        VimKeyOutcome::YankLine
                    } else {
                        *pending_y = true;
                        VimKeyOutcome::Consumed
                    }
                }
                DecodedKey::Unicode('p') => {
                    *mode = WindowCmdMode::Prompt;
                    VimKeyOutcome::PasteYank
                }
                _ => VimKeyOutcome::Consumed,
            }
        }
        WindowCmdMode::Command(buf) => match key {
            DecodedKey::Escape | DecodedKey::Control(0x03) => {
                *mode = WindowCmdMode::Prompt;
                VimKeyOutcome::ModeChanged
            }
            DecodedKey::Enter => {
                let cmd = parse_vim_command(buf.as_str());
                *mode = WindowCmdMode::Prompt;
                VimKeyOutcome::Execute(cmd)
            }
            DecodedKey::Backspace => {
                if buf.is_empty() {
                    *mode = WindowCmdMode::Prompt;
                } else {
                    buf.pop();
                }
                VimKeyOutcome::ModeChanged
            }
            DecodedKey::Unicode(ch) => {
                if buf.len() + ch.len_utf8() <= MAX_CMD_LEN {
                    buf.push(ch);
                    VimKeyOutcome::ModeChanged
                } else {
                    VimKeyOutcome::Consumed
                }
            }
            _ => VimKeyOutcome::Consumed,
        },
        WindowCmdMode::Search(buf) => match key {
            DecodedKey::Escape | DecodedKey::Control(0x03) => {
                *mode = WindowCmdMode::Normal {
                    pending_g: false,
                    pending_y: false,
                };
                VimKeyOutcome::ModeChanged
            }
            DecodedKey::Enter => {
                let pat = buf.clone();
                *mode = WindowCmdMode::Normal {
                    pending_g: false,
                    pending_y: false,
                };
                VimKeyOutcome::Execute(VimCmd::Search(pat))
            }
            DecodedKey::Backspace => {
                if buf.is_empty() {
                    *mode = WindowCmdMode::Normal {
                        pending_g: false,
                        pending_y: false,
                    };
                } else {
                    buf.pop();
                }
                VimKeyOutcome::ModeChanged
            }
            DecodedKey::Unicode(ch) => {
                if buf.len() + ch.len_utf8() <= MAX_CMD_LEN {
                    buf.push(ch);
                    VimKeyOutcome::ModeChanged
                } else {
                    VimKeyOutcome::Consumed
                }
            }
            _ => VimKeyOutcome::Consumed,
        },
    }
}

/// Verarbeitet ein serielles `COM1`-Byte, solange `mode != Prompt`.
pub fn apply_byte_to_vim_mode(mode: &mut WindowCmdMode, byte: u8) -> VimKeyOutcome {
    if matches!(mode, WindowCmdMode::Prompt) {
        return VimKeyOutcome::Passthrough;
    }
    let key = match byte {
        0x1B => DecodedKey::Escape,
        0x03 => DecodedKey::Control(0x03),
        0x04 => DecodedKey::Control(0x04),
        0x15 => DecodedKey::Control(0x15),
        0x08 | 0x7F => DecodedKey::Backspace,
        b'\r' | b'\n' => DecodedKey::Enter,
        0x20..=0x7E => DecodedKey::Unicode(byte as char),
        _ => return VimKeyOutcome::Consumed,
    };
    apply_key_to_vim_mode(mode, key)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_all_commands_aliases_and_unknown() {
        let cases = [
            ("quit", VimCmd::Quit),
            ("q", VimCmd::Quit),
            (":q", VimCmd::Quit),
            ("fullscreen", VimCmd::ToggleFullscreen),
            ("fs", VimCmd::ToggleFullscreen),
            ("full", VimCmd::ToggleFullscreen),
            ("vsplit e", VimCmd::VSplit(CompassDir::East)),
            ("vs south", VimCmd::VSplit(CompassDir::South)),
            ("vclose", VimCmd::VClose),
            ("only", VimCmd::VClose),
            ("yank", VimCmd::YankOut),
            ("yank out", VimCmd::YankOut),
            ("north", VimCmd::Compass(CompassDir::North)),
            ("n", VimCmd::Compass(CompassDir::North)),
            ("northeast", VimCmd::Compass(CompassDir::NorthEast)),
            ("ne", VimCmd::Compass(CompassDir::NorthEast)),
            ("east", VimCmd::Compass(CompassDir::East)),
            ("e", VimCmd::Compass(CompassDir::East)),
            ("southeast", VimCmd::Compass(CompassDir::SouthEast)),
            ("se", VimCmd::Compass(CompassDir::SouthEast)),
            ("south", VimCmd::Compass(CompassDir::South)),
            ("s", VimCmd::Compass(CompassDir::South)),
            ("southwest", VimCmd::Compass(CompassDir::SouthWest)),
            ("sw", VimCmd::Compass(CompassDir::SouthWest)),
            ("west", VimCmd::Compass(CompassDir::West)),
            ("w", VimCmd::Compass(CompassDir::West)),
            ("northwest", VimCmd::Compass(CompassDir::NorthWest)),
            ("nw", VimCmd::Compass(CompassDir::NorthWest)),
            ("hide", VimCmd::Hide),
            ("close", VimCmd::Hide),
            ("sessions", VimCmd::ListSessions),
            ("ls", VimCmd::ListSessions),
            ("clear", VimCmd::Clear),
            ("reboot", VimCmd::Reboot),
            ("", VimCmd::Noop),
            ("   ", VimCmd::Noop),
            ("bogus", VimCmd::Unknown(String::from("bogus"))),
        ];
        for (input, expected) in cases {
            assert_eq!(parse_vim_command(input), expected, "input={input}");
        }
    }

    #[test]
    fn state_machine_transitions_cancel_and_backspace() {
        let mut mode = WindowCmdMode::Prompt;
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode('x')),
            VimKeyOutcome::Passthrough
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Escape),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(
            mode,
            WindowCmdMode::Normal {
                pending_g: false,
                pending_y: false
            }
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode('x')),
            VimKeyOutcome::Consumed
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode('i')),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(mode, WindowCmdMode::Prompt);

        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Escape);
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode(':'));
        assert_eq!(mode, WindowCmdMode::Command(String::new()));
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode('n'));
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode('w'));
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Enter),
            VimKeyOutcome::Execute(VimCmd::Compass(CompassDir::NorthWest))
        );
        assert_eq!(mode, WindowCmdMode::Prompt);

        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Escape);
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode(':'));
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Backspace),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(mode, WindowCmdMode::Prompt);

        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Escape);
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode(':'));
        let _ = apply_byte_to_vim_mode(&mut mode, b'q');
        assert_eq!(
            apply_byte_to_vim_mode(&mut mode, 0x1B),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(mode, WindowCmdMode::Prompt);

        mode = WindowCmdMode::Command(String::new());
        for b in b"south" {
            assert_eq!(
                apply_byte_to_vim_mode(&mut mode, *b),
                VimKeyOutcome::ModeChanged
            );
        }
        assert_eq!(
            apply_byte_to_vim_mode(&mut mode, b'\r'),
            VimKeyOutcome::Execute(VimCmd::Compass(CompassDir::South))
        );
        assert_eq!(mode, WindowCmdMode::Prompt);
    }

    #[test]
    #[allow(non_snake_case)]
    fn vim_normal_mode_navigates_gg_G_jk_searches_smartcase_and_yanks_across_sessions() {
        let mut mgr = crate::tty::manager::SessionManager::new();
        let (north, _) = mgr.ensure_session(CompassDir::North, "/");
        north.server.push_log_str("boot line 1\n");
        north.server.push_log_str("[USB] xHCI controller ready\n");
        north.server.push_log_str("[USB] XHCI-STRICT uppercase\n");
        mgr.set_active_raw(Some(CompassDir::North));

        // Esc -> Normal -> gg / G / j / k
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Escape),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('g')),
            VimKeyOutcome::Consumed
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('g')),
            VimKeyOutcome::ScrollTop
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('G')),
            VimKeyOutcome::ScrollBottom
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('k')),
            VimKeyOutcome::ScrollLines(1)
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('j')),
            VimKeyOutcome::ScrollLines(-1)
        );

        // `/xhci` + Enter -> Smartcase matcht beide Zeilen; `n` / `N`
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('/')),
            VimKeyOutcome::ModeChanged
        );
        for c in "xhci".chars() {
            let _ = apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode(c));
        }
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Enter),
            VimKeyOutcome::Execute(VimCmd::Search(String::from("xhci")))
        );
        assert!(smartcase_contains("[USB] xHCI controller ready", "xhci"));
        assert!(!smartcase_contains("[USB] xhci lowercase", "XHCI"));
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('n')),
            VimKeyOutcome::SearchNext(true)
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('N')),
            VimKeyOutcome::SearchNext(false)
        );

        // `yy` kopiert letzte Zeile, Wechsel auf East und `p` fügt sie nahtlos ein.
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('y')),
            VimKeyOutcome::Consumed
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('y')),
            VimKeyOutcome::YankLine
        );
        let yanked = mgr
            .get(CompassDir::North)
            .unwrap()
            .server
            .last_non_empty_line()
            .unwrap();
        mgr.set_yank(&yanked);

        let copied = String::from(mgr.yank());
        let (east, _) = mgr.ensure_session(CompassDir::East, "/");
        east.server.ldisc.paste_str(&copied);
        assert_eq!(
            east.server.ldisc.current_line_str(),
            "[USB] XHCI-STRICT uppercase"
        );
        assert_eq!(
            apply_key_to_vim_mode(&mut mgr.vim_mode, DecodedKey::Unicode('p')),
            VimKeyOutcome::PasteYank
        );
    }
}
