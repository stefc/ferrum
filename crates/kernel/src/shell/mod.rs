//! Einheitliches Shell-Subsystem (`[TD-03]`, Milestone 9):
//! - `completion.rs`: Kontextsensitive `Tab`-Completion & Live-Befehls-Syntaxprüfung (`[UX-01]`)
//! - `fs_cmds.rs`: Dateisystem-Befehle `pwd`, `cd`, `ls`, `cat`, `mount`, `umount`, `df`, `stat`,
//!   `mkdir`, `write`, `touch`, `rm`, `rmdir`
//! - `diag_cmds.rs`: Diagnose- & Systembefehle (`sys`, `mem`, `pci`, `usb`, `lsblk`, `reboot`, `poweroff`, …)

pub mod bootchart;
pub mod completion;
pub mod fs_cmds;
pub mod inspect_cmds;
pub mod pipe;
pub mod proc_cmds;
pub mod registry;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub mod diag_cmds;

#[cfg(all(target_arch = "x86_64", target_os = "none"))]
pub use diag_cmds::{execute_command, FpsPacingMode, ShellAction, ShellContext};
