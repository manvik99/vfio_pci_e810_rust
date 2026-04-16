//! Admin Queue ring management and command submission.
//!
//! The E810 firmware communicates via a pair of descriptor rings (ATQ = Admin
//! Transmit Queue, ARQ = Admin Receive Queue) in DMA memory.  This module
//! implements:
//!
//! * [`AqRingCtx`] — per-ring state (descriptor pointer, buffer pointer, indices).
//! * [`adminq_hw_init`] — writes the ring base addresses and lengths to BAR0
//!   registers, pre-populates the ARQ descriptors with buffer IOVAs, and verifies
//!   the ATQBAL readback.
//! * [`aq_send_cmd`] — posts a single Admin Queue command and polls for completion
//!   with a 2-second timeout, matching the C `aq_send_cmd()` exactly.

use crate::descriptor::*;
use crate::error::{DriverError, Result};
use crate::mmio::MmioRegion;
use crate::registers;

use std::time::Instant;

// =========================================================================
// AQ Ring Context
// =========================================================================

/// State for one Admin Queue ring (ATQ or ARQ).
pub struct AqRingCtx {
    /// Pointer to the descriptor ring in DMA memory.
    pub desc: *mut IceAqDesc,
    /// IOVA of the descriptor ring base.
    pub desc_iova: u64,
    /// Pointer to the data buffer region in DMA memory.
    pub buf: *mut u8,
    /// IOVA of the data buffer region base.
    pub buf_iova: u64,
    /// Number of descriptors in this ring.
    pub count: u16,
    /// Next descriptor index for the driver to use.
    pub next_to_use: u16,
}

// SAFETY: The raw pointers point to DMA memory at fixed virtual addresses.
unsafe impl Send for AqRingCtx {}
unsafe impl Sync for AqRingCtx {}

// =========================================================================
// Hardware initialization
// =========================================================================

/// Initialize the Admin Transmit and Receive Queues in hardware.
///
/// This zeroes the descriptor/buffer memory, pre-populates the ARQ descriptors
/// with buffer IOVAs (so firmware can write asynchronous events), programs the
/// BAR0 registers, and verifies the ATQBAL readback.
///
/// Matches the C `adminq_hw_init()` function.
pub fn adminq_hw_init(bar0: &MmioRegion, atq: &mut AqRingCtx, arq: &mut AqRingCtx) -> Result<()> {
    let aq_count = ICE_AQ_NUM_DESC as usize;

    // Zero descriptor and buffer memory
    unsafe {
        std::ptr::write_bytes(atq.desc, 0, aq_count);
        std::ptr::write_bytes(arq.desc, 0, aq_count);
        std::ptr::write_bytes(atq.buf, 0, aq_count * ICE_AQ_MAX_BUF_LEN);
        std::ptr::write_bytes(arq.buf, 0, aq_count * ICE_AQ_MAX_BUF_LEN);
    }

    // Pre-populate ARQ descriptors with buffer IOVAs
    for i in 0..aq_count {
        let desc = unsafe { &mut *arq.desc.add(i) };
        let buf_iova = arq.buf_iova + (i as u64) * ICE_AQ_MAX_BUF_LEN as u64;

        desc.flags = (ICE_AQ_FLAG_BUF | ICE_AQ_FLAG_LB).to_le();
        desc.datalen = (ICE_AQ_MAX_BUF_LEN as u16).to_le();
        let generic = unsafe { desc.params_as_mut::<IceAqcGeneric>() };
        generic.addr_high = ((buf_iova >> 32) as u32).to_le();
        generic.addr_low = ((buf_iova & 0xFFFF_FFFF) as u32).to_le();
    }

    // Program ATQ registers
    bar0.write32(registers::PF_FW_ATQH, 0);
    bar0.write32(registers::PF_FW_ATQT, 0);
    bar0.write32(
        registers::PF_FW_ATQLEN,
        ICE_AQ_NUM_DESC as u32 | registers::PF_FW_ATQLEN_ATQENABLE_M,
    );
    bar0.write32(
        registers::PF_FW_ATQBAL,
        (atq.desc_iova & 0xFFFF_FFFF) as u32,
    );
    bar0.write32(registers::PF_FW_ATQBAH, (atq.desc_iova >> 32) as u32);

    // Program ARQ registers
    bar0.write32(registers::PF_FW_ARQH, 0);
    bar0.write32(registers::PF_FW_ARQT, 0);
    bar0.write32(
        registers::PF_FW_ARQLEN,
        ICE_AQ_NUM_DESC as u32 | registers::PF_FW_ARQLEN_ARQENABLE_M,
    );
    bar0.write32(
        registers::PF_FW_ARQBAL,
        (arq.desc_iova & 0xFFFF_FFFF) as u32,
    );
    bar0.write32(registers::PF_FW_ARQBAH, (arq.desc_iova >> 32) as u32);

    // Arm the ARQ tail
    bar0.write32(registers::PF_FW_ARQT, ICE_AQ_NUM_DESC as u32 - 1);

    // Initialize software indices
    atq.next_to_use = 0;
    arq.next_to_use = 0;

    // Verify ATQBAL readback
    let readback = bar0.read32(registers::PF_FW_ATQBAL);
    let expected = (atq.desc_iova & 0xFFFF_FFFF) as u32;
    if readback != expected {
        return Err(DriverError::RegisterVerifyFailed {
            register: "ATQBAL",
            expected,
            actual: readback,
        });
    }

    Ok(())
}

