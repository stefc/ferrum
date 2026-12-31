//! Discovery-Tabelle (`__discover`) aller `shellutils`-Befehle & Pipe-Filter.

use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_CPU_RO, CAP_BIT_SYSINFO_RO,
    CAP_BIT_TTY_CTRL, CAP_BIT_TTY_OUT, CAP_BIT_VFS_RO,
};

const CAPS_TTY_ONLY: u32 = CAP_BIT_TTY_OUT;
const CAPS_TTY_SYS: u32 = CAP_BIT_TTY_OUT | CAP_BIT_SYSINFO_RO;
const CAPS_TTY_CTRL: u32 = CAP_BIT_TTY_OUT | CAP_BIT_TTY_CTRL;
const CAPS_XXD: u32 = CAP_BIT_TTY_OUT | CAP_BIT_VFS_RO | CAP_BIT_CPU_RO;

static SHELL_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "help",
        1,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "help",
        "",
    ),
    CommandDescriptor::new(
        "clear",
        2,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_CTRL,
        "clear (Ctrl+L)",
        "",
    ),
    CommandDescriptor::new(
        "tty",
        3,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "tty",
        "",
    ),
    CommandDescriptor::new(
        "history",
        4,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "history",
        "",
    ),
    CommandDescriptor::new(
        "utils",
        5,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_SYS,
        "utils",
        "",
    ),
    CommandDescriptor::new(
        "grep",
        6,
        CommandCategory::Shell,
        CompletionKind::Subcommands,
        0,
        CAPS_TTY_ONLY,
        "grep [-i|-v] <pat>",
        "-i|-v|-iv",
    ),
    CommandDescriptor::new(
        "head",
        7,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_ONLY,
        "head [-n] [N]",
        "",
    ),
    CommandDescriptor::new(
        "tail",
        8,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_ONLY,
        "tail [-n] [N]",
        "",
    ),
    CommandDescriptor::new(
        "wc",
        9,
        CommandCategory::Shell,
        CompletionKind::None,
        0,
        CAPS_TTY_ONLY,
        "wc",
        "",
    ),
    CommandDescriptor::new(
        "xxd",
        10,
        CommandCategory::Shell,
        CompletionKind::VfsPath,
        0,
        CAPS_XXD,
        "xxd [path|--phys 0xADDR [len]]",
        "--phys",
    ),
    CommandDescriptor::new(
        "echo",
        11,
        CommandCategory::Shell,
        CompletionKind::Subcommands,
        0,
        CAPS_TTY_ONLY,
        "echo [-n|-e|-E] [text...]",
        "-n|-e|-E|-ne",
    ),
];

/// Applet `0 = "__discover"`: registriert alle Shell- & Pipe-Filter-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(SHELL_COMMANDS)
}
