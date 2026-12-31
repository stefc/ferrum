//! Discovery-Tabelle (`__discover`) für das USB-exklusive `install.elf`.

use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_HW_CTRL, CAP_BIT_HW_RO,
    CAP_BIT_POWER_CTRL, CAP_BIT_STORAGE_INSTALL, CAP_BIT_TTY_OUT, CAP_BIT_VFS_RO,
};

const CAPS_INSTALL: u32 = CAP_BIT_TTY_OUT
    | CAP_BIT_VFS_RO
    | CAP_BIT_POWER_CTRL
    | CAP_BIT_HW_RO
    | CAP_BIT_HW_CTRL
    | CAP_BIT_STORAGE_INSTALL;

static INSTALL_COMMANDS: &[CommandDescriptor] = &[CommandDescriptor::new(
    "install",
    1,
    CommandCategory::Hw,
    CompletionKind::BlockDevice,
    0,
    CAPS_INSTALL,
    "install <disk> --yes-confirm-disk=<disk>",
    "--yes-confirm-disk=|--no-reboot",
)];

#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(INSTALL_COMMANDS)
}
