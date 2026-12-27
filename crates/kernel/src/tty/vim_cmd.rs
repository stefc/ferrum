//! Vim-ähnlicher `Esc` + `:`-Befehlsmodus für das 8-Wege-TTY-Workspace.
//!
//! Zustandsautomat:
//! - `Prompt` -> `Esc` -> `Normal`
//! - `Normal` -> `:` -> `Command(String)` | `i`/`a`/`Enter`/`Esc` -> `Prompt`
//! - `Command` -> `Enter` (Befehl ausführen) | `Esc` / Backspace bei leerem Puffer / `Ctrl+C` -> `Prompt`
//!
//! Über `COM1` springt `\x1b:` direkt nach `Command`, ohne CSI-Pfeiltasten (`\x1b[A`) zu stören.

use alloc::string::String;

use crate::input::DecodedKey;
use crate::tty::manager::CompassDir;

/// Maximale Länge einer `:`-Befehlszeile.
const MAX_CMD_LEN: usize = 64;

/// Aktiver Eingabemodus für das Fenster- & Session-Management.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub enum WindowCmdMode {
    #[default]
    Prompt,
    Normal,
    Command(String),
}

/// Geparster `:`-Befehl aus dem Vim-Befehlsmodus.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum VimCmd {
    Quit,
    ToggleFullscreen,
    Compass(CompassDir),
    Hide,
    ListSessions,
    Clear,
    Reboot,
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
    /// Ein vollständiger `:`-Befehl wurde bestätigt; Modus steht wieder auf `Prompt`.
    Execute(VimCmd),
}

/// Parst einen `:`-Befehl inkl. aller Kurzbefehle/Aliase (führendes `:` optional).
pub fn parse_vim_command(raw: &str) -> VimCmd {
    let trimmed = raw.trim().strip_prefix(':').unwrap_or(raw.trim()).trim();
    if trimmed.is_empty() {
        return VimCmd::Noop;
    }
    match trimmed {
        "quit" | "q" => VimCmd::Quit,
        "fullscreen" | "fs" | "full" => VimCmd::ToggleFullscreen,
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
        other => VimCmd::Unknown(String::from(other)),
    }
}

/// Verarbeitet eine dekodierte USB-HID-Taste im aktuellen [`WindowCmdMode`].
pub fn apply_key_to_vim_mode(mode: &mut WindowCmdMode, key: DecodedKey) -> VimKeyOutcome {
    match mode {
        WindowCmdMode::Prompt => {
            if key == DecodedKey::Escape {
                *mode = WindowCmdMode::Normal;
                VimKeyOutcome::ModeChanged
            } else {
                VimKeyOutcome::Passthrough
            }
        }
        WindowCmdMode::Normal => match key {
            DecodedKey::Unicode(':') => {
                *mode = WindowCmdMode::Command(String::new());
                VimKeyOutcome::ModeChanged
            }
            DecodedKey::Unicode('i' | 'a') | DecodedKey::Enter | DecodedKey::Escape => {
                *mode = WindowCmdMode::Prompt;
                VimKeyOutcome::ModeChanged
            }
            _ => VimKeyOutcome::Consumed,
        },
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
        // Prompt -> Normal
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Escape),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(mode, WindowCmdMode::Normal);
        // Im Normal-Modus werden reguläre Buchstaben geschluckt.
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode('x')),
            VimKeyOutcome::Consumed
        );
        // `i` -> zurück in Prompt
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode('i')),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(mode, WindowCmdMode::Prompt);

        // Prompt -> Normal -> Command -> `:nw` + Enter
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

        // Backspace im leeren Command-Puffer bricht sauber ab.
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Escape);
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode(':'));
        assert_eq!(
            apply_key_to_vim_mode(&mut mode, DecodedKey::Backspace),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(mode, WindowCmdMode::Prompt);

        // Esc / Ctrl+C brechen Command-Eingabe ab.
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Escape);
        let _ = apply_key_to_vim_mode(&mut mode, DecodedKey::Unicode(':'));
        let _ = apply_byte_to_vim_mode(&mut mode, b'q');
        assert_eq!(
            apply_byte_to_vim_mode(&mut mode, 0x1B),
            VimKeyOutcome::ModeChanged
        );
        assert_eq!(mode, WindowCmdMode::Prompt);

        // COM1-Bytefolge nach `\x1b:` direkt ausführen.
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
}
