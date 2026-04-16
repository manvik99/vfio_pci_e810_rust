//! FFI handoff types for the C-init deliverable (Deliverable 1).
//!
//! When compiled with `--features c-init`, the C driver performs the slow-path
//! setup (VFIO open, DMA allocation, Admin Queue initialization, firmware
//! queries, MAC read) and passes the resulting state to Rust through the
//! [`IceHandoffState`] `#[repr(C)]` struct.  Rust then takes ownership of
//! all file descriptors and memory mappings, and runs the fast path (Rx/Tx)
//! entirely in safe Rust.
//!
//! # Ownership transfer model
//!
//! The C code allocates resources and fills in the handoff struct.  Once
//! [`IceDriver::from_handoff`] is called:
//!
//! * **File descriptors** (`container_fd`, `group_fd`, `device_fd`) are owned by
//!   Rust.  The C code must not close them.
//! * **DMA memory** (`dma_vaddr`, `dma_size`) is owned by Rust.  The C code must
//!   not `munmap()` or `free()` it.
//! * **BAR0 mapping** (`bar0_base`, `bar0_size`) is owned by Rust.  The C code
//!   must not `munmap()` it.
//!
//! This "move" semantics prevents double-free.  The C code should treat the
//! handoff as a one-shot transfer and not touch any of the resources after
//! passing them to Rust.
//!
//! # Corresponding C header
//!
//! The C-side struct is defined in `include/ice_handoff.h`.  Both sides must
//! stay in sync — a compile-time size assertion in Rust verifies this.

use crate::admin_queue::AqRingCtx;
use crate::descriptor::*;
use crate::dma::{DmaBlock, DmaLayout};
use crate::driver::{DriverConfig, IceDriver};
use crate::error::Result;
use crate::mmio::MmioRegion;
use crate::rx::RxRing;
use crate::tx::TxqCtx;
use crate::vfio::VfioDevice;

// =========================================================================
// The C-visible handoff struct
// =========================================================================

/// State passed from C to Rust after slow-path initialization.
///
/// Every field corresponds to a value computed by the C `main()` function
/// during VFIO init, DMA allocation, Admin Queue bring-up, and MAC read.
///
/// All pointers are raw (the struct crosses the FFI boundary), and all integer
/// types use fixed-width C-compatible sizes.
#[repr(C)]
pub struct IceHandoffState {
    // --- VFIO file descriptors ---
    /// VFIO container FD (from `open("/dev/vfio/vfio")`).
    pub container_fd: i32,
    /// VFIO group FD (from `open("/dev/vfio/<group>")`).
    pub group_fd: i32,
    /// VFIO device FD (from `VFIO_GROUP_GET_DEVICE_FD`).
    pub device_fd: i32,
    /// IOMMU group ID.
    pub group_id: i32,

    // --- BAR0 MMIO ---
    /// BAR0 mmap base address.
    pub bar0_base: *mut u8,
    /// BAR0 region size in bytes.
    pub bar0_size: u64,

    // --- DMA block ---
    /// DMA block virtual address (from mmap).
    pub dma_vaddr: *mut u8,
    /// DMA block IOVA (== vaddr).
    pub dma_iova: u64,
    /// DMA block total size in bytes.
    pub dma_size: u64,

    // --- Admin Transmit Queue (ATQ) ---
    /// ATQ descriptor ring pointer.
    pub atq_desc: *mut IceAqDesc,
    /// ATQ descriptor ring IOVA.
    pub atq_desc_iova: u64,
    /// ATQ data buffer pointer.
    pub atq_buf: *mut u8,
    /// ATQ data buffer IOVA.
    pub atq_buf_iova: u64,
    /// ATQ ring size (number of descriptors).
    pub atq_count: u16,
    /// ATQ next-to-use index.
    pub atq_next_to_use: u16,
    /// Padding for alignment.
    pub _pad0: u32,

    // --- Admin Receive Queue (ARQ) ---
    /// ARQ descriptor ring pointer.
    pub arq_desc: *mut IceAqDesc,
    /// ARQ descriptor ring IOVA.
    pub arq_desc_iova: u64,
    /// ARQ data buffer pointer.
    pub arq_buf: *mut u8,
    /// ARQ data buffer IOVA.
    pub arq_buf_iova: u64,
    /// ARQ ring size (number of descriptors).
    pub arq_count: u16,
    /// ARQ next-to-use index.
    pub arq_next_to_use: u16,
    /// Padding for alignment.
    pub _pad1: u32,

