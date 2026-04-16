//! DMA memory allocation, VFIO IOMMU mapping, and layout partitioning.
//!
//! The E810 requires descriptor rings and packet buffers in DMA-visible memory.
//! This module provides:
//!
//! * [`DmaBlock`] — a single large `mmap`'d region registered with the VFIO IOMMU.
//! * [`DmaLayout`] — partitions the `DmaBlock` into sub-regions for ATQ/ARQ
//!   descriptors and buffers, Tx descriptors and packet buffers, and Rx descriptors
//!   and packet buffers.
//!
//! # IOVA model
//!
//! Following the C driver, IOVA equals the virtual address:
//! `iova = vaddr as u64`.  This avoids maintaining a separate IOVA allocator.
//!
//! # Hugepage support
//!
//! When the `--hugepages` flag is used, the DMA block is backed by a file on a
//! hugetlbfs mount.  This reduces TLB pressure during high-throughput Tx bursts.

use crate::descriptor::*;
use crate::error::{last_os_err, DriverError, Result};

/// A contiguous DMA-visible memory block.
pub struct DmaBlock {
    /// Virtual address of the mapping.
    pub vaddr: *mut u8,
    /// IOVA registered with the VFIO IOMMU (== vaddr as u64).
    pub iova: u64,
    /// Total size of the mapping in bytes.
    pub size: usize,
}

impl DmaBlock {
    /// Allocate an anonymous (or hugepage-backed) DMA block and register it
    /// with the VFIO IOMMU.
    ///
    /// * `container_fd` — the VFIO container file descriptor.
    /// * `size` — requested size (will be rounded up to page size).
    /// * `huge_fd` — if `Some(fd)`, mmap from this hugetlbfs file instead of anonymous memory.
    pub fn allocate(
        container_fd: libc::c_int,
        size: usize,
        huge_fd: Option<libc::c_int>,
    ) -> Result<Self> {
        let aligned_size = align_up(size, 4096);

        let vaddr = match huge_fd {
            Some(fd) => unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    aligned_size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_SHARED,
                    fd,
                    0,
                )
            },
            None => unsafe {
                libc::mmap(
                    std::ptr::null_mut(),
                    aligned_size,
                    libc::PROT_READ | libc::PROT_WRITE,
                    libc::MAP_PRIVATE | libc::MAP_ANONYMOUS,
                    -1,
                    0,
                )
            },
        };

        if vaddr == libc::MAP_FAILED {
            return Err(last_os_err("mmap dma"));
        }

        let iova = vaddr as u64;

        // Register with VFIO IOMMU
        let dma_map = VfioIommuType1DmaMap {
            argsz: std::mem::size_of::<VfioIommuType1DmaMap>() as u32,
            flags: VFIO_DMA_MAP_FLAG_READ | VFIO_DMA_MAP_FLAG_WRITE,
            vaddr: vaddr as u64,
            iova,
            size: aligned_size as u64,
        };

        let ret =
            unsafe { libc::ioctl(container_fd, VFIO_IOMMU_MAP_DMA as libc::c_ulong, &dma_map) };
        if ret < 0 {
            // Unmap on failure
            unsafe { libc::munmap(vaddr, aligned_size) };
            return Err(last_os_err("VFIO_IOMMU_MAP_DMA"));
        }

        Ok(Self {
            vaddr: vaddr as *mut u8,
            iova,
            size: aligned_size,
        })
    }

    /// Get a mutable byte slice over the entire DMA block.
    ///
    /// # Safety
    ///
    /// The caller must ensure no concurrent hardware DMA to overlapping regions
    /// while mutating the returned slice.
    pub unsafe fn as_mut_slice(&self) -> &mut [u8] {
        std::slice::from_raw_parts_mut(self.vaddr, self.size)
    }
}

// DmaBlock doesn't implement Drop because cleanup is handled by the driver's
// cleanup() function (which unmaps DMA, then munmaps).  This matches the C
// driver's explicit cleanup pattern.

// SAFETY: The DMA memory is at a fixed virtual address and can be accessed from
// any thread (the hardware doesn't care which thread touches the memory).
unsafe impl Send for DmaBlock {}
unsafe impl Sync for DmaBlock {}

// =========================================================================
// DMA Layout — partitioning the block into sub-regions
// =========================================================================

/// Pointers and IOVAs for one Admin Queue ring (send or receive).
pub struct AqDmaRegion {
    pub desc: *mut IceAqDesc,
    pub desc_iova: u64,
    pub buf: *mut u8,
    pub buf_iova: u64,
}

/// Pointers and IOVAs for one Tx queue's descriptors and packet buffers.
pub struct TxDmaRegion {
    pub desc: *mut IceTxDesc,
    pub desc_iova: u64,
    pub pkt_bufs: *mut u8,
    pub pkt_iova: u64,
}

/// Pointers and IOVAs for the Rx descriptor ring and packet buffers.
pub struct RxDmaRegion {
    pub desc: *mut Ice32bRxFlexDesc,
    pub desc_iova: u64,
    pub bufs: *mut u8,
    pub bufs_iova: u64,
}

