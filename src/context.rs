//! Hardware queue context bit-packing for the Intel E810.
//!
//! The E810 programs Rx and Tx queue contexts by packing C struct fields into a
//! dense bitfield format and writing them to MMIO context registers.  This module
//! provides the [`set_ctx_bits`] function and the context element descriptor tables
//! [`RLAN_CTX_INFO`] and [`TLAN_CTX_INFO`] that mirror the C `ice_ctx_ele` arrays
//! exactly.
//!
//! # How it works
//!
//! Each [`CtxEle`] entry describes one field: its byte offset within the source
//! struct, its native size (1/2/4/8 bytes), the number of valid bits (`width`),
//! and the starting bit position in the packed context buffer (`lsb`).
//!
//! [`set_ctx_bits`] iterates the table, extracts the source value via `memcpy`
//! (emulated with `ptr::copy_nonoverlapping`), and writes each bit into the
//! destination buffer at the specified LSB position.  This matches the C
//! `set_ctx_bits()` function in `main.c` bit-for-bit.

use std::mem;

/// Describes one field for context bit-packing.
///
/// Mirrors the C `struct ice_ctx_ele`.
#[derive(Clone, Copy)]
pub struct CtxEle {
    /// Byte offset of the field within the source struct.
    pub offset: u16,
    /// `sizeof()` of the field in the source struct (1, 2, 4, or 8).
    pub size_of: u16,
    /// Number of bits to pack from this field.
    pub width: u16,
    /// Bit position (least significant bit) in the destination context buffer.
    pub lsb: u16,
}

/// Sentinel value: a zero-width entry terminates the context table.
impl CtxEle {
    pub const fn terminator() -> Self {
        Self {
            offset: 0,
            size_of: 0,
            width: 0,
            lsb: 0,
        }
    }
}

// ---------------------------------------------------------------------------
// Rx LAN context table — mirrors C `rlan_ctx_info[]`
// ---------------------------------------------------------------------------

/// Compile-time helper matching the C `ICE_CTX_STORE` macro.
///
/// Because Rust doesn't have `offsetof` in const context for arbitrary structs,
/// we hard-code the byte offsets.  These have been verified against
/// `std::mem::offset_of!` (stabilized in Rust 1.77) in the test module below.
macro_rules! ctx_store {
    ($offset:expr, $size_of:expr, $width:expr, $lsb:expr) => {
        CtxEle {
            offset: $offset,
            size_of: $size_of,
            width: $width,
            lsb: $lsb,
        }
    };
}

/// Context element table for [`IceRlanCtx`](crate::descriptor::IceRlanCtx).
///
/// Matches C `rlan_ctx_info[]` in `main.c` line-for-line.
pub static RLAN_CTX_INFO: &[CtxEle] = &[
    // field              offset  size_of  width  lsb
    ctx_store!(0, 2, 13, 0),    // head
    ctx_store!(2, 2, 8, 13),    // cpuid
    ctx_store!(8, 8, 57, 32),   // base (u64, offset 8 due to alignment padding after cpuid u16)
    ctx_store!(16, 2, 13, 89),  // qlen
    ctx_store!(18, 2, 7, 102),  // dbuf
    ctx_store!(20, 2, 5, 109),  // hbuf
    ctx_store!(22, 1, 2, 114),  // dtype
    ctx_store!(23, 1, 1, 116),  // dsize
    ctx_store!(24, 1, 1, 117),  // crcstrip
    ctx_store!(25, 1, 1, 119),  // l2tsel
    ctx_store!(26, 1, 4, 120),  // hsplit_0
    ctx_store!(27, 1, 2, 124),  // hsplit_1
    ctx_store!(28, 1, 1, 127),  // showiv
    ctx_store!(32, 4, 14, 174), // rxmax (u32, aligned to offset 32)
    ctx_store!(36, 1, 1, 193),  // tphrdesc_ena
    ctx_store!(37, 1, 1, 194),  // tphwdesc_ena
    ctx_store!(38, 1, 1, 195),  // tphdata_ena
    ctx_store!(39, 1, 1, 196),  // tphhead_ena
    ctx_store!(40, 2, 3, 198),  // lrxqthresh
    ctx_store!(42, 1, 1, 201),  // prefena
    CtxEle::terminator(),
];

