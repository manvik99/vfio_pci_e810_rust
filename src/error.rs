//! Error types for the ICE driver.
//!
//! [`DriverError`] is the unified error type used throughout the crate.  It wraps
//! OS-level errors (from VFIO ioctls and mmap), Admin Queue firmware errors, and
//! driver-internal conditions into a single `Result`-friendly enum.

use std::fmt;

/// Unified error type for every fallible operation in the driver.
#[derive(Debug)]
pub enum DriverError {
    /// An OS/libc call failed.  The inner `std::io::Error` carries the `errno`.
    Os(std::io::Error),

    /// VFIO API version mismatch.
    VfioApiMismatch,

    /// The VFIO group is not viable (all devices in the group must be bound to
    /// vfio-pci).
    VfioGroupNotViable,

    /// VFIO TYPE1 IOMMU extension is not supported by the kernel.
    VfioNoType1Iommu,

    /// A BAR0 register readback did not match the expected value.
    RegisterVerifyFailed {
        register: &'static str,
        expected: u32,
        actual: u32,
    },

    /// An Admin Queue command returned a non-zero `retval`.
    AdminQueueCmd { opcode: u16, retval: u16 },

    /// An Admin Queue command timed out waiting for hardware head to advance.
    AdminQueueTimeout { opcode: u16, atqh: u32, atqlen: u32 },

    /// The Admin Transmit Queue is full.
    AdminQueueFull,

    /// DMA layout overflowed the allocated region.
    DmaLayoutOverflow { required: usize, available: usize },

    /// The queue allocation register is not marked valid.
    QueueAllocInvalid { register: &'static str, value: u32 },

    /// No LAN MAC address was found in the firmware response.
    NoLanMac,

    /// Failed to discover the default VSI or logical port.
    DiscoveryFailed(&'static str),

    /// Rx descriptor error (RXE bit set, EOF missing, or zero length).
    RxDescriptorError {
        index: u16,
        status0: u16,
        pkt_len: u16,
    },

    /// Tx ring is full and reclaim did not free any descriptors.
    TxRingFull,

    /// Tx enqueue rejected because the packet exceeds the buffer size.
    TxPacketTooLarge { len: u16, max: u16 },

    /// Rx queue enable timed out.
    RxQueueEnableTimeout { queue: u16 },

    /// The hugepage directory is not a hugetlbfs mount.
    NotHugetlbfs,

    /// A generic message for cases that don't fit the above categories.
    Msg(String),
}

impl fmt::Display for DriverError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Os(e) => write!(f, "OS error: {e}"),
            Self::VfioApiMismatch => write!(f, "VFIO API version mismatch"),
            Self::VfioGroupNotViable => write!(f, "VFIO group is not viable"),
            Self::VfioNoType1Iommu => write!(f, "VFIO_TYPE1_IOMMU not supported"),
            Self::RegisterVerifyFailed {
                register,
                expected,
                actual,
            } => write!(
                f,
                "{register} verification failed: expected 0x{expected:08x}, got 0x{actual:08x}"
            ),
            Self::AdminQueueCmd { opcode, retval } => {
                write!(f, "AQ command 0x{opcode:04x} failed, retval=0x{retval:04x}")
            }
            Self::AdminQueueTimeout {
                opcode,
                atqh,
                atqlen,
            } => write!(
                f,
                "AQ command 0x{opcode:04x} timeout (ATQH=0x{atqh:x} ATQLEN=0x{atqlen:x})"
            ),
            Self::AdminQueueFull => write!(f, "ATQ full"),
            Self::DmaLayoutOverflow {
                required,
                available,
            } => write!(
                f,
                "DMA layout overflow: need {required} bytes, have {available}"
            ),
            Self::QueueAllocInvalid { register, value } => {
                write!(f, "queue alloc not valid ({register}=0x{value:08x})")
            }
            Self::NoLanMac => write!(f, "no LAN MAC in firmware response"),
            Self::DiscoveryFailed(what) => write!(f, "discovery failed: {what}"),
            Self::RxDescriptorError {
                index,
                status0,
                pkt_len,
            } => write!(
                f,
                "rx descriptor error idx={index} status0=0x{status0:04x} pkt_len={pkt_len}"
            ),
            Self::TxRingFull => write!(f, "TX ring full"),
            Self::TxPacketTooLarge { len, max } => {
                write!(f, "TX packet too large: {len} > {max}")
            }
            Self::RxQueueEnableTimeout { queue } => {
                write!(f, "RX queue {queue} enable timed out")
            }
            Self::NotHugetlbfs => {
                write!(f, "hugepage dir is not hugetlbfs")
            }
            Self::Msg(s) => write!(f, "{s}"),
        }
    }
}

impl std::error::Error for DriverError {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Os(e) => Some(e),
            _ => None,
        }
    }
}

impl From<std::io::Error> for DriverError {
    fn from(e: std::io::Error) -> Self {
        Self::Os(e)
    }
}

/// Convenience alias used throughout the crate.
pub type Result<T> = std::result::Result<T, DriverError>;

/// Convert a raw libc return value (where negative means error) into a [`Result`].
///
/// On success the non-negative value is returned as-is.
#[inline]
pub fn check_os(ret: libc::c_int, context: &str) -> Result<libc::c_int> {
    if ret < 0 {
        Err(DriverError::Os(std::io::Error::new(
            std::io::Error::last_os_error().kind(),
            format!("{context}: {}", std::io::Error::last_os_error()),
        )))
    } else {
        Ok(ret)
    }
}

/// Convert a raw libc return value using `errno` directly (for ioctl, mmap, etc.).
#[inline]
pub fn last_os_err(context: &'static str) -> DriverError {
    DriverError::Os(std::io::Error::new(
        std::io::Error::last_os_error().kind(),
        format!("{context}: {}", std::io::Error::last_os_error()),
    ))
}