/// The complete DMA layout, mirroring the C `layout_dma()` function.
pub struct DmaLayout {
    pub atq: AqDmaRegion,
    pub arq: AqDmaRegion,
    pub tx_regions: Vec<TxDmaRegion>,
    pub rx: RxDmaRegion,
}

impl DmaLayout {
    /// Partition a [`DmaBlock`] into sub-regions for Admin Queues, Tx queues, and Rx queue.
    ///
    /// This exactly mirrors the C `layout_dma()` function using the PLACE macro pattern.
    ///
    /// # Arguments
    ///
    /// * `block` — the DMA block to partition.
    /// * `txq_count` — number of Tx queues.
    /// * `tx_desc_count` — number of descriptors per Tx queue.
    pub fn new(block: &DmaBlock, txq_count: u16, tx_desc_count: u16) -> Result<Self> {
        let base = block.vaddr;
        let base_iova = block.iova;
        let mut off: usize = 0;

        // Helper closure matching the C PLACE macro
        macro_rules! place {
            ($sz:expr, $align:expr) => {{
                off = align_up(off, $align);
                let ptr = unsafe { base.add(off) };
                let iova = base_iova + off as u64;
                off += $sz;
                (ptr, iova)
            }};
        }

        let aq_desc_size = ICE_AQ_NUM_DESC as usize * std::mem::size_of::<IceAqDesc>();
        let aq_buf_size = ICE_AQ_NUM_DESC as usize * ICE_AQ_MAX_BUF_LEN;

        // ATQ descriptors
        let (atq_desc_ptr, atq_desc_iova) = place!(aq_desc_size, 128);
        // ARQ descriptors
        let (arq_desc_ptr, arq_desc_iova) = place!(aq_desc_size, 128);
        // ATQ buffers
        let (atq_buf_ptr, atq_buf_iova) = place!(aq_buf_size, 4096);
        // ARQ buffers
        let (arq_buf_ptr, arq_buf_iova) = place!(aq_buf_size, 4096);

        // Tx descriptors (all queues contiguous)
        let total_tx_desc_size =
            txq_count as usize * tx_desc_count as usize * std::mem::size_of::<IceTxDesc>();
        let (tx_desc_base, tx_desc_base_iova) = place!(total_tx_desc_size, 128);

        // Tx packet buffers (all queues contiguous)
        let total_tx_buf_size =
            txq_count as usize * tx_desc_count as usize * ICE_TX_PKT_BUF_SIZE as usize;
        let (tx_buf_base, tx_buf_base_iova) = place!(total_tx_buf_size, 128);

        // Rx descriptors
        let rx_desc_size = ICE_RX_DESC_COUNT as usize * std::mem::size_of::<Ice32bRxFlexDesc>();
        let (rx_desc_ptr, rx_desc_iova) = place!(rx_desc_size, 128);

        // Rx buffers
        let rx_buf_size = ICE_RX_DESC_COUNT as usize * ICE_RX_BUF_SIZE as usize;
        let (rx_buf_ptr, rx_buf_iova) = place!(rx_buf_size, 128);

        if off > block.size {
            return Err(DriverError::DmaLayoutOverflow {
                required: off,
                available: block.size,
            });
        }

        // Build per-Tx-queue regions
        let mut tx_regions = Vec::with_capacity(txq_count as usize);
        for i in 0..txq_count as usize {
            let desc_off = i * tx_desc_count as usize * std::mem::size_of::<IceTxDesc>();
            let buf_off = i * tx_desc_count as usize * ICE_TX_PKT_BUF_SIZE as usize;
            tx_regions.push(TxDmaRegion {
                desc: unsafe { tx_desc_base.add(desc_off) as *mut IceTxDesc },
                desc_iova: tx_desc_base_iova + desc_off as u64,
                pkt_bufs: unsafe { tx_buf_base.add(buf_off) },
                pkt_iova: tx_buf_base_iova + buf_off as u64,
            });
        }

        Ok(Self {
            atq: AqDmaRegion {
                desc: atq_desc_ptr as *mut IceAqDesc,
                desc_iova: atq_desc_iova,
                buf: atq_buf_ptr as *mut u8,
                buf_iova: atq_buf_iova,
            },
            arq: AqDmaRegion {
                desc: arq_desc_ptr as *mut IceAqDesc,
                desc_iova: arq_desc_iova,
                buf: arq_buf_ptr as *mut u8,
                buf_iova: arq_buf_iova,
            },
            tx_regions,
            rx: RxDmaRegion {
                desc: rx_desc_ptr as *mut Ice32bRxFlexDesc,
                desc_iova: rx_desc_iova,
                bufs: rx_buf_ptr as *mut u8,
                bufs_iova: rx_buf_iova,
            },
        })
    }
}

// =========================================================================
// Hugepage support
// =========================================================================

