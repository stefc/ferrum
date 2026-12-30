//! Applet `df`: zeigt alle Mounts inkl. Cluster- und Kapazitätsdaten.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_leases, sys_exit, LeaseDesc, CAP_VFS, LEASE_WRITE};
use ferrum_user_rt::uabi::OP_VFS_LIST_MOUNTS;
use ferrum_user_rt::uabi_wire::VfsMountWire;

use crate::common::fmt_bytes_short_buf;

/// Applet `6 = "df"`: zeigt alle Mounts inkl. Cluster- und Kapazitätsdaten.
#[no_mangle]
pub extern "C" fn applet_df() -> ! {
    let mut out = BufWriter::<512>::new();
    let mut raw = [0u8; 16 * VfsMountWire::SIZE];
    let lease = [LeaseDesc {
        user_vaddr: raw.as_mut_ptr() as u64,
        len: raw.len() as u32,
        flags: LEASE_WRITE,
    }];
    let rep = sys_call_leases(CAP_VFS, OP_VFS_LIST_MOUNTS, &lease, [1, 0, 0, 0]);
    if rep.status < 0 {
        let _ = writeln!(out, "[FS] df failed (rc={})", rep.status);
        let _ = out.flush_stdout();
        sys_exit(1)
    }
    let cnt = (rep.words[0] as usize).min(16);
    let _ = writeln!(
        out,
        "MOUNT        DEV      TYPE   MODE  CLUSTER     TOTAL      FREE LABEL"
    );
    for i in 0..cnt {
        if let Some(m) = VfsMountWire::from_bytes(&raw[i * VfsMountWire::SIZE..]) {
            let mut tot_b = [0u8; 16];
            let mut free_b = [0u8; 16];
            let tot_s = fmt_bytes_short_buf(
                m.total_clusters as u64 * m.cluster_size_bytes as u64,
                &mut tot_b,
            );
            let free_s = if m.free_clusters >= 0 {
                fmt_bytes_short_buf(
                    m.free_clusters as u64 * m.cluster_size_bytes as u64,
                    &mut free_b,
                )
            } else {
                "n/a"
            };
            let _ = writeln!(
                out,
                "{:<12} {:<8} {:<6} {:<5} {:>6}B {:>9} {:>9} {}",
                m.mountpoint_str(),
                m.device_str(),
                m.fs_kind_str(),
                if m.is_rw != 0 { "rw" } else { "ro" },
                m.cluster_size_bytes,
                tot_s,
                free_s,
                m.label_str()
            );
        }
    }
    let _ = out.flush_stdout();
    sys_exit(0)
}