/// Context element table for [`IceTlanCtx`](crate::descriptor::IceTlanCtx).
///
/// Matches C `tlan_ctx_info[]` in `main.c` line-for-line.
pub static TLAN_CTX_INFO: &[CtxEle] = &[
    // field                      offset  size_of  width  lsb
    ctx_store!(0, 8, 57, 0),     // base (u64)
    ctx_store!(8, 1, 3, 57),     // port_num
    ctx_store!(10, 2, 5, 60),    // cgd_num (u16, offset 10 due to padding after u8)
    ctx_store!(12, 1, 3, 65),    // pf_num
    ctx_store!(14, 2, 10, 68),   // vmvf_num (u16, offset 14 after u8 pf_num + padding)
    ctx_store!(16, 1, 2, 78),    // vmvf_type
    ctx_store!(18, 2, 10, 80),   // src_vsi
    ctx_store!(20, 1, 1, 90),    // tsyn_ena
    ctx_store!(21, 1, 1, 91),    // internal_usage_flag
    ctx_store!(22, 1, 1, 92),    // alt_vlan
    ctx_store!(24, 2, 8, 93),    // cpuid (u16, offset 24 after alt_vlan+padding)
    ctx_store!(26, 1, 1, 101),   // wb_mode
    ctx_store!(27, 1, 1, 102),   // tphrd_desc
    ctx_store!(28, 1, 1, 103),   // tphrd
    ctx_store!(29, 1, 1, 104),   // tphwr_desc
    ctx_store!(30, 2, 9, 105),   // cmpq_id
    ctx_store!(32, 2, 14, 114),  // qnum_in_func
    ctx_store!(34, 1, 1, 128),   // itr_notification_mode
    ctx_store!(35, 1, 6, 129),   // adjust_prof_id
    ctx_store!(36, 4, 13, 135),  // qlen (u32, offset 36 after u8+padding)
    ctx_store!(40, 1, 4, 148),   // quanta_prof_idx
    ctx_store!(41, 1, 1, 152),   // tso_ena
    ctx_store!(42, 2, 11, 153),  // tso_qnum
    ctx_store!(44, 1, 1, 164),   // legacy_int
    ctx_store!(45, 1, 1, 165),   // drop_ena
    ctx_store!(46, 1, 2, 166),   // cache_prof_idx
    ctx_store!(47, 1, 3, 168),   // pkt_shaper_prof_idx
    ctx_store!(48, 1, 122, 171), // int_q_state
    CtxEle::terminator(),
];

