//! QEMU-Prozesssteuerung, Non-Blocking-COM1-Reader, ANSI-SGR-Filter und interaktive Marker-Engine.

use std::io::{Read, Write};
use std::os::unix::process::CommandExt;
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, Receiver};
use std::thread;
use std::time::{Duration, Instant};

pub const FATAL_MARKERS: &[&str] = &[
    "PANIC",
    "DOUBLE FAULT",
    "PAGE FAULT",
    "GENERAL PROTECTION",
];

#[derive(Clone, Debug)]
pub struct InteractiveCmd {
    pub cmd_line: String,
    pub expect_markers: Vec<String>,
}

#[derive(Clone, Debug)]
pub struct CaseSpec {
    #[allow(dead_code)]
    pub name: String,
    pub cmd: Vec<String>,
    pub required_markers: Vec<String>,
    pub timeout_s: f64,
    pub forbidden_markers: Vec<String>,
    pub interactive_commands: Vec<InteractiveCmd>,
}

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
}

const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;

struct ChildGuard {
    child: Child,
}

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let pgid = -(self.child.id() as i32);
        // SAFETY: `pgid` ist die gültige negative Prozessgruppen-ID des eigenen Kindprozesses.
        unsafe {
            kill(pgid, SIGTERM);
        }
        let deadline = Instant::now() + Duration::from_secs(2);
        loop {
            match self.child.try_wait() {
                Ok(Some(_)) => return,
                Ok(None) if Instant::now() < deadline => thread::sleep(Duration::from_millis(50)),
                _ => break,
            }
        }
        // SAFETY: Prozessgruppe reagiert nicht auf SIGTERM -> hart beenden.
        unsafe {
            kill(pgid, SIGKILL);
        }
        let _ = self.child.wait();
    }
}

/// Entfernt ANSI-SGR-Sequenzen (`\x1b[...m`) aus dem Terminal-Stream.
pub fn strip_ansi_sgr(input: &str) -> String {
    let mut out = String::with_capacity(input.len());
    let bytes = input.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == 0x1B && i + 1 < bytes.len() && bytes[i + 1] == b'[' {
            let mut j = i + 2;
            while j < bytes.len() && (bytes[j].is_ascii_digit() || bytes[j] == b';' || bytes[j] == b':') {
                j += 1;
            }
            if j < bytes.len() && bytes[j] == b'm' {
                i = j + 1;
                continue;
            }
        }
        let ch = input[i..].chars().next().unwrap_or('\u{FFFD}');
        out.push(ch);
        i += ch.len_utf8();
    }
    out
}

pub fn tail_lines(text: &str, n: usize) -> String {
    let lines: Vec<&str> = text
        .lines()
        .map(str::trim_end)
        .filter(|ln| !ln.trim().is_empty())
        .collect();
    let start = lines.len().saturating_sub(n);
    lines[start..].join("\n")
}

fn spawn_pipe_reader(mut reader: impl Read + Send + 'static, tx: mpsc::Sender<Vec<u8>>) {
    thread::spawn(move || {
        let mut buf = [0u8; 8192];
        loop {
            match reader.read(&mut buf) {
                Ok(0) | Err(_) => break,
                Ok(n) => {
                    if tx.send(buf[..n].to_vec()).is_err() {
                        break;
                    }
                }
            }
        }
    });
}

fn pump_output(rx: &Receiver<Vec<u8>>, raw_buf: &mut Vec<u8>) -> String {
    while let Ok(chunk) = rx.try_recv() {
        raw_buf.extend_from_slice(&chunk);
    }
    raw_buf.iter().map(|&b| char::from(b)).collect()
}

