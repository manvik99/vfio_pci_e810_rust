//! Rx descriptor ring management and queue setup.
//!
//! This module implements the Rx (receive) data path for the E810:
//!
//! * **Queue context programming** — [`setup_and_enable_rxq`] packs an
//!   [`IceRlanCtx`] into hardware bitfield format, writes it to the queue context
//!   registers, programs the flex descriptor type via `QRXFLXP_CNTXT`, and enables
//!   the queue via `QRX_CTRL`.
//!
//! * **Descriptor polling** — [`poll_one_rx_desc`] scans the ring for a completed
//!   descriptor (DD bit set), validates status bits, and returns the index + length.
//!
//! * **Descriptor rearming** — [`rearm_rx_desc`] resets a descriptor to the "read"
//!   format with the buffer IOVA, bumps `QRX_TAIL`, and advances `rx_ntc`.
//!
//! * **Packet copy-out** — [`poll_one_rx_packet`] wraps poll + copy + rearm for
//!   modes that need the packet data in a separate buffer (rx-listen).
//!
//! All functions take raw pointers/IOVAs from the DMA layout and an `MmioRegion`
//! reference for register access, matching the C implementation exactly.

use crate::context::{set_ctx_bits, RLAN_CTX_INFO};
use crate::descriptor::*;
use crate::error::{DriverError, Result};
use crate::mmio::MmioRegion;
use crate::registers;

use std::ptr;

// =========================================================================
// RxRing — mutable state for the Rx descriptor ring
// =========================================================================

/// Mutable Rx ring state, corresponding to the Rx-related fields of C `io_ring_ctx`.
pub struct RxRing {
    /// Pointer to the Rx descriptor ring in DMA memory.
    pub desc: *mut Ice32bRxFlexDesc,
    /// IOVA of the Rx descriptor ring base.
    pub desc_iova: u64,
    /// Pointer to the Rx packet buffer region in DMA memory.
    pub bufs: *mut u8,
    /// IOVA of the Rx packet buffer region base.
    pub bufs_iova: u64,
    /// Hardware queue ID (from PFLAN_RX_QALLOC).
    pub rxq_id: u16,
    /// Next descriptor index to check ("next to clean").
    pub rx_ntc: u16,
}

// SAFETY: The raw pointers point to DMA memory at fixed virtual addresses.
unsafe impl Send for RxRing {}
unsafe impl Sync for RxRing {}

impl RxRing {
    /// Create a new `RxRing` from DMA layout pointers.
    pub fn new(
        desc: *mut Ice32bRxFlexDesc,
        desc_iova: u64,
        bufs: *mut u8,
        bufs_iova: u64,
        rxq_id: u16,
    ) -> Self {
        Self {
            desc,
            desc_iova,
            bufs,
            bufs_iova,
            rxq_id,
            rx_ntc: 0,
        }
    }
}

// =========================================================================
// Queue setup
// =========================================================================

/// Poll QRX_CTRL until the QENA_REQ and QENA_STAT bits agree.
///
/// Returns the final register value on success, or an error after 2000 iterations
/// (20 ms total).  Matches the C `wait_rxq_ready()`.
fn wait_rxq_ready(bar0: &MmioRegion, rxq: u16) -> Result<u32> {
    for _ in 0..2000 {
        let qrx_ctrl = bar0.read32(registers::qrx_ctrl(rxq as u32));
        let qena_req = qrx_ctrl & registers::QRX_CTRL_QENA_REQ_M;
        let qena_stat = qrx_ctrl & registers::QRX_CTRL_QENA_STAT_M;
        // Both zero or both non-zero → bits agree
        if (qena_req != 0) == (qena_stat != 0) {
            return Ok(qrx_ctrl);
        }
        std::thread::sleep(std::time::Duration::from_micros(10));
    }
    Err(DriverError::RxQueueEnableTimeout { queue: rxq })
}

