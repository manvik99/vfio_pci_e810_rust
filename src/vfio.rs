//! VFIO container/group/device setup and BAR0 MMIO mapping.
//!
//! This module implements the pure-Rust VFIO initialization sequence that
//! matches the C `vfio_init()` function exactly:
//!
//! 1. Open `/dev/vfio/vfio` (VFIO container).
//! 2. Verify API version and TYPE1 IOMMU extension.
//! 3. Resolve the IOMMU group ID from sysfs.
//! 4. Open `/dev/vfio/<group_id>` (VFIO group).
//! 5. Check group viability.
//! 6. Attach group to container.
//! 7. Set IOMMU type.
//! 8. Get device FD.
//! 9. Enable PCI bus-master and memory-space via config space.
//! 10. Query BAR0 region info and mmap it.
//!
//! The resulting [`VfioDevice`] holds all file descriptors and the BAR0
//! [`MmioRegion`].

use crate::descriptor::{
    PCI_COMMAND_MASTER, PCI_COMMAND_MEM, PCI_COMMAND_OFF, VFIO_PCI_BAR0_REGION_INDEX,
    VFIO_PCI_CONFIG_REGION_INDEX,
};
use crate::error::{last_os_err, DriverError, Result};
use crate::mmio::MmioRegion;

use std::ffi::CString;
use std::os::unix::ffi::OsStrExt;
use std::path::Path;

// =========================================================================
// VFIO ioctl numbers (pre-computed, matching linux/vfio.h)
// =========================================================================

const VFIO_GET_API_VERSION: u64 = 0x3B64;
const VFIO_CHECK_EXTENSION: u64 = 0x3B65;
const VFIO_SET_IOMMU: u64 = 0x3B66;
const VFIO_GROUP_GET_STATUS: u64 = 0x3B67;
const VFIO_GROUP_SET_CONTAINER: u64 = 0x3B68;
const VFIO_GROUP_GET_DEVICE_FD: u64 = 0x3B6A;
const VFIO_DEVICE_GET_REGION_INFO: u64 = 0x3B6C;

/// Expected VFIO API version.
const VFIO_API_VERSION: libc::c_int = 0;
/// TYPE1 IOMMU extension ID.
const VFIO_TYPE1_IOMMU: libc::c_ulong = 1;
/// Group flags: viable.
const VFIO_GROUP_FLAGS_VIABLE: u32 = 1 << 0;

// =========================================================================
// VFIO ioctl structs
// =========================================================================

#[repr(C)]
struct VfioGroupStatus {
    argsz: u32,
    flags: u32,
}

#[repr(C)]
struct VfioRegionInfo {
    argsz: u32,
    flags: u32,
    index: u32,
    cap_offset: u32,
    size: u64,
    offset: u64,
}

// =========================================================================
// VfioDevice — the result of initialization
// =========================================================================

/// Holds all VFIO file descriptors and the mapped BAR0 region.
pub struct VfioDevice {
    pub container_fd: libc::c_int,
    pub group_fd: libc::c_int,
    pub device_fd: libc::c_int,
    pub group_id: i32,
    pub bar0: MmioRegion,
    pub bar0_size: usize,
}

