//! Tx descriptor ring management and packet enqueue.
//!
//! This module implements the Tx (transmit) data path for the E810:
//!
//! * **Ring initialization** — [`TxqCtx::init`] zeros all descriptors and resets
//!   software ring pointers (next-to-use, next-to-clean, free count, RS counter).
//!
//! * **Free descriptor tracking** — [`TxqCtx::update_free`] reads `QTX_COMM_HEAD`
//!   from hardware and recomputes the number of free descriptors.
//!
//! * **Packet enqueue** — [`TxqCtx::try_enqueue`] copies (or references) a packet
//!   into the per-descriptor packet buffer, builds a data descriptor with EOP and
//!   optional RS bits, issues a memory barrier, and advances the ring.
//!
//! * **Doorbell** — [`TxqCtx::ring_doorbell`] writes `QTX_COMM_DBELL` to notify HW.
//!
//! * **Drain** — [`TxqCtx::wait_drain`] polls until all enqueued descriptors have
//!   been processed by hardware or a timeout elapses.
//!
//! All functions match the corresponding C implementation exactly.

use crate::descriptor::*;
use crate::mmio::MmioRegion;
use crate::registers;

use std::ptr;
use std::sync::atomic::{self, Ordering};

// =========================================================================
// TxqCtx — per-queue mutable Tx ring state
// =========================================================================

/// Per-Tx-queue context, corresponding to the C `struct txq_ctx`.
///
/// Each field mirrors the C struct exactly:
///
/// | C field              | Rust field        |
/// |----------------------|-------------------|
/// | `txq_id`             | `txq_id`          |
/// | `desc_count`         | `desc_count`      |
/// | `tx_desc`            | `desc`            |
/// | `tx_desc_iova`       | `desc_iova`       |
/// | `tx_pkt_bufs`        | `pkt_bufs`        |
/// | `tx_pkt_iova`        | `pkt_iova`        |
/// | `tx_next_to_use`     | `ntu`             |
/// | `tx_next_to_clean`   | `ntc`             |
/// | `tx_free`            | `free`            |
/// | `tx_pkts_since_rs`   | `pkts_since_rs`   |
pub struct TxqCtx {
    /// Hardware queue ID (assigned from PFLAN_TX_QALLOC range).
    pub txq_id: u16,
    /// Number of descriptors in this ring.
    pub desc_count: u16,
    /// Pointer to the Tx descriptor ring in DMA memory.
    pub desc: *mut IceTxDesc,
    /// IOVA of the Tx descriptor ring base.
    pub desc_iova: u64,
    /// Pointer to the per-descriptor packet buffer region in DMA memory.
    pub pkt_bufs: *mut u8,
    /// IOVA of the packet buffer region base.
    pub pkt_iova: u64,
    /// Next descriptor index to use ("next to use").
    pub ntu: u16,
    /// Next descriptor index to clean ("next to clean", tracks HW head).
    pub ntc: u16,
    /// Number of free descriptors available for enqueue.
    pub free: u16,
    /// Packets enqueued since the last RS (report status) bit was set.
    pub pkts_since_rs: u16,
}

// SAFETY: The raw pointers point to DMA memory at fixed virtual addresses.
unsafe impl Send for TxqCtx {}
unsafe impl Sync for TxqCtx {}

impl TxqCtx {
    /// Create a new `TxqCtx` from DMA layout pointers.
    ///
    /// The ring is not initialized — call [`init`](Self::init) before use.
    pub fn new(
        txq_id: u16,
        desc_count: u16,
        desc: *mut IceTxDesc,
        desc_iova: u64,
        pkt_bufs: *mut u8,
        pkt_iova: u64,
    ) -> Self {
        Self {
            txq_id,
            desc_count,
            desc,
            desc_iova,
            pkt_bufs,
            pkt_iova,
            ntu: 0,
            ntc: 0,
            free: 0,
            pkts_since_rs: 0,
        }
    }

    /// Zero all descriptors and reset software ring state.
    ///
    /// Matches the C `tx_ring_init()` logic for a single queue.
    pub fn init(&mut self) {
        unsafe {
            ptr::write_bytes(self.desc, 0, self.desc_count as usize);
        }
        self.ntu = 0;
        self.ntc = 0;
        self.free = self.desc_count - 1;
        self.pkts_since_rs = 0;
    }