/// Program the Rx queue context, enable the queue, and arm all descriptors.
///
/// Matches the C `setup_and_enable_rxq()` function exactly.
///
/// # Safety
///
/// The `ring.desc` and `ring.bufs` pointers must be valid and point to
/// DMA-mapped memory of the correct sizes.
pub fn setup_and_enable_rxq(bar0: &MmioRegion, ring: &mut RxRing) -> Result<()> {
    let q = ring.rxq_id as u32;
    let desc_count = ICE_RX_DESC_COUNT as usize;
    let buf_size = ICE_RX_BUF_SIZE as usize;

    // Zero descriptor and buffer memory
    unsafe {
        ptr::write_bytes(ring.desc, 0, desc_count);
        ptr::write_bytes(ring.bufs, 0, desc_count * buf_size);
    }

    // Pre-populate all descriptors with buffer IOVAs (read format)
    for i in 0..desc_count {
        let biova = ring.bufs_iova + (i as u64) * buf_size as u64;
        let rxd = unsafe { &mut *ring.desc.add(i) };
        rxd.read = RxFlexDescRead {
            pkt_addr: biova.to_le(),
            hdr_addr: 0,
            rsvd1: 0,
            rsvd2: 0,
        };
    }

    // Build Rx LAN context
    let rlan = IceRlanCtx {
        head: 0,
        cpuid: 0,
        base: ring.desc_iova >> 7,
        qlen: ICE_RX_DESC_COUNT,
        dbuf: ICE_RX_BUF_SIZE >> ICE_RLAN_CTX_DBUF_S as u16,
        hbuf: 0,
        dtype: ICE_RX_DTYPE_NO_SPLIT,
        dsize: 1,
        crcstrip: 1,
        l2tsel: 1,
        hsplit_0: 0,
        hsplit_1: 0,
        showiv: 1,
        rxmax: ICE_RX_BUF_SIZE as u32,
        tphrdesc_ena: 0,
        tphwdesc_ena: 0,
        tphdata_ena: 0,
        tphhead_ena: 0,
        lrxqthresh: 1,
        prefena: 1,
    };

    // Program QRXFLXP_CNTXT — set flex descriptor type to NIC (RXDID=2, PRIO=3)
    let mut reg = bar0.read32(registers::qrxflxp_cntxt(q));
    reg &= !registers::QRXFLXP_CNTXT_RXDID_IDX_M;
    reg |= (ICE_RXDID_FLEX_NIC << registers::QRXFLXP_CNTXT_RXDID_IDX_S)
        & registers::QRXFLXP_CNTXT_RXDID_IDX_M;
    reg &= !registers::QRXFLXP_CNTXT_RXDID_PRIO_M;
    reg |= (0x03 << registers::QRXFLXP_CNTXT_RXDID_PRIO_S) & registers::QRXFLXP_CNTXT_RXDID_PRIO_M;
    bar0.write32(registers::qrxflxp_cntxt(q), reg);

    // Pack context into hardware bitfield format and write to QRX_CONTEXT registers
    let mut ctx_buf = [0u8; ICE_RXQ_CTX_SIZE_DWORDS * 4];
    unsafe {
        set_ctx_bits(
            &rlan as *const IceRlanCtx as *const u8,
            &mut ctx_buf,
            RLAN_CTX_INFO,
        );
    }
    for i in 0..ICE_RXQ_CTX_SIZE_DWORDS {
        let mut v: u32 = 0;
        unsafe {
            ptr::copy_nonoverlapping(
                ctx_buf.as_ptr().add(i * 4),
                &mut v as *mut u32 as *mut u8,
                4,
            );
        }
        bar0.write32(registers::qrx_context(i as u32, q), v);
    }

    // Wait for queue to be ready, then enable it
    let mut ctrl = wait_rxq_ready(bar0, ring.rxq_id)?;

    if ctrl & registers::QRX_CTRL_QENA_STAT_M == 0 {
        ctrl |= registers::QRX_CTRL_QENA_REQ_M;
        bar0.write32(registers::qrx_ctrl(q), ctrl);
        ctrl = wait_rxq_ready(bar0, ring.rxq_id)?;
        if ctrl & registers::QRX_CTRL_QENA_STAT_M == 0 {
            return Err(DriverError::RxQueueEnableTimeout { queue: ring.rxq_id });
        }
    }

    // Initialize software state and arm the tail
    ring.rx_ntc = 0;
    bar0.write32(registers::qrx_tail(q), ICE_RX_DESC_COUNT as u32 - 1);

    Ok(())
}

// =========================================================================
// Descriptor polling
// =========================================================================

/// Result of polling a single Rx descriptor.
pub enum RxPollResult {
    /// A valid packet was found at the given ring index with the given length.
    Packet { index: u16, len: u16 },
    /// No completed descriptor found (ring is empty).
    Empty,
}