/// Get the system default hugepage size by reading `/proc/meminfo`.
///
/// Falls back to 2 MiB if the file cannot be parsed.
pub fn get_hugepage_size() -> usize {
    if let Ok(content) = std::fs::read_to_string("/proc/meminfo") {
        for line in content.lines() {
            if line.starts_with("Hugepagesize:") {
                let parts: Vec<&str> = line.split_whitespace().collect();
                if parts.len() >= 2 {
                    if let Ok(kb) = parts[1].parse::<usize>() {
                        if kb > 0 {
                            return kb * 1024;
                        }
                    }
                }
            }
        }
    }
    2 * 1024 * 1024 // default 2 MiB
}

/// Create a hugetlbfs-backed file for DMA allocation.
///
/// Returns `(fd, aligned_size)` where `aligned_size` is rounded up to the hugepage size.
///
/// The caller is responsible for unlinking the file on cleanup.
pub fn prepare_hugepage_file(dir: &str, size: usize) -> Result<(libc::c_int, usize, String)> {
    let pid = unsafe { libc::getpid() };
    let path = format!("{}/vfio_pci_e810_rust_hp_{}", dir, pid);

    // Verify it's a hugetlbfs mount
    let mut sfs: libc::statfs = unsafe { std::mem::zeroed() };
    let dir_cstr =
        std::ffi::CString::new(dir).map_err(|_| DriverError::Msg("invalid hugepage dir".into()))?;
    let ret = unsafe { libc::statfs(dir_cstr.as_ptr(), &mut sfs) };
    if ret != 0 {
        return Err(last_os_err("statfs hugepage dir"));
    }
    if sfs.f_type as u64 != HUGETLBFS_MAGIC {
        return Err(DriverError::NotHugetlbfs);
    }

    let path_cstr = std::ffi::CString::new(path.as_str())
        .map_err(|_| DriverError::Msg("invalid path".into()))?;
    let fd = unsafe { libc::open(path_cstr.as_ptr(), libc::O_CREAT | libc::O_RDWR, 0o600) };
    if fd < 0 {
        return Err(last_os_err("open hugepage file"));
    }

    let hp_size = get_hugepage_size();
    let aligned = align_up(size, hp_size);
    let ret = unsafe { libc::ftruncate(fd, aligned as libc::off_t) };
    if ret < 0 {
        unsafe { libc::close(fd) };
        return Err(last_os_err("ftruncate hugepage file"));
    }

    Ok((fd, aligned, path))
}

/// Calculate total DMA bytes needed for the given configuration.
///
/// Matches the C calculation in `main()`.
pub fn calculate_dma_size(txq_count: u16, tx_desc_count: u16) -> usize {
    let aq_desc = ICE_AQ_NUM_DESC as usize * std::mem::size_of::<IceAqDesc>();
    let aq_buf = ICE_AQ_NUM_DESC as usize * ICE_AQ_MAX_BUF_LEN;
    let tx_desc = txq_count as usize * tx_desc_count as usize * std::mem::size_of::<IceTxDesc>();
    let tx_buf = txq_count as usize * tx_desc_count as usize * ICE_TX_PKT_BUF_SIZE as usize;
    let rx_desc = ICE_RX_DESC_COUNT as usize * std::mem::size_of::<Ice32bRxFlexDesc>();
    let rx_buf = ICE_RX_DESC_COUNT as usize * ICE_RX_BUF_SIZE as usize;

    // ATQ descs + ARQ descs + ATQ bufs + ARQ bufs + Tx descs + Tx bufs + Rx descs + Rx bufs + slack
    aq_desc + aq_desc + aq_buf + aq_buf + tx_desc + tx_buf + rx_desc + rx_buf + 8192
}

// =========================================================================
// VFIO DMA ioctl struct definitions
// =========================================================================

/// VFIO ioctl number for DMA map.
pub const VFIO_IOMMU_MAP_DMA: u64 = 0x3B71;
/// VFIO ioctl number for DMA unmap.
pub const VFIO_IOMMU_UNMAP_DMA: u64 = 0x3B72;

pub const VFIO_DMA_MAP_FLAG_READ: u32 = 1 << 0;
pub const VFIO_DMA_MAP_FLAG_WRITE: u32 = 1 << 1;

/// `struct vfio_iommu_type1_dma_map` — passed to VFIO_IOMMU_MAP_DMA ioctl.
#[repr(C)]
pub struct VfioIommuType1DmaMap {
    pub argsz: u32,
    pub flags: u32,
    pub vaddr: u64,
    pub iova: u64,
    pub size: u64,
}

/// `struct vfio_iommu_type1_dma_unmap` — passed to VFIO_IOMMU_UNMAP_DMA ioctl.
#[repr(C)]
pub struct VfioIommuType1DmaUnmap {
    pub argsz: u32,
    pub flags: u32,
    pub iova: u64,
    pub size: u64,
}

// =========================================================================
// Utility
// =========================================================================

/// Align `v` up to the next multiple of `align` (which must be a power of two).
#[inline]
pub const fn align_up(v: usize, align: usize) -> usize {
    (v + align - 1) & !(align - 1)
}
