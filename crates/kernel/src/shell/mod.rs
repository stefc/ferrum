//! Einheitliches Shell-Subsystem (`[TD-03]`, Milestone 9–11):
//! - `registry.rs`: Dynamische `CommandRegistry` für per `__discover` gemeldete Ring-3-Utilities
//! - `completion.rs`: Kontextsensitive `Tab`-Completion & Live-Befehls-Syntaxprüfung (`[UX-01]`)
//! - `proc_cmds.rs`: Ring-3-Launcher, Auto-Discovery & Introspektion (`utils`, `run`, `ps`, `capls`, `ipctrace`, `ipcbench`)
//! - `diag_cmds.rs`: Schlanker Shell-Dispatcher (Ring-3 direkt ohne `run` + Ring-0-Builtins/Bus-/Hardware-Inspektoren)

pub mod bootchart;
pub mod completion;
pub mod inspect_cmds;
pub mod parser;
pub mod pipe;
pub mod proc_cmds;
pub mod registry;
pub mod uname;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod diag_cmds;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub use diag_cmds::{execute_command, FpsPacingMode, ShellAction, ShellContext};
