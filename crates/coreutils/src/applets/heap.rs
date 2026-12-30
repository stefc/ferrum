//! Applet `heap`: SLUB-Klassen-Diagnose (`heap`) & Benchmark (`heap --bench`).

use core::fmt::Write;

use ferrum_user_rt::args::ExecArgsBuf;
use ferrum_user_rt::io::BufWriter;
use ferrum_user_rt::syscall::{sys_exit, CAP_MEM_RO};
use ferrum_user_rt::uabi::{OP_QUERY_SLUB_DETAIL, OP_RUN_HEAP_BENCH};
use ferrum_user_rt::uabi_wire::{HeapBenchWire, SlubDetailWire};

use crate::common::call_read_struct;

/// Applet `4 = "heap"`: SLUB-Klassen-Diagnose (`heap`) & Benchmark (`heap --bench`).
#[no_mangle]
pub extern "C" fn applet_heap() -> ! {
    let args = ExecArgsBuf::fetch();
    let mut out = BufWriter::<512>::new();
    if args.args().trim() == "--bench" {
        let mut buf = [0u8; HeapBenchWire::SIZE];
        if call_read_struct(CAP_MEM_RO, OP_RUN_HEAP_BENCH, &mut buf, [0; 4]) == 0 {
            if let Some(r) = HeapBenchWire::from_bytes(&buf) {
                let _ = writeln!(
                    out,
                    "[HEAP-BENCH] iters={} ops={} total={} cyc | avg={} cyc/op (~{} ns/op) csum=0x{:X}",
                    r.iterations, r.ops, r.total_cycles, r.avg_cycles, r.avg_ns, r.checksum
                );
                let _ = out.flush_stdout();
                sys_exit(0)
            }
        }
        let _ = writeln!(out, "[HEAP-BENCH] denied or unavailable");
        let _ = out.flush_stdout();
        sys_exit(1)
    }

    let mut buf = [0u8; SlubDetailWire::SIZE];
    if call_read_struct(CAP_MEM_RO, OP_QUERY_SLUB_DETAIL, &mut buf, [0; 4]) == 0 {
        if let Some(s) = SlubDetailWire::from_bytes(&buf) {
            let _ = writeln!(
                out,
                "[HEAP] SLUB used={} B res={} B large={} B peak={} B | alloc={} free={} O(1)={}% frag={}% avg={} cyc (~{} ns) selftest={}",
                s.allocated_bytes,
                s.reserved_bytes,
                s.large_alloc_bytes,
                s.peak_bytes,
                s.alloc_count,
                s.free_count,
                s.fast_hit_pct,
                s.frag_pct,
                s.avg_cycles,
                s.avg_ns,
                s.selftest_ok != 0
            );
            let cnt = (s.class_count as usize).min(11);
            for c in &s.classes[..cnt] {
                let _ = writeln!(
                    out,
                    "  class {:>4} B: slabs={} used={}/{}",
                    c.size, c.active_slabs, c.used_slots, c.total_slots
                );
            }
            let _ = out.flush_stdout();
            sys_exit(0)
        }
    }
    let _ = writeln!(out, "[HEAP] unavailable");
    let _ = out.flush_stdout();
    sys_exit(1)
}
