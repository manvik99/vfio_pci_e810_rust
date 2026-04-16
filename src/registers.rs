//! E810 BAR0 register offset definitions and the [`RegisterMap`] trait.
//!
//! The [`RegisterMap`] trait abstracts register offset computation so that the same
//! driver logic could, in principle, support future NIC variants.  [`E810Registers`]
//! is the concrete implementation for the Intel E810.
//!
//! All offsets are taken from the Intel E810 datasheet and match the constants in
//! the companion `ice_min.h` header exactly.

// ---------------------------------------------------------------------------
// PF Firmware Admin Queue registers
// ---------------------------------------------------------------------------
pub const PF_FW_ATQBAL: u32 = 0x0008_0000;
pub const PF_FW_ATQBAH: u32 = 0x0008_0100;
pub const PF_FW_ATQLEN: u32 = 0x0008_0200;
pub const PF_FW_ATQH: u32 = 0x0008_0300;
pub const PF_FW_ATQT: u32 = 0x0008_0400;

pub const PF_FW_ARQBAL: u32 = 0x0008_0080;
pub const PF_FW_ARQBAH: u32 = 0x0008_0180;
pub const PF_FW_ARQLEN: u32 = 0x0008_0280;
pub const PF_FW_ARQH: u32 = 0x0008_0380;
pub const PF_FW_ARQT: u32 = 0x0008_0480;

pub const PF_FW_ATQLEN_ATQENABLE_M: u32 = 1 << 31;
pub const PF_FW_ARQLEN_ARQENABLE_M: u32 = 1 << 31;

// ---------------------------------------------------------------------------
// PF LAN queue allocation
// ---------------------------------------------------------------------------
pub const PFLAN_RX_QALLOC: u32 = 0x001D_2500;
pub const PFLAN_RX_QALLOC_FIRSTQ_M: u32 = 0x0000_07FF;
pub const PFLAN_RX_QALLOC_LASTQ_S: u32 = 16;
pub const PFLAN_RX_QALLOC_LASTQ_M: u32 = 0x07FF_0000;
pub const PFLAN_RX_QALLOC_VALID_M: u32 = 1 << 31;

pub const PFLAN_TX_QALLOC: u32 = 0x001D_2580;
pub const PFLAN_TX_QALLOC_FIRSTQ_M: u32 = 0x0000_3FFF;
pub const PFLAN_TX_QALLOC_LASTQ_S: u32 = 16;
pub const PFLAN_TX_QALLOC_LASTQ_M: u32 = 0x3FFF_0000;
pub const PFLAN_TX_QALLOC_VALID_M: u32 = 1 << 31;

// ---------------------------------------------------------------------------
// Rx queue registers
// ---------------------------------------------------------------------------
/// Rx queue context register (8 dwords per queue, stride 8192 per dword index).
#[inline]
pub const fn qrx_context(dword_idx: u32, queue: u32) -> u32 {
    0x0028_0000 + dword_idx * 8192 + queue * 4
}

#[inline]
pub const fn qrx_ctrl(queue: u32) -> u32 {
    0x0012_0000 + queue * 4
}

#[inline]
pub const fn qrx_tail(queue: u32) -> u32 {
    0x0029_0000 + queue * 4
}

#[inline]
pub const fn qrxflxp_cntxt(queue: u32) -> u32 {
    0x0048_0000 + queue * 4
}

pub const QRX_CTRL_QENA_REQ_M: u32 = 1 << 0;
pub const QRX_CTRL_QENA_STAT_M: u32 = 1 << 2;
pub const QRXFLXP_CNTXT_RXDID_IDX_M: u32 = 0x3F;
pub const QRXFLXP_CNTXT_RXDID_IDX_S: u32 = 0;
pub const QRXFLXP_CNTXT_RXDID_PRIO_M: u32 = 0x7 << 8;
pub const QRXFLXP_CNTXT_RXDID_PRIO_S: u32 = 8;

// ---------------------------------------------------------------------------
// Tx queue registers
// ---------------------------------------------------------------------------
#[inline]
pub const fn qtx_comm_dbell(queue: u32) -> u32 {
    0x002C_0000 + queue * 4
}

#[inline]
pub const fn qtx_comm_head(queue: u32) -> u32 {
    0x000E_0000 + queue * 4
}

// ---------------------------------------------------------------------------
// MDD (Malicious Driver Detection) registers
// ---------------------------------------------------------------------------
pub const GL_MDET_TX_TCLAN: u32 = 0x000F_C068;
pub const GL_MDET_TX_TCLAN_VALID_M: u32 = 1 << 31;
pub const GL_MDET_TX_PQM: u32 = 0x002D_2E00;
pub const GL_MDET_TX_PQM_VALID_M: u32 = 1 << 31;
pub const GL_MDET_RX: u32 = 0x0029_4C00;
pub const GL_MDET_RX_VALID_M: u32 = 1 << 31;
pub const PF_MDET_TX_TCLAN: u32 = 0x000F_C000;
pub const PF_MDET_TX_TCLAN_VALID_M: u32 = 1 << 0;
pub const PF_MDET_TX_PQM: u32 = 0x002D_2C80;
pub const PF_MDET_TX_PQM_VALID_M: u32 = 1 << 0;
pub const PF_MDET_RX: u32 = 0x0029_4280;
pub const PF_MDET_RX_VALID_M: u32 = 1 << 0;

