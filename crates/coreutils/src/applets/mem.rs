//! Applet `mem`: detaillierter Speicher-/Paging-/Reclaim-/Stack-Report oder kompakter Boot-Selftest.

use core::fmt::Write;

use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_call_reg, sys_exit, CAP_MEM_RO, OP_QUERY_HEAP_STATS};
use ferrum_user_rt::uabi::OP_QUERY_MEM_DETAIL;
use ferrum_user_rt::uabi_wire::{
    MemDetailWire, MEM_FLAG_BSP_STACK_VALID, MEM_FLAG_FB_PAT_WC, MEM_FLAG_IST1_STACK_VALID,
    MEM_FLAG_NULL_GUARD, MEM_FLAG_PAGING_ACTIVE, MEM_FLAG_RECLAIM_BOOT_DATA_DONE,
    MEM_FLAG_STACK_GUARD, MEM_FLAG_WX_ACTIVE,
};

use crate::common::{call_read_struct, fmt_commas};

/// Kleines beschreibbares Datenfeld zum Nachweis sauberer `.data`-Kopie & `Parked`-Resets.
static mut RUN_COUNTER: u64 = 1;

/// Applet `1 = "mem"`: detaillierter Speicher-/Paging-/Reclaim-/Stack-Report oder kompakter Boot-Selftest.
#[no_mangle]
pub extern "C" fn applet_mem() -> ! {
    let seq = unsafe {
        let cur = core::ptr::read_volatile(core::ptr::addr_of!(RUN_COUNTER));
        core::ptr::write_volatile(core::ptr::addr_of_mut!(RUN_COUNTER), cur.wrapping_add(1));
        cur
    };

    let mut out = BufWriter::<512>::new();
    let mut det_buf = [0u8; MemDetailWire::SIZE];
    let det_rc = call_read_struct(CAP_MEM_RO, OP_QUERY_MEM_DETAIL, &mut det_buf, [0; 4]);
    let det_opt = if det_rc == 0 {
        MemDetailWire::from_bytes(&det_buf)
    } else {
        None
    };

    // Immer kompakte `[RING3 mem]`-Kopfzeile ausgeben (verifiziert auch `.data`-Reset `data_seq=1`!).
    let rep = sys_call_reg(CAP_MEM_RO, OP_QUERY_HEAP_STATS, [0; 5]);
    if rep.status == 0 {
        let free_pg = rep.words[0];
        let total_pg = rep.words[1];
        let slub_bytes = rep.words[2];
        let stack_peak = rep.words[3];
        let _ = writeln!(
            out,
            "[RING3 mem] free={}/{} pg ({}/{} MiB) slub={} KiB kstack={} B data_seq={}",
            free_pg,
            total_pg,
            (free_pg * 4) / 1024,
            (total_pg * 4) / 1024,
            slub_bytes / 1024,
            stack_peak,
            seq
        );
    }

    if let Some(m) = det_opt {
        if m.uefi_total_pages > 0 {
            let p2m = |pg: u64| (pg * 4) / 1024;
            let mut b1 = [0u8; 32];
            let mut b2 = [0u8; 32];
            let mut b3 = [0u8; 32];
            let mut b4 = [0u8; 32];
            let mut b5 = [0u8; 32];
            let _ = writeln!(
                out,
                "[MEM] uefi_total={} MiB usable={} MiB bootsrv={} MiB ({} desc)",
                fmt_commas(p2m(m.uefi_total_pages), &mut b1),
                fmt_commas(p2m(m.uefi_usable_pages), &mut b2),
                fmt_commas(p2m(m.uefi_boot_services_pages), &mut b3),
                m.uefi_descriptors
            );
            let _ = writeln!(
                out,
                "[BUDDY] free={}/{} MiB | DMA32={}/{} MiB | NORM={}/{} MiB | bitmap={} KiB splits={} merges={}",
                fmt_commas(p2m(m.buddy_free_pages), &mut b1),
                fmt_commas(p2m(m.buddy_total_pages), &mut b2),
                fmt_commas(p2m(m.dma32_free_pages), &mut b3),
                fmt_commas(p2m(m.dma32_total_pages), &mut b4),
                fmt_commas(p2m(m.normal_free_pages), &mut b5),
                p2m(m.normal_total_pages),
                m.bitmap_bytes / 1024,
                m.splits,
                m.merges
            );
            let _ = write!(out, "[ORDERS 4K..16M]");
            let n_ord = (m.num_orders as usize).min(16);
            for (o, &cnt) in m.order_free_blocks.iter().enumerate().take(n_ord) {
                let _ = write!(out, " O{}={}", o, cnt);
            }
            let _ = writeln!(out);
            let has = |bit: u32| (m.flags & bit) != 0;
            let _ = writeln!(
                out,
                "[PAGING] active={} CR3=0x{:X} 2M={} 4K={} pt_frames={} FB_PAT_WC={} W^X={} RWX:{} null_guard={} stack_guard={} | reclaimed_acpi={} pg ({} KiB)",
                has(MEM_FLAG_PAGING_ACTIVE),
                m.cr3,
                m.mapped_2m,
                m.mapped_4k,
                m.pt_frames,
                has(MEM_FLAG_FB_PAT_WC),
                has(MEM_FLAG_WX_ACTIVE),
                m.rwx_pages,
                has(MEM_FLAG_NULL_GUARD),
                has(MEM_FLAG_STACK_GUARD),
                m.reclaimed_acpi_pages,
                m.reclaimed_acpi_pages.saturating_mul(4)
            );
            let total_rec = m
                .reclaimed_acpi_pages
                .saturating_add(m.reclaimed_boot_code_pages)
                .saturating_add(m.reclaimed_boot_data_pages);
            let _ = writeln!(
                out,
                "[RECLAIM] total={} KiB (acpi={} KiB, boot_code={} KiB, boot_data={} KiB [{}])",
                total_rec.saturating_mul(4),
                m.reclaimed_acpi_pages.saturating_mul(4),
                m.reclaimed_boot_code_pages.saturating_mul(4),
                m.reclaimed_boot_data_pages.saturating_mul(4),
                if has(MEM_FLAG_RECLAIM_BOOT_DATA_DONE) {
                    "done"
                } else {
                    "deferred-audio"
                }
            );
            let _ = writeln!(
                out,
                "[STACK] kernel={} KiB ({} B) | guard={} KiB ({} B, unmapped={})",
                m.kstack_bytes / 1024,
                m.kstack_bytes,
                m.kguard_bytes / 1024,
                m.kguard_bytes,
                has(MEM_FLAG_STACK_GUARD)
            );
            if has(MEM_FLAG_BSP_STACK_VALID) || has(MEM_FLAG_IST1_STACK_VALID) {
                let _ = writeln!(
                    out,
                    "[STACK] BSP={}/{} B (headroom={} B) | IST1={}/{} B (headroom={} B)",
                    m.bsp_used,
                    m.bsp_total,
                    m.bsp_headroom,
                    m.ist1_used,
                    m.ist1_total,
                    m.ist1_headroom
                );
            }
        }
    }

    let _ = out.flush_stdout();
    sys_exit(if rep.status == 0 { 0 } else { 1 })
}
