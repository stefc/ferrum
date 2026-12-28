//! NVMe Submission-/Completion-Queue-Strukturen (`64 B` / `16 B`) & Phase-Bit-Tracker.

/// Standard-Tiefe unserer Admin- und I/O-Queues (`32` Slots passt bequem in `1 × 4 KiB`!).
pub const NVME_QUEUE_DEPTH: usize = 32;

/// `NvmeSqEntry` (`64 Bytes`, cacheline-isoliert).
#[repr(C, align(64))]
#[derive(Debug, Clone, Copy, Default)]
pub struct NvmeSqEntry {
    /// Bits `7:0` = Opcode, Bits `9:8` = FUSE, Bits `15:14` = PSDT, Bits `31:16` = CID.
    pub cdw0: u32,
    pub nsid: u32,
    pub cdw2: u32,
    pub cdw3: u32,
    pub mptr: u64,
    pub prp1: u64,
    pub prp2: u64,
    pub cdw10: u32,
    pub cdw11: u32,
    pub cdw12: u32,
    pub cdw13: u32,
    pub cdw14: u32,
    pub cdw15: u32,
}

const _: () = assert!(core::mem::size_of::<NvmeSqEntry>() == 64);

impl NvmeSqEntry {
    /// Baut einen leeren SQ-Eintrag mit `opcode` und `cid`.
    pub const fn new(opcode: u8, cid: u16, nsid: u32) -> Self {
        Self {
            cdw0: (opcode as u32) | ((cid as u32) << 16),
            nsid,
            cdw2: 0,
            cdw3: 0,
            mptr: 0,
            prp1: 0,
            prp2: 0,
            cdw10: 0,
            cdw11: 0,
            cdw12: 0,
            cdw13: 0,
            cdw14: 0,
            cdw15: 0,
        }
    }
}

/// `NvmeCqEntry` (`16 Bytes`, vom Controller beschrieben).
#[repr(C)]
#[derive(Debug, Clone, Copy, Default)]
pub struct NvmeCqEntry {
    pub dw0: u32,
    pub dw1: u32,
    pub sq_head_sq_id: u32,
    /// Bits `15:0` = CID, Bit `16` = Phase Tag (`P`), Bits `31:17` = Status Field.
    pub cid_phase_status: u32,
}

const _: () = assert!(core::mem::size_of::<NvmeCqEntry>() == 16);

impl NvmeCqEntry {
    #[inline]
    pub const fn cid(&self) -> u16 {
        (self.cid_phase_status & 0xFFFF) as u16
    }

    #[inline]
    pub const fn phase(&self) -> bool {
        (self.cid_phase_status & (1 << 16)) != 0
    }

    /// Liefert `(SCT << 8) | SC` (`0` = Erfolg).
    #[inline]
    pub const fn status_code(&self) -> u16 {
        ((self.cid_phase_status >> 17) & 0x07FF) as u16
    }
}

/// Software-Cursor für ein NVMe-SQ/CQ-Paar (`QDepth = 1` serialisiert, Apple-NVMe-sicher).
#[derive(Debug, Clone, Copy)]
pub struct NvmeQueueState {
    pub qid: u16,
    pub sq_cpu: usize,
    pub sq_phys: u64,
    pub cq_cpu: usize,
    pub cq_phys: u64,
    pub depth: usize,
    pub sq_tail: usize,
    pub cq_head: usize,
    pub cq_expected_phase: bool,
    pub next_cid: u16,
}

impl NvmeQueueState {
    pub const fn new(
        qid: u16,
        sq_cpu: usize,
        sq_phys: u64,
        cq_cpu: usize,
        cq_phys: u64,
        depth: usize,
    ) -> Self {
        Self {
            qid,
            sq_cpu,
            sq_phys,
            cq_cpu,
            cq_phys,
            depth,
            sq_tail: 0,
            cq_head: 0,
            cq_expected_phase: true,
            next_cid: 1,
        }
    }

    /// Vergibt die nächste Command-ID (`1..=0xFFFF`).
    pub fn alloc_cid(&mut self) -> u16 {
        let cid = self.next_cid;
        self.next_cid = self.next_cid.wrapping_add(1).max(1);
        cid
    }

    /// Rückt `sq_tail` zyklisch weiter und liefert den neuen Tail-Index für die Doorbell.
    pub fn advance_sq_tail(&mut self) -> usize {
        self.sq_tail = (self.sq_tail + 1) % self.depth;
        self.sq_tail
    }

    /// Rückt `cq_head` zyklisch weiter und kippt `cq_expected_phase` exakt beim Wraparound.
    pub fn advance_cq_head(&mut self) -> usize {
        let next = self.cq_head + 1;
        if next >= self.depth {
            self.cq_head = 0;
            self.cq_expected_phase = !self.cq_expected_phase;
        } else {
            self.cq_head = next;
        }
        self.cq_head
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn toggles_expected_cq_phase_bit_exactly_on_ring_wrap() {
        let mut q = NvmeQueueState::new(1, 0x1000, 0x1000, 0x2000, 0x2000, NVME_QUEUE_DEPTH);
        assert!(q.cq_expected_phase);
        for _ in 0..(NVME_QUEUE_DEPTH - 1) {
            q.advance_cq_head();
            assert!(q.cq_expected_phase);
        }
        q.advance_cq_head();
        assert_eq!(q.cq_head, 0);
        assert!(!q.cq_expected_phase);

        for _ in 0..NVME_QUEUE_DEPTH {
            q.advance_cq_head();
        }
        assert_eq!(q.cq_head, 0);
        assert!(q.cq_expected_phase);
    }
}
