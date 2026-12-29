//! Host-getesteter Shell-Befehlsparser (Quotes, Escapes, Variablen, `&&`/`||`/`;`, Pipelines,
//! Redirects) sowie farbiger Forge-Glass-Nerd-Font-Prompt (`PROMPT` + `RPROMPT`).

#![forbid(unsafe_code)]
#![allow(dead_code)]

use alloc::format;
use alloc::string::String;
use alloc::vec::Vec;

/// Verkettungsoperator zwischen zwei Pipelines.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ChainOp {
    /// Unbedingte Sequenz (`;`).
    Seq,
    /// Ausführen nur bei Exit-Code `0` (`&&`).
    And,
    /// Ausführen nur bei Exit-Code `!= 0` (`||`).
    Or,
}

/// Dateiumleitung am Ende einer Pipeline (`>` oder `>>`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Redirect {
    pub path: String,
    pub append: bool,
}

/// Ein einzelner Befehl (Stage) mit aufgelösten Argumenten.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedStage {
    pub argv: Vec<String>,
}

/// Eine Pipeline aus `1..=N` Stages + optionaler Dateiumleitung.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedPipeline {
    pub stages: Vec<ParsedStage>,
    pub redirect: Option<Redirect>,
}

/// Eine vollständige Befehlsliste (`pipeline1 && pipeline2 ; ...`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ParsedCommandList {
    pub first: ParsedPipeline,
    pub rest: Vec<(ChainOp, ParsedPipeline)>,
}

/// Parser-Fehler bei ungültiger Shell-Syntax.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ParseErr {
    EmptyInput,
    UnclosedQuote,
    EmptyPipeStage,
    MissingRedirectTarget,
}

/// Umgebungsvariablen-Kontext für `$?`, `$PWD`, `$MODEL`, `$TERM`, `$LAYOUT`.
pub struct ShellEnvView<'a> {
    pub last_status: i32,
    pub pwd: &'a str,
    pub model: &'a str,
    pub layout: &'a str,
}

