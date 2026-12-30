//! Discovery-Tabelle (`__discover`) von `kbdutils`.

use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_KBD_CTRL, CAP_BIT_KBD_RO,
    CAP_BIT_TTY_OUT,
};

static KBD_COMMANDS: &[CommandDescriptor] = &[CommandDescriptor::new(
    "kbd",
    1,
    CommandCategory::Kbd,
    CompletionKind::Subcommands,
    0,
    CAP_BIT_TTY_OUT | CAP_BIT_KBD_RO | CAP_BIT_KBD_CTRL,
    "kbd [--status|--events|layout|rate]",
    "--status|--events|layout|rate",
)];

#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(KBD_COMMANDS)
}
