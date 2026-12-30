//! Alle `procutils`-Applets (1 Applet = 1 Quelldatei).

pub mod capls;
pub mod drvkill;
pub mod faulttest;
pub mod ipcbench;
pub mod ipctrace;
pub mod ps;
pub mod sched;

pub use capls::applet_capls;
pub use drvkill::applet_drvkill;
pub use faulttest::applet_faulttest;
pub use ipcbench::applet_ipcbench;
pub use ipctrace::applet_ipctrace;
pub use ps::applet_ps;
pub use sched::applet_sched;