/// Pack fields from a source struct into a hardware context bitfield buffer.
///
/// This is the Rust equivalent of the C `set_ctx_bits()` function.
///
/// # Arguments
///
/// * `src_ctx` — pointer to the source struct (e.g. `&IceRlanCtx as *const _ as *const u8`)
/// * `dest_ctx` — mutable slice of the destination packed buffer (e.g. 32 bytes for Rx context)
/// * `ce_info` — the context element table (e.g. [`RLAN_CTX_INFO`])
///
/// # Safety
///
/// The caller must ensure:
/// * `src_ctx` is a valid pointer to a struct whose layout matches the `ce_info` table
///   (correct offsets and field sizes).
/// * `dest_ctx` is large enough to hold all bits described by `ce_info`.
pub unsafe fn set_ctx_bits(src_ctx: *const u8, dest_ctx: &mut [u8], ce_info: &[CtxEle]) {
    for ce in ce_info {
        // Terminator
        if ce.width == 0 {
            break;
        }

        // Sanity: skip if the field is wider than its storage
        if ce.width > ce.size_of * 8 {
            continue;
        }

        // Read the source value (up to 8 bytes) via a little-endian copy.
        // The C code does `memcpy(&v, src_ctx + offset, size_of)` which on
        // little-endian x86 gives us the native integer value directly.
        let mut v: u64 = 0;
        std::ptr::copy_nonoverlapping(
            src_ctx.add(ce.offset as usize),
            &mut v as *mut u64 as *mut u8,
            mem::size_of_val(&v).min(ce.size_of as usize),
        );

        // Write each bit from v into the destination bitfield
        for bit in 0..ce.width {
            let dst_bit = (ce.lsb + bit) as usize;
            let dst_byte = &mut dest_ctx[dst_bit / 8];
            let dst_mask: u8 = 1u8 << (dst_bit % 8);
            if v & (1u64 << bit) != 0 {
                *dst_byte |= dst_mask;
            } else {
                *dst_byte &= !dst_mask;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::descriptor::{IceRlanCtx, IceTlanCtx};

    /// Verify that the byte offsets in `RLAN_CTX_INFO` match the actual struct layout.
    #[test]
    fn rlan_ctx_offsets() {
        // Use mem::offset_of! (stable since 1.77) to verify each entry.
        // If this test fails, the ctx_store! offsets need updating.
        let offsets: Vec<u16> = RLAN_CTX_INFO
            .iter()
            .filter(|e| e.width > 0)
            .map(|e| e.offset)
            .collect();

        let expected = vec![
            mem::offset_of!(IceRlanCtx, head) as u16,
            mem::offset_of!(IceRlanCtx, cpuid) as u16,
            mem::offset_of!(IceRlanCtx, base) as u16,
            mem::offset_of!(IceRlanCtx, qlen) as u16,
            mem::offset_of!(IceRlanCtx, dbuf) as u16,
            mem::offset_of!(IceRlanCtx, hbuf) as u16,
            mem::offset_of!(IceRlanCtx, dtype) as u16,
            mem::offset_of!(IceRlanCtx, dsize) as u16,
            mem::offset_of!(IceRlanCtx, crcstrip) as u16,
            mem::offset_of!(IceRlanCtx, l2tsel) as u16,
            mem::offset_of!(IceRlanCtx, hsplit_0) as u16,
            mem::offset_of!(IceRlanCtx, hsplit_1) as u16,
            mem::offset_of!(IceRlanCtx, showiv) as u16,
            mem::offset_of!(IceRlanCtx, rxmax) as u16,
            mem::offset_of!(IceRlanCtx, tphrdesc_ena) as u16,
            mem::offset_of!(IceRlanCtx, tphwdesc_ena) as u16,
            mem::offset_of!(IceRlanCtx, tphdata_ena) as u16,
            mem::offset_of!(IceRlanCtx, tphhead_ena) as u16,
            mem::offset_of!(IceRlanCtx, lrxqthresh) as u16,
            mem::offset_of!(IceRlanCtx, prefena) as u16,
        ];

        assert_eq!(
            offsets, expected,
            "RLAN_CTX_INFO offsets do not match struct layout"
        );
    }

    /// Verify that the byte offsets in `TLAN_CTX_INFO` match the actual struct layout.
    #[test]
    fn tlan_ctx_offsets() {
        let offsets: Vec<u16> = TLAN_CTX_INFO
            .iter()
            .filter(|e| e.width > 0)
            .map(|e| e.offset)
            .collect();

        let expected = vec![
            mem::offset_of!(IceTlanCtx, base) as u16,
            mem::offset_of!(IceTlanCtx, port_num) as u16,
            mem::offset_of!(IceTlanCtx, cgd_num) as u16,
            mem::offset_of!(IceTlanCtx, pf_num) as u16,
            mem::offset_of!(IceTlanCtx, vmvf_num) as u16,
            mem::offset_of!(IceTlanCtx, vmvf_type) as u16,
            mem::offset_of!(IceTlanCtx, src_vsi) as u16,
            mem::offset_of!(IceTlanCtx, tsyn_ena) as u16,
            mem::offset_of!(IceTlanCtx, internal_usage_flag) as u16,
            mem::offset_of!(IceTlanCtx, alt_vlan) as u16,
            mem::offset_of!(IceTlanCtx, cpuid) as u16,
            mem::offset_of!(IceTlanCtx, wb_mode) as u16,
            mem::offset_of!(IceTlanCtx, tphrd_desc) as u16,
            mem::offset_of!(IceTlanCtx, tphrd) as u16,
            mem::offset_of!(IceTlanCtx, tphwr_desc) as u16,
            mem::offset_of!(IceTlanCtx, cmpq_id) as u16,
            mem::offset_of!(IceTlanCtx, qnum_in_func) as u16,
            mem::offset_of!(IceTlanCtx, itr_notification_mode) as u16,
            mem::offset_of!(IceTlanCtx, adjust_prof_id) as u16,
            mem::offset_of!(IceTlanCtx, qlen) as u16,
            mem::offset_of!(IceTlanCtx, quanta_prof_idx) as u16,
            mem::offset_of!(IceTlanCtx, tso_ena) as u16,
            mem::offset_of!(IceTlanCtx, tso_qnum) as u16,
            mem::offset_of!(IceTlanCtx, legacy_int) as u16,
            mem::offset_of!(IceTlanCtx, drop_ena) as u16,
            mem::offset_of!(IceTlanCtx, cache_prof_idx) as u16,
            mem::offset_of!(IceTlanCtx, pkt_shaper_prof_idx) as u16,
            mem::offset_of!(IceTlanCtx, int_q_state) as u16,
        ];

        assert_eq!(
            offsets, expected,
            "TLAN_CTX_INFO offsets do not match struct layout"
        );
    }
}