    // --- Discovered I/O context ---
    /// MAC address (6 bytes).
    pub mac: [u8; 6],
    /// Logical port number.
    pub lport: u8,
    /// Padding.
    pub _pad2: u8,

    // --- Configuration ---
    /// Number of Tx queues requested.
    pub txq_count: u16,
    /// Number of descriptors per Tx queue.
    pub tx_desc_count: u16,
    /// Padding for alignment.
    pub _pad3: u32,
}

// Compile-time size check — keep in sync with the C header.
const _: () = {
    assert!(std::mem::size_of::<IceHandoffState>() == 152);
};

// =========================================================================
// Constructing IceDriver from the handoff
// =========================================================================

impl IceDriver {
    /// Construct an `IceDriver` from a C-provided handoff struct.
    ///
    /// This takes ownership of all file descriptors, DMA memory, and the BAR0
    /// mapping.  The C code must not free or close any of these resources after
    /// calling this function.
    ///
    /// # Safety
    ///
    /// * All pointers in `h` must be valid and properly aligned.
    /// * All file descriptors must be open.
    /// * The DMA block must be registered with the VFIO IOMMU.
    /// * The BAR0 mapping must cover at least `h.bar0_size` bytes.
    /// * The Admin Queue hardware must already be initialized (ATQ/ARQ base
    ///   registers written, ATQLEN/ARQLEN enabled).
    pub unsafe fn from_handoff(h: &IceHandoffState) -> Result<Self> {
        // Reconstruct VfioDevice
        let bar0 = MmioRegion::new(h.bar0_base, h.bar0_size as usize);
        let vfio = VfioDevice {
            container_fd: h.container_fd,
            group_fd: h.group_fd,
            device_fd: h.device_fd,
            group_id: h.group_id,
            bar0,
            bar0_size: h.bar0_size as usize,
        };

        // Reconstruct DmaBlock
        let dma = DmaBlock {
            vaddr: h.dma_vaddr,
            iova: h.dma_iova,
            size: h.dma_size as usize,
        };

        // Reconstruct DmaLayout from the DmaBlock
        let layout = DmaLayout::new(&dma, h.txq_count, h.tx_desc_count)?;

        // Reconstruct Admin Queue contexts
        let atq = AqRingCtx {
            desc: h.atq_desc,
            desc_iova: h.atq_desc_iova,
            buf: h.atq_buf,
            buf_iova: h.atq_buf_iova,
            count: h.atq_count,
            next_to_use: h.atq_next_to_use,
        };
        let arq = AqRingCtx {
            desc: h.arq_desc,
            desc_iova: h.arq_desc_iova,
            buf: h.arq_buf,
            buf_iova: h.arq_buf_iova,
            count: h.arq_count,
            next_to_use: h.arq_next_to_use,
        };

        // Build Rx ring from layout
        let rx_ring = RxRing::new(
            layout.rx.desc,
            layout.rx.desc_iova,
            layout.rx.bufs,
            layout.rx.bufs_iova,
            0, // rxq_id set per-mode
        );

        // Build Tx queue contexts from layout
        let mut txqs = Vec::with_capacity(h.txq_count as usize);
        for i in 0..h.txq_count as usize {
            txqs.push(TxqCtx::new(
                0, // txq_id set per-mode
                h.tx_desc_count,
                layout.tx_regions[i].desc,
                layout.tx_regions[i].desc_iova,
                layout.tx_regions[i].pkt_bufs,
                layout.tx_regions[i].pkt_iova,
            ));
        }

        let config = DriverConfig {
            bdf: String::new(), // not needed post-init
            txq_count: h.txq_count,
            tx_desc_count: h.tx_desc_count,
            use_hugepages: false,
            hugepage_dir: String::new(),
            dump_topo: false,
            qparent_override: None,
            pin_cpus: false,
        };

        Ok(Self::from_parts(
            vfio, dma, layout, atq, arq, rx_ring, txqs, h.mac, h.lport, config,
        ))
    }
}