impl VfioDevice {
    /// Perform the full VFIO initialization sequence for a PCI device.
    ///
    /// `bdf` is a PCI bus-device-function string like `"0000:17:00.0"`.
    pub fn open(bdf: &str) -> Result<Self> {
        // 1. Open container
        let container_path = CString::new("/dev/vfio/vfio").unwrap();
        let container_fd = unsafe { libc::open(container_path.as_ptr(), libc::O_RDWR) };
        if container_fd < 0 {
            return Err(last_os_err("open /dev/vfio/vfio"));
        }

        // 2. Check API version
        let ver = unsafe { libc::ioctl(container_fd, VFIO_GET_API_VERSION as libc::c_ulong) };
        if ver != VFIO_API_VERSION {
            unsafe { libc::close(container_fd) };
            return Err(DriverError::VfioApiMismatch);
        }

        // 3. Check TYPE1 IOMMU extension
        let ext = unsafe {
            libc::ioctl(
                container_fd,
                VFIO_CHECK_EXTENSION as libc::c_ulong,
                VFIO_TYPE1_IOMMU,
            )
        };
        if ext == 0 {
            unsafe { libc::close(container_fd) };
            return Err(DriverError::VfioNoType1Iommu);
        }

        // 4. Get IOMMU group ID from sysfs
        let group_id = get_iommu_group_id(bdf)?;

        // 5. Open VFIO group
        let group_path = CString::new(format!("/dev/vfio/{}", group_id)).unwrap();
        let group_fd = unsafe { libc::open(group_path.as_ptr(), libc::O_RDWR) };
        if group_fd < 0 {
            unsafe { libc::close(container_fd) };
            return Err(last_os_err("open vfio group"));
        }

        // 6. Check group viability
        let mut gstatus = VfioGroupStatus {
            argsz: std::mem::size_of::<VfioGroupStatus>() as u32,
            flags: 0,
        };
        let ret = unsafe {
            libc::ioctl(
                group_fd,
                VFIO_GROUP_GET_STATUS as libc::c_ulong,
                &mut gstatus,
            )
        };
        if ret < 0 {
            unsafe {
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("VFIO_GROUP_GET_STATUS"));
        }
        if gstatus.flags & VFIO_GROUP_FLAGS_VIABLE == 0 {
            unsafe {
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(DriverError::VfioGroupNotViable);
        }

        // 7. Set container on group
        let ret = unsafe {
            libc::ioctl(
                group_fd,
                VFIO_GROUP_SET_CONTAINER as libc::c_ulong,
                &container_fd,
            )
        };
        if ret < 0 {
            unsafe {
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("VFIO_GROUP_SET_CONTAINER"));
        }

        // 8. Set IOMMU type
        let ret = unsafe {
            libc::ioctl(
                container_fd,
                VFIO_SET_IOMMU as libc::c_ulong,
                VFIO_TYPE1_IOMMU,
            )
        };
        if ret < 0 {
            unsafe {
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("VFIO_SET_IOMMU"));
        }

        // 9. Get device FD
        let bdf_cstr =
            CString::new(bdf).map_err(|_| DriverError::Msg("invalid BDF string".into()))?;
        let device_fd = unsafe {
            libc::ioctl(
                group_fd,
                VFIO_GROUP_GET_DEVICE_FD as libc::c_ulong,
                bdf_cstr.as_ptr(),
            )
        };
        if device_fd < 0 {
            unsafe {
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("VFIO_GROUP_GET_DEVICE_FD"));
        }

        // 10. Enable PCI bus-master and memory-space
        let mut cfg_rinfo = VfioRegionInfo {
            argsz: std::mem::size_of::<VfioRegionInfo>() as u32,
            flags: 0,
            index: VFIO_PCI_CONFIG_REGION_INDEX,
            cap_offset: 0,
            size: 0,
            offset: 0,
        };
        let ret = unsafe {
            libc::ioctl(
                device_fd,
                VFIO_DEVICE_GET_REGION_INFO as libc::c_ulong,
                &mut cfg_rinfo,
            )
        };
        if ret < 0 {
            unsafe {
                libc::close(device_fd);
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("VFIO_DEVICE_GET_REGION_INFO CFG"));
        }

        // Read current PCI command register
        let mut pci_cmd: u16 = 0;
        let nread = unsafe {
            libc::pread(
                device_fd,
                &mut pci_cmd as *mut u16 as *mut libc::c_void,
                2,
                (cfg_rinfo.offset + PCI_COMMAND_OFF) as libc::off_t,
            )
        };
        if nread != 2 {
            unsafe {
                libc::close(device_fd);
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("pread PCI_COMMAND"));
        }

        // Set bus-master and memory-space bits
        pci_cmd |= PCI_COMMAND_MEM | PCI_COMMAND_MASTER;
        let nwrite = unsafe {
            libc::pwrite(
                device_fd,
                &pci_cmd as *const u16 as *const libc::c_void,
                2,
                (cfg_rinfo.offset + PCI_COMMAND_OFF) as libc::off_t,
            )
        };
        if nwrite != 2 {
            unsafe {
                libc::close(device_fd);
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("pwrite PCI_COMMAND"));
        }

        // 11. Get BAR0 region info
        let mut bar0_rinfo = VfioRegionInfo {
            argsz: std::mem::size_of::<VfioRegionInfo>() as u32,
            flags: 0,
            index: VFIO_PCI_BAR0_REGION_INDEX,
            cap_offset: 0,
            size: 0,
            offset: 0,
        };
        let ret = unsafe {
            libc::ioctl(
                device_fd,
                VFIO_DEVICE_GET_REGION_INFO as libc::c_ulong,
                &mut bar0_rinfo,
            )
        };
        if ret < 0 {
            unsafe {
                libc::close(device_fd);
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("VFIO_DEVICE_GET_REGION_INFO BAR0"));
        }

        let bar0_size = bar0_rinfo.size as usize;

        // 12. mmap BAR0
        let bar0_ptr = unsafe {
            libc::mmap(
                std::ptr::null_mut(),
                bar0_size,
                libc::PROT_READ | libc::PROT_WRITE,
                libc::MAP_SHARED,
                device_fd,
                bar0_rinfo.offset as libc::off_t,
            )
        };
        if bar0_ptr == libc::MAP_FAILED {
            unsafe {
                libc::close(device_fd);
                libc::close(group_fd);
                libc::close(container_fd)
            };
            return Err(last_os_err("mmap BAR0"));
        }

        let bar0 = unsafe { MmioRegion::new(bar0_ptr as *mut u8, bar0_size) };

        Ok(Self {
            container_fd,
            group_fd,
            device_fd,
            group_id,
            bar0,
            bar0_size,
        })
    }
}

impl Drop for VfioDevice {
    fn drop(&mut self) {
        // Unmap BAR0
        if !self.bar0.base().is_null() {
            unsafe { libc::munmap(self.bar0.base() as *mut libc::c_void, self.bar0_size) };
        }
        // Close FDs
        if self.device_fd >= 0 {
            unsafe { libc::close(self.device_fd) };
        }
        if self.group_fd >= 0 {
            unsafe { libc::close(self.group_fd) };
        }
        if self.container_fd >= 0 {
            unsafe { libc::close(self.container_fd) };
        }
    }
}

// =========================================================================
// Helper: resolve IOMMU group from sysfs
// =========================================================================

/// Read the IOMMU group ID for a PCI device from sysfs.
///
/// Reads the symlink at `/sys/bus/pci/devices/<bdf>/iommu_group` and extracts
/// the trailing numeric component.
fn get_iommu_group_id(bdf: &str) -> Result<i32> {
    let link_path = format!("/sys/bus/pci/devices/{}/iommu_group", bdf);
    let target = std::fs::read_link(Path::new(&link_path))
        .map_err(|_| last_os_err("readlink iommu_group"))?;

    let target_str = target.as_os_str();
    let target_bytes = target_str.as_bytes();
    let slash_pos = target_bytes
        .iter()
        .rposition(|&b| b == b'/')
        .ok_or_else(|| DriverError::Msg("failed to parse iommu group".into()))?;

    let group_str = std::str::from_utf8(&target_bytes[slash_pos + 1..])
        .map_err(|_| DriverError::Msg("failed to parse iommu group id".into()))?;

    group_str
        .parse::<i32>()
        .map_err(|_| DriverError::Msg(format!("invalid iommu group id: {}", group_str)))
}
