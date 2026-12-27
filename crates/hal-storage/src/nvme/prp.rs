//! NVMe `PRP1` / `PRP2` / `PRP-List`-Builder (`4-KiB`-Pages, `#![no_std]`).

use crate::block::StorageError;

/// Erzeugt `(prp1, prp2)` für `num_pages` zusammenhängende oder beliebige `4-KiB`-DMA-Seiten:
/// - `1` Page: `(page[0], 0)`
/// - `2` Pages: `(page[0], page[1])`
/// - `3..=512` Pages: `(page[0], prp_list_phys)` mit `prp_list[0..n-1] = page[1..n]`
pub fn build_prp_for_pages(
    page_addrs: &[u64],
    num_pages: usize,
    prp_list_phys: u64,
    prp_list_out: &mut [u64],
) -> Result<(u64, u64), StorageError> {
    if num_pages == 0 || num_pages > page_addrs.len() {
        return Err(StorageError::OutOfRange);
    }
    for &addr in &page_addrs[..num_pages] {
        if (addr & 0xFFF) != 0 {
            return Err(StorageError::UnalignedBuffer);
        }
    }
    let prp1 = page_addrs[0];
    if num_pages == 1 {
        return Ok((prp1, 0));
    }
    if num_pages == 2 {
        return Ok((prp1, page_addrs[1]));
    }
    if (prp_list_phys & 0xFFF) != 0 {
        return Err(StorageError::UnalignedBuffer);
    }
    let list_len = num_pages - 1;
    if list_len > prp_list_out.len() {
        return Err(StorageError::OutOfRange);
    }
    prp_list_out[..list_len].copy_from_slice(&page_addrs[1..num_pages]);
    Ok((prp1, prp_list_phys))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn builds_single_dual_and_list_prps_and_rejects_unaligned() {
        let pages = [0x10_0000u64, 0x10_1000, 0x10_2000, 0x10_3000];
        let mut list = [0u64; 16];

        assert_eq!(
            build_prp_for_pages(&pages, 1, 0x20_0000, &mut list),
            Ok((0x10_0000, 0))
        );
        assert_eq!(
            build_prp_for_pages(&pages, 2, 0x20_0000, &mut list),
            Ok((0x10_0000, 0x10_1000))
        );
        assert_eq!(
            build_prp_for_pages(&pages, 4, 0x20_0000, &mut list),
            Ok((0x10_0000, 0x20_0000))
        );
        assert_eq!(&list[0..3], &[0x10_1000, 0x10_2000, 0x10_3000]);

        let bad = [0x10_0004u64];
        assert_eq!(
            build_prp_for_pages(&bad, 1, 0x20_0000, &mut list),
            Err(StorageError::UnalignedBuffer)
        );
    }
}