    /// Read `QTX_COMM_HEAD` and recompute the free descriptor count.
    ///
    /// Matches the C `tx_update_free()`.
    pub fn update_free(&mut self, bar0: &MmioRegion) {
        let mut head = (bar0.read32(registers::qtx_comm_head(self.txq_id as u32)) & 0x1FFF) as u16;
        let ntu = self.ntu;

        if head >= self.desc_count {
            head = head % self.desc_count;
        }
        self.ntc = head;

        let used = if ntu >= head {
            ntu - head
        } else {
            self.desc_count - (head - ntu)
        };

        self.free = self.desc_count - used - 1;
    }

    /// Attempt to enqueue one packet onto the Tx ring.
    ///
    /// # Arguments
    ///
    /// * `bar0` — MMIO region for reading `QTX_COMM_HEAD` if the ring appears full.
    /// * `pkt` — packet data to transmit.
    /// * `len` — frame length (must be <= `ICE_TX_PKT_BUF_SIZE`).
    /// * `copy` — if `true`, copy `pkt[..len]` into the per-descriptor buffer.
    ///   Set to `false` in bench mode where packets are pre-copied.
    /// * `dst_mac` — if `Some`, overwrite bytes `[0..6]` of the buffer with this MAC.
    /// * `src_mac` — if `Some`, overwrite bytes `[6..12]` of the buffer with this MAC.
    ///
    /// # Returns
    ///
    /// * `Ok(TxEnqueueResult::Enqueued)` — packet was placed on the ring.
    /// * `Ok(TxEnqueueResult::RingFull)` — no free descriptors (try again after
    ///   [`update_free`](Self::update_free)).
    /// * `Err(DriverError::TxPacketInvalid)` — `len` exceeds buffer size or is
    ///   too short for MAC overwrite.
    ///
    /// Matches the C `tx_try_enqueue()` (return 0/1/-1).
    pub fn try_enqueue(
        &mut self,
        bar0: &MmioRegion,
        pkt: &[u8],
        len: u16,
        copy: bool,
        dst_mac: Option<&[u8; ETHER_ADDR_LEN]>,
        src_mac: Option<&[u8; ETHER_ADDR_LEN]>,
    ) -> TxEnqueueResult {
        if len > ICE_TX_PKT_BUF_SIZE {
            return TxEnqueueResult::Invalid;
        }

        if self.free == 0 {
            self.update_free(bar0);
            if self.free == 0 {
                return TxEnqueueResult::RingFull;
            }
        }

        let idx = self.ntu;
        let buf = unsafe {
            self.pkt_bufs
                .add(idx as usize * ICE_TX_PKT_BUF_SIZE as usize)
        };

        if copy && len > 0 {
            unsafe {
                ptr::copy_nonoverlapping(pkt.as_ptr(), buf, len as usize);
            }
        }

        // MAC overwrite requires at least 12 bytes
        if (dst_mac.is_some() || src_mac.is_some()) && (len as usize) < 2 * ETHER_ADDR_LEN {
            return TxEnqueueResult::Invalid;
        }
        if let Some(dst) = dst_mac {
            unsafe {
                ptr::copy_nonoverlapping(dst.as_ptr(), buf, ETHER_ADDR_LEN);
            }
        }
        if let Some(src) = src_mac {
            unsafe {
                ptr::copy_nonoverlapping(src.as_ptr(), buf.add(ETHER_ADDR_LEN), ETHER_ADDR_LEN);
            }
        }

        // RS threshold: set RS bit every TX_RS_THRESH packets
        self.pkts_since_rs += 1;
        let mut cmd = ICE_TX_DESC_CMD_EOP;
        if self.pkts_since_rs >= TX_RS_THRESH {
            cmd |= ICE_TX_DESC_CMD_RS;
            self.pkts_since_rs = 0;
        }

        // Build the descriptor
        let txd = unsafe { &mut *self.desc.add(idx as usize) };
        txd.buf_addr = (self.pkt_iova + (idx as u64) * ICE_TX_PKT_BUF_SIZE as u64).to_le();
        let qw1: u64 = (ICE_TX_DESC_DTYPE_DATA << ICE_TXD_QW1_DTYPE_S)
            | ((cmd as u64) << ICE_TXD_QW1_CMD_S)
            | ((len as u64) << ICE_TXD_QW1_TX_BUF_SZ_S);
        txd.cmd_type_offset_bsz = qw1.to_le();

        // Memory barrier matching C's __sync_synchronize()
        atomic::fence(Ordering::SeqCst);

        self.ntu = (idx + 1) % self.desc_count;
        self.free -= 1;

        TxEnqueueResult::Enqueued
    }