impl<'a> ShellEnvView<'a> {
    pub fn expand_var(&self, name: &str) -> String {
        match name {
            "?" => format!("{}", self.last_status),
            "PWD" => String::from(self.pwd),
            "MODEL" => String::from(self.model),
            "TERM" => String::from("feterm"),
            "LAYOUT" => String::from(self.layout),
            _ => String::new(),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
enum Tok {
    Word(String),
    Pipe,
    Semi,
    And,
    Or,
    RedirTrunc,
    RedirAppend,
}

fn tokenize(input: &str, env: &ShellEnvView<'_>) -> Result<Vec<Tok>, ParseErr> {
    let bytes = input.as_bytes();
    let mut i = 0usize;
    let mut out = Vec::new();

    while i < bytes.len() {
        while i < bytes.len() && bytes[i].is_ascii_whitespace() {
            i += 1;
        }
        if i >= bytes.len() {
            break;
        }
        match bytes[i] {
            b';' => {
                out.push(Tok::Semi);
                i += 1;
            }
            b'|' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'|' {
                    out.push(Tok::Or);
                    i += 2;
                } else {
                    out.push(Tok::Pipe);
                    i += 1;
                }
            }
            b'&' if i + 1 < bytes.len() && bytes[i + 1] == b'&' => {
                out.push(Tok::And);
                i += 2;
            }
            b'>' => {
                if i + 1 < bytes.len() && bytes[i + 1] == b'>' {
                    out.push(Tok::RedirAppend);
                    i += 2;
                } else {
                    out.push(Tok::RedirTrunc);
                    i += 1;
                }
            }
            _ => {
                let mut word = String::new();
                while i < bytes.len() {
                    let ch = bytes[i];
                    if ch.is_ascii_whitespace() || matches!(ch, b'|' | b';' | b'>') {
                        break;
                    }
                    if ch == b'&' && i + 1 < bytes.len() && bytes[i + 1] == b'&' {
                        break;
                    }
                    match ch {
                        b'\'' => {
                            i += 1;
                            let start = i;
                            while i < bytes.len() && bytes[i] != b'\'' {
                                i += 1;
                            }
                            if i >= bytes.len() {
                                return Err(ParseErr::UnclosedQuote);
                            }
                            word.push_str(&input[start..i]);
                            i += 1;
                        }
                        b'"' => {
                            i += 1;
                            while i < bytes.len() && bytes[i] != b'"' {
                                if bytes[i] == b'\\' && i + 1 < bytes.len() {
                                    i += 1;
                                    word.push(bytes[i] as char);
                                    i += 1;
                                } else if bytes[i] == b'$' {
                                    i += 1;
                                    word.push_str(&read_and_expand_var(input, &mut i, env));
                                } else {
                                    let c = input[i..].chars().next().unwrap_or('\0');
                                    word.push(c);
                                    i += c.len_utf8();
                                }
                            }
                            if i >= bytes.len() {
                                return Err(ParseErr::UnclosedQuote);
                            }
                            i += 1;
                        }
                        b'\\' if i + 1 < bytes.len() => {
                            i += 1;
                            let c = input[i..].chars().next().unwrap_or('\0');
                            word.push(c);
                            i += c.len_utf8();
                        }
                        b'$' => {
                            i += 1;
                            word.push_str(&read_and_expand_var(input, &mut i, env));
                        }
                        _ => {
                            let c = input[i..].chars().next().unwrap_or('\0');
                            word.push(c);
                            i += c.len_utf8();
                        }
                    }
                }
                out.push(Tok::Word(word));
            }
        }
    }
    Ok(out)
}

fn read_and_expand_var(input: &str, i: &mut usize, env: &ShellEnvView<'_>) -> String {
    let bytes = input.as_bytes();
    if *i >= bytes.len() {
        return String::from("$");
    }
    if bytes[*i] == b'?' {
        *i += 1;
        return env.expand_var("?");
    }
    let start = *i;
    while *i < bytes.len() && (bytes[*i].is_ascii_alphanumeric() || bytes[*i] == b'_') {
        *i += 1;
    }
    if *i == start {
        String::from("$")
    } else {
        env.expand_var(&input[start..*i])
    }
}

/// Parst eine vollständige Shell-Eingabezeile in einen [`ParsedCommandList`]-AST.
pub fn parse_command_line(
    input: &str,
    env: &ShellEnvView<'_>,
) -> Result<ParsedCommandList, ParseErr> {
    let toks = tokenize(input, env)?;
    if toks.is_empty() {
        return Err(ParseErr::EmptyInput);
    }

    let mut idx = 0usize;
    let first = parse_pipeline(&toks, &mut idx)?;
    let mut rest = Vec::new();
    while idx < toks.len() {
        let op = match toks[idx] {
            Tok::Semi => ChainOp::Seq,
            Tok::And => ChainOp::And,
            Tok::Or => ChainOp::Or,
            _ => return Err(ParseErr::EmptyPipeStage),
        };
        idx += 1;
        if idx >= toks.len() {
            if op == ChainOp::Seq {
                break;
            }
            return Err(ParseErr::EmptyPipeStage);
        }
        let next_pl = parse_pipeline(&toks, &mut idx)?;
        rest.push((op, next_pl));
    }
    Ok(ParsedCommandList { first, rest })
}

fn parse_pipeline(toks: &[Tok], idx: &mut usize) -> Result<ParsedPipeline, ParseErr> {
    let mut stages = Vec::new();
    let mut cur_argv = Vec::new();
    let mut redirect = None;

    while *idx < toks.len() {
        match &toks[*idx] {
            Tok::Word(w) => {
                cur_argv.push(w.clone());
                *idx += 1;
            }
            Tok::Pipe => {
                if cur_argv.is_empty() {
                    return Err(ParseErr::EmptyPipeStage);
                }
                stages.push(ParsedStage {
                    argv: core::mem::take(&mut cur_argv),
                });
                *idx += 1;
            }
            Tok::RedirTrunc | Tok::RedirAppend => {
                let append = matches!(toks[*idx], Tok::RedirAppend);
                *idx += 1;
                if *idx >= toks.len() {
                    return Err(ParseErr::MissingRedirectTarget);
                }
                if let Tok::Word(path) = &toks[*idx] {
                    redirect = Some(Redirect {
                        path: path.clone(),
                        append,
                    });
                    *idx += 1;
                } else {
                    return Err(ParseErr::MissingRedirectTarget);
                }
            }
            Tok::Semi | Tok::And | Tok::Or => break,
        }
    }
    if cur_argv.is_empty() {
        return Err(ParseErr::EmptyPipeStage);
    }
    stages.push(ParsedStage { argv: cur_argv });
    Ok(ParsedPipeline { stages, redirect })
}

/// Erzeugt den linken Forge-Glass-Nerd-Font-Prompt mit Modell-Pill, CWD + RO/RW-Icon,
/// Layout-Badge (`DE`/`US`) und farbcodiertem Exit-Status (`✓` / `✗`).
pub fn format_nerd_prompt(
    model: &str,
    cwd: &str,
    read_only_cwd: bool,
    layout_tag: &str,
    last_status: i32,
) -> String {
    let cwd_icon = if read_only_cwd {
        "\u{F023}"
    } else {
        "\u{F07B}"
    };
    let status_seg = if last_status == 0 {
        String::from("\x1b[38;2;102;217;142m✓\x1b[0m")
    } else {
        format!("\x1b[38;2;255;112;92m✗ {last_status}\x1b[0m")
    };
    format!(
        "\x1b[1;38;2;255;156;72m\u{E7A8} ferrum@{model}\x1b[0m \x1b[38;2;76;206;224m{cwd_icon} {cwd}\x1b[0m \x1b[38;2;168;176;190m[{layout_tag}]\x1b[0m {status_seg} \x1b[38;2;255;156;72m\u{E0B0}\x1b[0m "
    )
}

/// Erzeugt den rechtsbündigen `RPROMPT` mit Ausführungsdauer (`µs`/`ms`), `RDTSC` & Kompass-Slot.
pub fn format_nerd_rprompt(elapsed_us: u64, compass_slot: &str) -> String {
    if elapsed_us >= 1000 {
        format!(
            "\x1b[38;2;150;160;176m\u{F017} {}.{}ms [{compass_slot}]\x1b[0m",
            elapsed_us / 1000,
            (elapsed_us % 1000) / 100
        )
    } else {
        format!("\x1b[38;2;150;160;176m\u{F017} {elapsed_us}µs [{compass_slot}]\x1b[0m")
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parses_quotes_escapes_vars_and_chained_pipelines() {
        let env = ShellEnvView {
            last_status: 42,
            pwd: "/boot/efi",
            model: "a1278",
            layout: "DE",
        };

        // 1. Single-Quotes verhindern Expansion & Pipe-Split; Double-Quotes expandieren `$?`
        let c1 = parse_command_line("echo 'a | b' \"status=$?\" foo\\ bar", &env).unwrap();
        assert_eq!(c1.first.stages.len(), 1);
        assert_eq!(
            c1.first.stages[0].argv,
            alloc::vec!["echo", "a | b", "status=42", "foo bar"]
        );

        // 2. Verkettung + Multi-Stage-Pipeline + Append-Redirect
        let c2 = parse_command_line("cmd1 $MODEL && cmd2 | cmd3 >> out.txt", &env).unwrap();
        assert_eq!(c2.first.stages[0].argv, alloc::vec!["cmd1", "a1278"]);
        assert_eq!(c2.rest.len(), 1);
        assert_eq!(c2.rest[0].0, ChainOp::And);
        assert_eq!(c2.rest[0].1.stages.len(), 2);
        assert_eq!(
            c2.rest[0].1.redirect,
            Some(Redirect {
                path: String::from("out.txt"),
                append: true,
            })
        );

        // 3. Fehlerfälle
        assert_eq!(
            parse_command_line("echo 'unclosed", &env),
            Err(ParseErr::UnclosedQuote)
        );
        assert_eq!(
            parse_command_line("cat foo |", &env),
            Err(ParseErr::EmptyPipeStage)
        );

        // 4. Nerd-Font-Prompt & RPROMPT
        let p = format_nerd_prompt("a1278", "/boot/efi", true, "DE", 0);
        assert!(p.contains("ferrum@a1278") && p.contains("\u{F023}") && p.contains('✓'));
        let rp = format_nerd_rprompt(420, "N");
        assert!(rp.contains("420µs") && rp.contains("[N]"));
    }
}
