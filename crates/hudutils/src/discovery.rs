//! Discovery-Tabelle (`__discover`) aller `hudutils`-Befehle.

use ferrum_user_rt::discovery::publish_and_exit;
use ferrum_user_rt::uabi::{
    CommandCategory, CommandDescriptor, CompletionKind, CAP_BIT_HUD_CTRL, CAP_BIT_HUD_RO,
    CAP_BIT_TTY_OUT,
};

const CAPS_HUD: u32 = CAP_BIT_TTY_OUT | CAP_BIT_HUD_RO | CAP_BIT_HUD_CTRL;

static HUD_COMMANDS: &[CommandDescriptor] = &[
    CommandDescriptor::new(
        "fps",
        1,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "fps [60|120|240|max]",
        "60|120|240|max",
    ),
    CommandDescriptor::new(
        "gpu",
        2,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "gpu [plane status|slide|--test-gen7]",
        "plane|slide|--test-gen7",
    ),
    CommandDescriptor::new(
        "light",
        3,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "light [auto|time HH:MM]",
        "auto|time",
    ),
    CommandDescriptor::new(
        "hud",
        4,
        CommandCategory::Hud,
        CompletionKind::Subcommands,
        0,
        CAPS_HUD,
        "hud [status|refresh|slide]",
        "status|refresh|slide",
    ),
    CommandDescriptor::new(
        "fonts",
        5,
        CommandCategory::Hud,
        CompletionKind::None,
        0,
        CAP_BIT_TTY_OUT | CAP_BIT_HUD_RO,
        "fonts",
        "",
    ),
];

#[no_mangle]
pub extern "C" fn applet_discover() -> ! {
    publish_and_exit(HUD_COMMANDS)
}
