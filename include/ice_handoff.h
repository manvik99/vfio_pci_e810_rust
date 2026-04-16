/*
 * ice_handoff.h — C-to-Rust FFI handoff struct for the E810 userspace driver.
 *
 * This header defines `struct ice_handoff_state`, which must stay in sync with
 * the Rust `ffi::IceHandoffState` (#[repr(C)] struct) in src/ffi.rs.
 *
 * The C driver fills this struct after completing:
 *   1. VFIO container/group/device open
 *   2. BAR0 mmap
 *   3. DMA block allocation and IOMMU registration
 *   4. Admin Queue hardware initialization
 *   5. Firmware version query and MAC address read
 *
 * Ownership transfer:
 *   After calling the Rust entry point with this struct, the C code must NOT
 *   close any file descriptors, munmap any memory, or free any resources
 *   contained herein.  Rust takes full ownership and will clean up on exit.
 *
 * sizeof(struct ice_handoff_state) == 152 on LP64 (x86-64 Linux).
 */

#ifndef ICE_HANDOFF_H
#define ICE_HANDOFF_H

#include <stdint.h>

/* Forward declaration — the actual layout is in ice_min.h */
struct ice_aq_desc;

struct ice_handoff_state {
    /* --- VFIO file descriptors --- */
    int32_t  container_fd;
    int32_t  group_fd;
    int32_t  device_fd;
    int32_t  group_id;

    /* --- BAR0 MMIO --- */
    uint8_t *bar0_base;
    uint64_t bar0_size;

    /* --- DMA block --- */
    uint8_t *dma_vaddr;
    uint64_t dma_iova;
    uint64_t dma_size;

    /* --- Admin Transmit Queue (ATQ) --- */
    struct ice_aq_desc *atq_desc;
    uint64_t atq_desc_iova;
    uint8_t *atq_buf;
    uint64_t atq_buf_iova;
    uint16_t atq_count;
    uint16_t atq_next_to_use;
    uint32_t _pad0;

    /* --- Admin Receive Queue (ARQ) --- */
    struct ice_aq_desc *arq_desc;
    uint64_t arq_desc_iova;
    uint8_t *arq_buf;
    uint64_t arq_buf_iova;
    uint16_t arq_count;
    uint16_t arq_next_to_use;
    uint32_t _pad1;

    /* --- Discovered I/O context --- */
    uint8_t  mac[6];
    uint8_t  lport;
    uint8_t  _pad2;

    /* --- Configuration --- */
    uint16_t txq_count;
    uint16_t tx_desc_count;
    uint32_t _pad3;
};

/* Compile-time size check */
_Static_assert(sizeof(struct ice_handoff_state) == 152,
               "ice_handoff_state size mismatch with Rust ffi::IceHandoffState");

#endif /* ICE_HANDOFF_H */
