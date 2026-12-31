//! Discovery-Tabelle (`__discover`) aller `hwutils`-Befehle.

use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_HW_CTRL, CAP_BIT_HW_RO,
    CAP_BIT_TTY_OUT, CMD_FLAG_ALIAS,
};

const CAPS_HW_RO: u32 = CAP_BIT_TTY_OUT | CAP_BIT_HW_RO;
const CAPS_HW_CTRL: u32 = CAP_BIT_TTY_OUT | CAP_BIT_HW_RO | CAP_BIT_HW_CTRL;

static HW_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "pci",
        1,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        0,
        CAPS_HW_RO,
        "pci | lspci [-v|--dump bb:dd.f [--ext]]",
        "-v|--dump",
    ),
    CommandDescriptor::new(
        "lspci",
        1,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        CMD_FLAG_ALIAS,
        CAPS_HW_RO,
        "lspci (alias for pci)",
        "-v|--dump",
    ),
    CommandDescriptor::new(
        "usb",
        2,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        0,
        CAPS_HW_CTRL,
        "usb | lsusb [--ports|--rescan]",
        "--ports|--rescan",
    ),
    CommandDescriptor::new(
        "lsusb",
        2,
        CommandCategory::Hw,
        CompletionKind::Subcommands,
        CMD_FLAG_ALIAS,
        CAPS_HW_CTRL,
        "lsusb (alias for usb)",
        "--ports|--rescan",
    ),
    CommandDescriptor::new(
        "lsblk",
        3,
        CommandCategory::Hw,
        CompletionKind::None,
        0,
        CAPS_HW_RO,
        "lsblk | disks",
        "",
    ),
    CommandDescriptor::new(
        "disks",
        3,
        CommandCategory::Hw,
        CompletionKind::None,
        CMD_FLAG_ALIAS,
        CAPS_HW_RO,
        "disks (alias for lsblk)",
        "",
    ),
    CommandDescriptor::new(
        "gpt",
        4,
        CommandCategory::Hw,
        CompletionKind::BlockDevice,
        0,
        CAPS_HW_CTRL,
        "gpt [-p|-v|-n|-d|-c|-t] <disk>",
        "-p|-v|-n|-d|-c|-t|--dry-run",
    ),
    CommandDescriptor::new(
        "blk",
        5,
        CommandCategory::Hw,
        CompletionKind::BlockDevice,
        0,
        CAPS_HW_CTRL,
        "blk read|unlock-test|test-write <dev>",
        "read|unlock-test|test-write",
    ),
    CommandDescriptor::new(
        "battery",
        6,
        CommandCategory::Hw,
        CompletionKind::None,
        0,
        CAPS_HW_RO,
        "battery",
        "",
    ),
    CommandDescriptor::new(
        "smc",
        7,
        CommandCategory::Hw,
        CompletionKind::None,
        0,
        CAPS_HW_RO,
        "smc",
        "",
    ),
];

/// Applet `0 = "__discover"`: registriert alle Bus-, Storage- & SMC-Befehle im Host.
#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(HW_COMMANDS)
}
