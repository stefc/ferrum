//! Discovery-Tabelle (`__discover`) aller `cpuutils`-Befehle.

use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_CPU_RO, CAP_BIT_TTY_OUT,
};

const CAPS_CPU_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_CPU_RO;

static CPU_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "cpuid",
        1,
        CommandCategory::Cpu,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT,
        "cpuid [leaf [sub]]",
        "",
    ),
    CommandDescriptor::new(
        "msr",
        2,
        CommandCategory::Cpu,
        CompletionKind::None,
        0,
        CAPS_CPU_RO,
        "msr [name|0xHEX]",
        "",
    ),
    CommandDescriptor::new(
        "ptwalk",
        3,
        CommandCategory::Cpu,
        CompletionKind::None,
        0,
        CAPS_CPU_RO,
        "ptwalk <0xVADDR>",
        "",
    ),
    CommandDescriptor::new(
        "elfinfo",
        4,
        CommandCategory::Cpu,
        CompletionKind::VfsPath,
        0,
        CAPS_CPU_RO,
        "elfinfo <path>",
        "",
    ),
];

/// Applet `0 = "__discover"`: registriert alle Low-Level-CPU-/MMU-/ELF-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(CPU_COMMANDS)
}