pub fn run_case(spec: &CaseSpec) -> (bool, String) {
    if spec.cmd.is_empty() {
        return (false, "Leeres Kommando".to_string());
    }
    let mut cmd = Command::new(&spec.cmd[0]);
    cmd.args(&spec.cmd[1..])
        .stdin(if spec.interactive_commands.is_empty() {
            Stdio::null()
        } else {
            Stdio::piped()
        })
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .process_group(0);

    let mut child = match cmd.spawn() {
        Ok(c) => c,
        Err(e) => return (false, format!("Prozessstart fehlgeschlagen: {e}")),
    };

    let (tx, rx) = mpsc::channel();
    if let Some(stdout) = child.stdout.take() {
        spawn_pipe_reader(stdout, tx.clone());
    }
    if let Some(stderr) = child.stderr.take() {
        spawn_pipe_reader(stderr, tx);
    }
    let mut stdin = child.stdin.take();
    let mut guard = ChildGuard { child };

    let mut bad_markers: Vec<&str> = FATAL_MARKERS.to_vec();
    for m in &spec.forbidden_markers {
        bad_markers.push(m.as_str());
    }

    let mut boot_markers = spec.required_markers.clone();
    if !spec.interactive_commands.is_empty() && !boot_markers.iter().any(|m| m == "[SHELL] Ready on COM1") {
        boot_markers.push("[SHELL] Ready on COM1".to_string());
    }

    let mut raw_buf = Vec::new();
    let deadline = Instant::now() + Duration::from_secs_f64(spec.timeout_s);
    let mut boot_ok = false;

    while Instant::now() < deadline {
        let text = pump_output(&rx, &mut raw_buf);
        let plain_text = strip_ansi_sgr(&text);
        if bad_markers.iter().any(|bad| text.contains(bad)) {
            return (
                false,
                format!("Fatal/forbidden marker detected:\n{}", tail_lines(&text, 20)),
            );
        }
        if boot_markers
            .iter()
            .all(|m| text.contains(m.as_str()) || plain_text.contains(m.as_str()))
        {
            boot_ok = true;
            break;
        }
        if matches!(guard.child.try_wait(), Ok(Some(_))) {
            break;
        }
        thread::sleep(Duration::from_millis(50));
    }

    if !boot_ok {
        let text = pump_output(&rx, &mut raw_buf);
        let plain_text = strip_ansi_sgr(&text);
        let missing: Vec<&str> = boot_markers
            .iter()
            .filter(|m| !text.contains(m.as_str()) && !plain_text.contains(m.as_str()))
            .map(String::as_str)
            .collect();
        return (
            false,
            format!(
                "Missing markers {missing:?} after {:.1}s:\n{}",
                spec.timeout_s,
                tail_lines(&text, 20)
            ),
        );
    }

    if spec.interactive_commands.is_empty() {
        return (
            true,
            format!("All markers matched ({})", spec.required_markers.len()),
        );
    }

    let Some(ref mut stdin_pipe) = stdin else {
        return (false, "stdin-Pipe fehlt für interaktive Befehle".to_string());
    };

    // Kurz auf initialen Phase-C-Frame warten, bevor der erste COM1-Befehl gesendet wird.
    thread::sleep(Duration::from_millis(250));

    for icmd in &spec.interactive_commands {
        let text_before = pump_output(&rx, &mut raw_buf);
        let offset = text_before.len();
        let payload = format!("{}\r", icmd.cmd_line);
        for chunk in payload.as_bytes().chunks(8) {
            if let Err(e) = stdin_pipe.write_all(chunk).and_then(|()| stdin_pipe.flush()) {
                return (false, format!("COM1-Write fehlgeschlagen: {e}"));
            }
            thread::sleep(Duration::from_millis(15));
        }

        let cmd_timeout_s = if icmd.cmd_line.starts_with("install ") {
            40.0
        } else if icmd.cmd_line.starts_with("mkfs.") {
            12.0
        } else {
            5.0
        };
        let cmd_deadline = Instant::now() + Duration::from_secs_f64(cmd_timeout_s);
        let mut cmd_ok = false;

        while Instant::now() < cmd_deadline {
            let text = pump_output(&rx, &mut raw_buf);
            let segment = &text[offset.min(text.len())..];
            let plain_segment = strip_ansi_sgr(segment);
            if bad_markers.iter().any(|bad| segment.contains(bad)) {
                return (
                    false,
                    format!(
                        "Fatal/forbidden marker during '{}':\n{}",
                        icmd.cmd_line,
                        tail_lines(segment, 20)
                    ),
                );
            }
            if segment.contains("ferrum> ")
                && icmd
                    .expect_markers
                    .iter()
                    .all(|m| segment.contains(m.as_str()) || plain_segment.contains(m.as_str()))
            {
                cmd_ok = true;
                break;
            }
            if matches!(guard.child.try_wait(), Ok(Some(_))) {
                break;
            }
            thread::sleep(Duration::from_millis(30));
        }

        if !cmd_ok {
            let text = pump_output(&rx, &mut raw_buf);
            let segment = &text[offset.min(text.len())..];
            let plain_segment = strip_ansi_sgr(segment);
            let mut missing: Vec<&str> = icmd
                .expect_markers
                .iter()
                .filter(|m| !segment.contains(m.as_str()) && !plain_segment.contains(m.as_str()))
                .map(String::as_str)
                .collect();
            if !segment.contains("ferrum> ") {
                missing.push("ferrum> ");
            }
            return (
                false,
                format!(
                    "Interactive cmd '{}' missing {missing:?}:\n{}",
                    icmd.cmd_line,
                    tail_lines(segment, 20)
                ),
            );
        }
    }

    (
        true,
        format!(
            "All markers matched ({}) + {} interactive Ring-3 shell commands OK",
            spec.required_markers.len(),
            spec.interactive_commands.len()
        ),
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn strip_ansi_sgr_works() {
        let raw = "\x1b[32m[OK]\x1b[0m FerrumOS \x1b[1;34mReady\x1b[m";
        assert_eq!(strip_ansi_sgr(raw), "[OK] FerrumOS Ready");
    }

    #[test]
    fn run_case_echo_and_abort() {
        let (ok, msg) = run_case(&CaseSpec {
            name: "echo_ok".into(),
            cmd: vec!["sh".into(), "-c".into(), "echo '[SHELL] Ready on COM1'".into()],
            required_markers: vec!["[SHELL] Ready on COM1".into()],
            timeout_s: 2.0,
            forbidden_markers: vec![],
            interactive_commands: vec![],
        });
        assert!(ok, "unexpected fail: {msg}");

        let (ok_fatal, _) = run_case(&CaseSpec {
            name: "fatal_abort".into(),
            cmd: vec!["sh".into(), "-c".into(), "echo 'PANIC: test'".into()],
            required_markers: vec!["[SHELL] Ready on COM1".into()],
            timeout_s: 2.0,
            forbidden_markers: vec![],
            interactive_commands: vec![],
        });
        assert!(!ok_fatal);
    }
}