/// Scan the Rx ring for a completed descriptor (DD bit set).
///
/// Returns `Ok(RxPollResult::Packet { .. })` if a valid completed descriptor is found,
/// `Ok(RxPollResult::Empty)` if none are ready, or `Err(DriverError::RxDescriptorError)`
/// if a descriptor has error bits set.
///
/// On error, the faulty descriptor is automatically rearmed.
///
/// Matches the C `poll_one_rx_desc()`.
pub fn poll_one_rx_desc(bar0: &MmioRegion, ring: &mut RxRing) -> Result<RxPollResult> {
    let desc_count = ICE_RX_DESC_COUNT;

    for n in 0..desc_count {
        let idx = (ring.rx_ntc + n) % desc_count;
        let rxd = unsafe { &*ring.desc.add(idx as usize) };
        let wb = unsafe { rxd.wb };
        let status0 = u16::from_le(wb.status_error0);

        // Check DD (descriptor done) bit
        if status0 & (1 << ICE_RX_FLEX_DESC_STATUS0_DD_S) == 0 {
            continue;
        }

        let pkt_len = u16::from_le(wb.pkt_len) & ICE_RX_FLX_DESC_PKT_LEN_M;

        // Validate: must have EOF, no RXE, non-zero length
        let has_eof = status0 & (1 << ICE_RX_FLEX_DESC_STATUS0_EOF_S) != 0;
        let has_rxe = status0 & (1 << ICE_RX_FLEX_DESC_STATUS0_RXE_S) != 0;

        if !has_eof || has_rxe || pkt_len == 0 {
            log::error!(
                "[vfio_pci_e810_rust] rx descriptor error idx={} status0=0x{:04x} pkt_len={}",
                idx,
                status0,
                pkt_len
            );
            rearm_rx_desc(bar0, ring, idx);
            return Err(DriverError::RxDescriptorError {
                index: idx,
                status0,
                pkt_len,
            });
        }

        return Ok(RxPollResult::Packet {
            index: idx,
            len: pkt_len,
        });
    }

    Ok(RxPollResult::Empty)
}

// =========================================================================
// Descriptor rearm
// =========================================================================

/// Reset a completed descriptor back to "read" format and advance the ring.
///
/// Writes the buffer IOVA back into the descriptor, updates QRX_TAIL, and
/// advances `rx_ntc`.  Matches the C `rearm_rx_desc()`.
pub fn rearm_rx_desc(bar0: &MmioRegion, ring: &mut RxRing, idx: u16) {
    let biova = ring.bufs_iova + (idx as u64) * ICE_RX_BUF_SIZE as u64;
    let rxd = unsafe { &mut *ring.desc.add(idx as usize) };
    rxd.read = RxFlexDescRead {
        pkt_addr: biova.to_le(),
        hdr_addr: 0,
        rsvd1: 0,
        rsvd2: 0,
    };

    bar0.write32(registers::qrx_tail(ring.rxq_id as u32), idx as u32);
    ring.rx_ntc = (idx + 1) % ICE_RX_DESC_COUNT;
}

/// Reset a completed descriptor back to "read" format and update QRX_TAIL,
/// but do **not** advance `rx_ntc`.
///
/// Used by the deferred-rearm path in rx-reflect, where `rx_ntc` is advanced
/// at consume time (when the descriptor is handed to TX) rather than at rearm
/// time (when TX completes and the RX buffer can be recycled).
pub fn rearm_rx_desc_no_advance(bar0: &MmioRegion, ring: &RxRing, idx: u16) {
    let biova = ring.bufs_iova + (idx as u64) * ICE_RX_BUF_SIZE as u64;
    let rxd = unsafe { &mut *ring.desc.add(idx as usize) };
    rxd.read = RxFlexDescRead {
        pkt_addr: biova.to_le(),
        hdr_addr: 0,
        rsvd1: 0,
        rsvd2: 0,
    };

    bar0.write32(registers::qrx_tail(ring.rxq_id as u32), idx as u32);
}

// =========================================================================
// Packet copy-out
// =========================================================================

