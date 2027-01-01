//! Discovery-Tabelle (`__discover`) aller `procutils`-Befehle.

use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_PROC_CTRL, CAP_BIT_PROC_RO,
    CAP_BIT_SYSINFO_RO, CAP_BIT_TTY_OUT, CMD_FLAG_ALIAS,
};

const CAPS_PROC_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_PROC_RO;
const CAPS_PROC_CTRL: u32 = CAP_BIT_TTY_OUT | CAP_BIT_PROC_RO | CAP_BIT_PROC_CTRL;
const CAPS_SYS_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_SYSINFO_RO;

static PROC_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "ps",
        1,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAPS_PROC_RO,
        "ps",
        "",
    ),
    CommandDescriptor::new(
        "capls",
        2,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAPS_PROC_RO,
        "capls [pid]",
        "",
    ),
    CommandDescriptor::new(
        "ipctrace",
        3,
        CommandCategory::Proc,
        CompletionKind::Subcommands,
        0,
        CAPS_PROC_CTRL,
        "ipctrace [on|off|clear]",
        "on|off|clear",
    ),
    CommandDescriptor::new(
        "ipcbench",
        4,
        CommandCategory::Proc,
        CompletionKind::Subcommands,
        0,
        CAPS_PROC_CTRL,
        "ipcbench [--json|-j|--yaml|-y|--help|-h]",
        "--json|--yaml|--help",
    ),
    CommandDescriptor::new(
        "sched",
        5,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAPS_SYS_RO,
        "sched | tasks",
        "",
    ),
    CommandDescriptor::new(
        "tasks",
        5,
        CommandCategory::Proc,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_SYS_RO,
        "tasks (alias for sched)",
        "",
    ),
    CommandDescriptor::new(
        "faulttest",
        6,
        CommandCategory::Proc,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT,
        "faulttest",
        "",
    ),
    CommandDescriptor::new(
        "drvkill",
        7,
        CommandCategory::Proc,
        CompletionKind::Subcommands,
        0,
        CAPS_PROC_CTRL,
        "drvkill <usb|storage|vfs|audio>",
        "usb|storage|vfs|audio",
    ),
];

/// Applet `0 = "__discover"`: registriert alle Prozess- & IPC-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(PROC_COMMANDS)
}