// =========================================================================
// Command submission
// =========================================================================

/// Submit an Admin Queue command and poll for completion.
///
/// * `desc` — the command descriptor (modified in-place with the response on success).
/// * `buf` — optional data buffer for indirect commands.
/// * `buf_size` — size of the data buffer.
///
/// On success, `desc` is updated with the firmware response and `buf` (if provided)
/// contains the response data.
///
/// Matches the C `aq_send_cmd()` function with a 2-second timeout.
pub fn aq_send_cmd(
    bar0: &MmioRegion,
    atq: &mut AqRingCtx,
    desc: &mut IceAqDesc,
    buf: Option<&mut [u8]>,
) -> Result<()> {
    let timeout_ms: u64 = 2000;
    let ntu = atq.next_to_use;
    let next = (ntu + 1) % atq.count;

    // Check if queue is full
    let head = bar0.read32(registers::PF_FW_ATQH) & 0x3FF;
    if next == head as u16 {
        return Err(DriverError::AdminQueueFull);
    }

    // Copy descriptor to the ring
    let ring_desc = unsafe { &mut *atq.desc.add(ntu as usize) };
    *ring_desc = *desc;

    // If there's a data buffer, copy it and set up indirect addressing
    if let Some(buf_data) = buf.as_deref() {
        let buf_size = buf_data.len() as u16;
        let biova = atq.buf_iova + (ntu as u64) * ICE_AQ_MAX_BUF_LEN as u64;
        let ring_buf = unsafe {
            std::slice::from_raw_parts_mut(
                atq.buf.add(ntu as usize * ICE_AQ_MAX_BUF_LEN),
                ICE_AQ_MAX_BUF_LEN,
            )
        };
        ring_buf[..buf_data.len()].copy_from_slice(buf_data);

        let mut flags = u16::from_le(ring_desc.flags);
        flags |= ICE_AQ_FLAG_BUF;
        if buf_size > ICE_AQ_LG_BUF {
            flags |= ICE_AQ_FLAG_LB;
        }
        ring_desc.flags = flags.to_le();
        ring_desc.datalen = buf_size.to_le();

        let generic = unsafe { ring_desc.params_as_mut::<IceAqcGeneric>() };
        generic.addr_high = ((biova >> 32) as u32).to_le();
        generic.addr_low = ((biova & 0xFFFF_FFFF) as u32).to_le();
    }

    // Advance tail and ring doorbell
    atq.next_to_use = next;
    bar0.write32(registers::PF_FW_ATQT, atq.next_to_use as u32);
    // Flush with a read (matches C)
    let _ = bar0.read32(registers::PF_FW_ATQT);

    // Poll for completion with timeout
    let start = Instant::now();
    loop {
        let current_head = bar0.read32(registers::PF_FW_ATQH) & 0x3FF;
        if current_head == atq.next_to_use as u32 {
            break;
        }

        if start.elapsed().as_millis() as u64 >= timeout_ms {
            break;
        }

        // Sleep 100us between polls
        std::thread::sleep(std::time::Duration::from_micros(100));
    }

    // Check if completed
    let final_head = bar0.read32(registers::PF_FW_ATQH) & 0x3FF;
    if final_head != atq.next_to_use as u32 {
        let opcode = u16::from_le(desc.opcode);
        return Err(DriverError::AdminQueueTimeout {
            opcode,
            atqh: bar0.read32(registers::PF_FW_ATQH),
            atqlen: bar0.read32(registers::PF_FW_ATQLEN),
        });
    }

    // Copy response descriptor back
    *desc = *ring_desc;

    // Copy response buffer back
    if let Some(buf_data) = buf {
        let ring_buf = unsafe {
            std::slice::from_raw_parts(
                atq.buf.add(ntu as usize * ICE_AQ_MAX_BUF_LEN),
                ICE_AQ_MAX_BUF_LEN,
            )
        };
        let copy_sz = (u16::from_le(desc.datalen) as usize).min(buf_data.len());
        buf_data[..copy_sz].copy_from_slice(&ring_buf[..copy_sz]);
    }

    // Check return value
    let retval = u16::from_le(desc.retval);
    if retval != 0 {
        let opcode = u16::from_le(desc.opcode);
        return Err(DriverError::AdminQueueCmd { opcode, retval });
    }

    Ok(())
}