    /// Enqueue one packet onto the Tx ring using a caller-provided DMA buffer IOVA (zero-copy).
    ///
    /// The caller is responsible for placing the packet data (including any in-place MAC
    /// modifications) into the DMA buffer at `iova` before calling this function.  No data
    /// is copied — the TX descriptor's `buf_addr` is set directly to `iova`.
    ///
    /// # Returns
    ///
    /// * `TxEnqueueResult::Enqueued` — descriptor was written and ring advanced.
    /// * `TxEnqueueResult::RingFull` — no free descriptors; retry after `update_free`.
    /// * `TxEnqueueResult::Invalid`  — `len` exceeds `ICE_TX_PKT_BUF_SIZE`.
    pub fn try_enqueue_zerocopy(
        &mut self,
        bar0: &MmioRegion,
        iova: u64,
        len: u16,
    ) -> TxEnqueueResult {
        if len > ICE_TX_PKT_BUF_SIZE {
            return TxEnqueueResult::Invalid;
        }

        if self.free == 0 {
            self.update_free(bar0);
            if self.free == 0 {
                return TxEnqueueResult::RingFull;
            }
        }

        let idx = self.ntu;

        self.pkts_since_rs += 1;
        let mut cmd = ICE_TX_DESC_CMD_EOP;
        if self.pkts_since_rs >= TX_RS_THRESH {
            cmd |= ICE_TX_DESC_CMD_RS;
            self.pkts_since_rs = 0;
        }

        let txd = unsafe { &mut *self.desc.add(idx as usize) };
        txd.buf_addr = iova.to_le();
        let qw1: u64 = (ICE_TX_DESC_DTYPE_DATA << ICE_TXD_QW1_DTYPE_S)
            | ((cmd as u64) << ICE_TXD_QW1_CMD_S)
            | ((len as u64) << ICE_TXD_QW1_TX_BUF_SZ_S);
        txd.cmd_type_offset_bsz = qw1.to_le();

        atomic::fence(Ordering::SeqCst);

        self.ntu = (idx + 1) % self.desc_count;
        self.free -= 1;

        TxEnqueueResult::Enqueued
    }

    /// Write `QTX_COMM_DBELL` to notify hardware of new descriptors.
    ///
    /// Matches the C `tx_ring_doorbell()`.
    #[inline]
    pub fn ring_doorbell(&self, bar0: &MmioRegion) {
        bar0.write32(
            registers::qtx_comm_dbell(self.txq_id as u32),
            self.ntu as u32,
        );
    }

    /// Poll until all enqueued descriptors are processed, or timeout.
    ///
    /// Returns `true` if the ring drained, `false` on timeout.
    ///
    /// Matches the C `tx_wait_drain()`.
    pub fn wait_drain(&mut self, bar0: &MmioRegion, timeout_ms: u32) -> bool {
        let start = std::time::Instant::now();
        let timeout = std::time::Duration::from_millis(timeout_ms as u64);

        while start.elapsed() < timeout {
            self.update_free(bar0);
            if self.ntc == self.ntu {
                return true;
            }
            std::thread::sleep(std::time::Duration::from_micros(50));
        }

        false
    }

    /// Get a raw pointer to the packet buffer for a given descriptor index.
    ///
    /// Used by tx-bench to pre-copy packets into all descriptor buffers.
    ///
    /// # Safety
    ///
    /// The caller must ensure `idx < desc_count`.
    #[inline]
    pub unsafe fn pkt_buf_ptr(&self, idx: u16) -> *mut u8 {
        self.pkt_bufs
            .add(idx as usize * ICE_TX_PKT_BUF_SIZE as usize)
    }
}

// =========================================================================
// TxEnqueueResult
// =========================================================================

/// Result of a [`TxqCtx::try_enqueue`] call.
///
/// Maps directly to the C return values:
/// * `0` → `Enqueued`
/// * `1` → `RingFull`
/// * `-1` → `Invalid`
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TxEnqueueResult {
    /// Packet was successfully placed on the ring (C return 0).
    Enqueued,
    /// Ring is full, try again after `update_free` (C return 1).
    RingFull,
    /// Invalid packet (too large or too short for MAC overwrite) (C return -1).
    Invalid,
}

// =========================================================================
// Batch initialization helper
// =========================================================================

/// Initialize all Tx queues in a slice.
///
/// Matches the C `tx_ring_init()` which iterates over all `txq_count` queues.
pub fn tx_ring_init_all(queues: &mut [TxqCtx]) {
    for q in queues.iter_mut() {
        q.init();
    }
}
