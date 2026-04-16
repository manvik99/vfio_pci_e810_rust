//! Safe abstraction over BAR0 MMIO register access.
//!
//! The [`MmioRegion`] type wraps a raw memory-mapped pointer and provides volatile
//! 32-bit and 64-bit reads/writes.  All accesses go through [`core::ptr::read_volatile`]
//! and [`core::ptr::write_volatile`] to prevent the compiler from reordering or
//! eliding hardware register accesses.
//!
//! # Safety model
//!
//! Construction of an `MmioRegion` is `unsafe` (the caller must guarantee the pointer
//! is a valid MMIO mapping of the specified size).  Once constructed, all read/write
//! methods are safe: they perform bounds-checking on the offset and use volatile
//! operations.
//!
//! `MmioRegion` is `Send` (safe to move between threads) because the underlying
//! hardware is at a fixed physical address.  It is also `Sync` because concurrent
//! volatile reads/writes to MMIO registers are permissible — hardware serializes
//! them on the PCIe bus.  Callers must still ensure logical correctness of
//! concurrent access (e.g. not clobbering each other's doorbell writes).

use std::ptr;

/// A memory-mapped I/O region (typically BAR0 of a PCIe device).
///
/// All register accesses are volatile to prevent compiler reordering.
pub struct MmioRegion {
    base: *mut u8,
    size: usize,
}

// SAFETY: The MMIO mapping refers to device registers at a fixed physical address.
// Moving the wrapper between threads does not create a data race; the PCIe bus
// serializes accesses.
unsafe impl Send for MmioRegion {}
unsafe impl Sync for MmioRegion {}

impl MmioRegion {
    /// Create a new MMIO region from a raw pointer and size.
    ///
    /// # Safety
    ///
    /// * `base` must point to a valid memory-mapped I/O region of at least `size` bytes.
    /// * The mapping must remain valid for the lifetime of this `MmioRegion`.
    /// * The caller must not create overlapping `MmioRegion`s that violate Rust's
    ///   aliasing rules at the *logical* level (volatile ops do not create UB from
    ///   aliasing, but callers should still be careful about concurrent writes to
    ///   the same register).
    pub unsafe fn new(base: *mut u8, size: usize) -> Self {
        debug_assert!(!base.is_null());
        Self { base, size }
    }

    /// The base virtual address of this MMIO region.
    pub fn base(&self) -> *mut u8 {
        self.base
    }

    /// The size in bytes of this MMIO region.
    pub fn size(&self) -> usize {
        self.size
    }

    /// Read a 32-bit register at `offset` bytes from the region base.
    ///
    /// # Panics
    ///
    /// Panics if `offset + 4 > size`.
    #[inline(always)]
    pub fn read32(&self, offset: u32) -> u32 {
        let off = offset as usize;
        assert!(
            off + 4 <= self.size,
            "MMIO read32 out of bounds: offset=0x{off:x}, size=0x{:x}",
            self.size
        );
        // SAFETY: bounds-checked above; base is guaranteed valid by the constructor
        // contract.  Volatile prevents compiler reordering.
        unsafe { ptr::read_volatile(self.base.add(off) as *const u32) }
    }

    /// Write a 32-bit value to the register at `offset` bytes from the region base.
    ///
    /// # Panics
    ///
    /// Panics if `offset + 4 > size`.
    #[inline(always)]
    pub fn write32(&self, offset: u32, val: u32) {
        let off = offset as usize;
        assert!(
            off + 4 <= self.size,
            "MMIO write32 out of bounds: offset=0x{off:x}, size=0x{:x}",
            self.size
        );
        // SAFETY: bounds-checked; volatile write to MMIO.
        unsafe { ptr::write_volatile(self.base.add(off) as *mut u32, val) }
    }

    /// Read a 64-bit register at `offset` bytes from the region base.
    ///
    /// # Panics
    ///
    /// Panics if `offset + 8 > size`.
    #[inline(always)]
    pub fn read64(&self, offset: u32) -> u64 {
        let off = offset as usize;
        assert!(
            off + 8 <= self.size,
            "MMIO read64 out of bounds: offset=0x{off:x}, size=0x{:x}",
            self.size
        );
        unsafe { ptr::read_volatile(self.base.add(off) as *const u64) }
    }

    /// Write a 64-bit value to the register at `offset` bytes from the region base.
    ///
    /// # Panics
    ///
    /// Panics if `offset + 8 > size`.
    #[inline(always)]
    pub fn write64(&self, offset: u32, val: u64) {
        let off = offset as usize;
        assert!(
            off + 8 <= self.size,
            "MMIO write64 out of bounds: offset=0x{off:x}, size=0x{:x}",
            self.size
        );
        unsafe { ptr::write_volatile(self.base.add(off) as *mut u64, val) }
    }

    /// Read a 64-bit counter that is split across two adjacent 32-bit registers
    /// (low word at `lo_off`, high byte at `hi_off`).  Matches the GLV_GOR/GOT
    /// counter pattern on the E810.
    #[inline]
    pub fn read_counter64(&self, lo_off: u32, hi_off: u32) -> u64 {
        let lo = self.read32(lo_off) as u64;
        let hi = (self.read32(hi_off) & 0xFF) as u64;
        lo | (hi << 32)
    }
}

impl std::fmt::Debug for MmioRegion {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("MmioRegion")
            .field("base", &format_args!("{:p}", self.base))
            .field("size", &format_args!("0x{:x}", self.size))
            .finish()
    }
}