/// Poll for one Rx packet and copy it into the provided buffer.
///
/// Returns `Ok(Some(len))` if a packet was received, `Ok(None)` if the ring is
/// empty, or `Err` on descriptor error.  The descriptor is automatically rearmed.
///
/// Matches the C `poll_one_rx_packet()`.
pub fn poll_one_rx_packet(
    bar0: &MmioRegion,
    ring: &mut RxRing,
    out: &mut [u8],
) -> Result<Option<u16>> {
    match poll_one_rx_desc(bar0, ring)? {
        RxPollResult::Packet { index, len } => {
            let copy_len = (len as usize).min(out.len());
            let src = unsafe {
                std::slice::from_raw_parts(
                    ring.bufs.add(index as usize * ICE_RX_BUF_SIZE as usize),
                    copy_len,
                )
            };
            out[..copy_len].copy_from_slice(src);
            rearm_rx_desc(bar0, ring, index);
            Ok(Some(len))
        }
        RxPollResult::Empty => Ok(None),
    }
}

// =========================================================================
// Rx buffer access (zero-copy path for rx-reflect)
// =========================================================================

/// Get a read-only slice of the Rx packet buffer for a given descriptor index.
///
/// Used by rx-reflect to pass the packet data directly to the Tx path without
/// copying.
///
/// # Safety
///
/// The caller must ensure the descriptor at `idx` has been completed by hardware
/// (DD bit set) before accessing the buffer contents.
pub unsafe fn rx_buf_slice(ring: &RxRing, idx: u16, len: u16) -> &[u8] {
    let ptr = ring.bufs.add(idx as usize * ICE_RX_BUF_SIZE as usize);
    std::slice::from_raw_parts(ptr, len as usize)
}

// =========================================================================
// Debug helpers
// =========================================================================

/// Dump a snapshot of the first 8 Rx descriptors (from rx_ntc) for debugging.
///
/// Matches the C `dump_rx_desc_snapshot()`.
pub fn dump_rx_desc_snapshot(ring: &RxRing) {
    for i in 0..8u16 {
        let idx = (ring.rx_ntc + i) % ICE_RX_DESC_COUNT;
        let rxd = unsafe { &*ring.desc.add(idx as usize) };
        let wb = unsafe { rxd.wb };
        let status0 = u16::from_le(wb.status_error0);
        let pkt_len = u16::from_le(wb.pkt_len) & ICE_RX_FLX_DESC_PKT_LEN_M;
        log::warn!(
            "[vfio_pci_e810_rust] rxdesc[{}] rxdid={} status0=0x{:04x} pkt_len={}",
            idx,
            wb.rxdid,
            status0,
            pkt_len
        );
    }
}

/// Dump MDD event detection registers.
///
/// Matches the C `dump_mdet_regs()`.
pub fn dump_mdet_regs(bar0: &MmioRegion) {
    let gl_tx_tclan = bar0.read32(registers::GL_MDET_TX_TCLAN);
    let gl_tx_pqm = bar0.read32(registers::GL_MDET_TX_PQM);
    let gl_rx = bar0.read32(registers::GL_MDET_RX);
    let pf_tx_tclan = bar0.read32(registers::PF_MDET_TX_TCLAN);
    let pf_tx_pqm = bar0.read32(registers::PF_MDET_TX_PQM);
    let pf_rx = bar0.read32(registers::PF_MDET_RX);

    if gl_tx_tclan & registers::GL_MDET_TX_TCLAN_VALID_M != 0 {
        log::warn!("[vfio_pci_e810_rust] GL_MDET_TX_TCLAN=0x{:08x}", gl_tx_tclan);
    }
    if gl_tx_pqm & registers::GL_MDET_TX_PQM_VALID_M != 0 {
        log::warn!("[vfio_pci_e810_rust] GL_MDET_TX_PQM=0x{:08x}", gl_tx_pqm);
    }
    if gl_rx & registers::GL_MDET_RX_VALID_M != 0 {
        log::warn!("[vfio_pci_e810_rust] GL_MDET_RX=0x{:08x}", gl_rx);
    }
    if pf_tx_tclan & registers::PF_MDET_TX_TCLAN_VALID_M != 0 {
        log::warn!("[vfio_pci_e810_rust] PF_MDET_TX_TCLAN=0x{:08x}", pf_tx_tclan);
    }
    if pf_tx_pqm & registers::PF_MDET_TX_PQM_VALID_M != 0 {
        log::warn!("[vfio_pci_e810_rust] PF_MDET_TX_PQM=0x{:08x}", pf_tx_pqm);
    }
    if pf_rx & registers::PF_MDET_RX_VALID_M != 0 {
        log::warn!("[vfio_pci_e810_rust] PF_MDET_RX=0x{:08x}", pf_rx);
    }
}