// ---------------------------------------------------------------------------
// Per-VSI traffic counters
// ---------------------------------------------------------------------------
#[inline]
pub const fn glv_gotcl(vsi: u16) -> u32 {
    0x0030_0000 + (vsi as u32) * 8
}
#[inline]
pub const fn glv_gotch(vsi: u16) -> u32 {
    0x0030_0004 + (vsi as u32) * 8
}
#[inline]
pub const fn glv_gorcl(vsi: u16) -> u32 {
    0x003B_0000 + (vsi as u32) * 8
}
#[inline]
pub const fn glv_gorch(vsi: u16) -> u32 {
    0x003B_0004 + (vsi as u32) * 8
}

// ---------------------------------------------------------------------------
// RegisterMap trait
// ---------------------------------------------------------------------------

/// Trait abstracting BAR0 register offset computation for a specific NIC variant.
///
/// The E810 implementation is [`E810Registers`].  A future NIC could provide a
/// different implementation with different offset formulae.
pub trait RegisterMap {
    fn qtx_comm_dbell(&self, queue: u32) -> u32;
    fn qtx_comm_head(&self, queue: u32) -> u32;
    fn qrx_tail(&self, queue: u32) -> u32;
    fn qrx_ctrl(&self, queue: u32) -> u32;
    fn qrx_context(&self, dword_idx: u32, queue: u32) -> u32;
    fn qrxflxp_cntxt(&self, queue: u32) -> u32;
    fn pflan_rx_qalloc(&self) -> u32;
    fn pflan_tx_qalloc(&self) -> u32;
    fn pf_fw_atqbal(&self) -> u32;
    fn pf_fw_atqbah(&self) -> u32;
    fn pf_fw_atqlen(&self) -> u32;
    fn pf_fw_atqh(&self) -> u32;
    fn pf_fw_atqt(&self) -> u32;
    fn pf_fw_arqbal(&self) -> u32;
    fn pf_fw_arqbah(&self) -> u32;
    fn pf_fw_arqlen(&self) -> u32;
    fn pf_fw_arqh(&self) -> u32;
    fn pf_fw_arqt(&self) -> u32;
    fn glv_gotcl(&self, vsi: u16) -> u32;
    fn glv_gotch(&self, vsi: u16) -> u32;
    fn glv_gorcl(&self, vsi: u16) -> u32;
    fn glv_gorch(&self, vsi: u16) -> u32;
}

/// Concrete register map for the Intel E810 (Ice Lake) NIC.
pub struct E810Registers;

impl RegisterMap for E810Registers {
    #[inline]
    fn qtx_comm_dbell(&self, q: u32) -> u32 {
        qtx_comm_dbell(q)
    }
    #[inline]
    fn qtx_comm_head(&self, q: u32) -> u32 {
        qtx_comm_head(q)
    }
    #[inline]
    fn qrx_tail(&self, q: u32) -> u32 {
        qrx_tail(q)
    }
    #[inline]
    fn qrx_ctrl(&self, q: u32) -> u32 {
        qrx_ctrl(q)
    }
    #[inline]
    fn qrx_context(&self, i: u32, q: u32) -> u32 {
        qrx_context(i, q)
    }
    #[inline]
    fn qrxflxp_cntxt(&self, q: u32) -> u32 {
        qrxflxp_cntxt(q)
    }
    #[inline]
    fn pflan_rx_qalloc(&self) -> u32 {
        PFLAN_RX_QALLOC
    }
    #[inline]
    fn pflan_tx_qalloc(&self) -> u32 {
        PFLAN_TX_QALLOC
    }
    #[inline]
    fn pf_fw_atqbal(&self) -> u32 {
        PF_FW_ATQBAL
    }
    #[inline]
    fn pf_fw_atqbah(&self) -> u32 {
        PF_FW_ATQBAH
    }
    #[inline]
    fn pf_fw_atqlen(&self) -> u32 {
        PF_FW_ATQLEN
    }
    #[inline]
    fn pf_fw_atqh(&self) -> u32 {
        PF_FW_ATQH
    }
    #[inline]
    fn pf_fw_atqt(&self) -> u32 {
        PF_FW_ATQT
    }
    #[inline]
    fn pf_fw_arqbal(&self) -> u32 {
        PF_FW_ARQBAL
    }
    #[inline]
    fn pf_fw_arqbah(&self) -> u32 {
        PF_FW_ARQBAH
    }
    #[inline]
    fn pf_fw_arqlen(&self) -> u32 {
        PF_FW_ARQLEN
    }
    #[inline]
    fn pf_fw_arqh(&self) -> u32 {
        PF_FW_ARQH
    }
    #[inline]
    fn pf_fw_arqt(&self) -> u32 {
        PF_FW_ARQT
    }
    #[inline]
    fn glv_gotcl(&self, vsi: u16) -> u32 {
        glv_gotcl(vsi)
    }
    #[inline]
    fn glv_gotch(&self, vsi: u16) -> u32 {
        glv_gotch(vsi)
    }
    #[inline]
    fn glv_gorcl(&self, vsi: u16) -> u32 {
        glv_gorcl(vsi)
    }
    #[inline]
    fn glv_gorch(&self, vsi: u16) -> u32 {
        glv_gorch(vsi)
    }
}
