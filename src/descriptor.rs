//! Hardware descriptor types for the Intel E810.
//!
//! All structures are `#[repr(C)]` and match the C definitions in `ice_min.h` exactly.
//! Field sizes, alignment, and padding are verified by compile-time assertions.
//!
//! # Layout summary
//!
//! | Struct                      | Size   | C equivalent                        |
//! |-----------------------------|--------|-------------------------------------|
//! | [`IceAqDesc`]               | 32 B   | `struct ice_aq_desc`                |
//! | [`IceTxDesc`]               | 16 B   | `struct ice_tx_desc`                |
//! | [`Ice32bRxFlexDesc`]        | 32 B   | `union ice_32b_rx_flex_desc`        |
//! | [`SwRuleLkupRxTx`]          | 32 B   | `struct my_sw_rule_lkup_rx_tx`      |
//!
//! # Byte order
//!
//! All multi-byte fields that interact with hardware are stored in **little-endian**
//! format.  Users must call `.to_le()` / `u16::from_le()` when reading/writing.

use std::mem;

// =========================================================================
// Constants
// =========================================================================

pub const ETHER_ADDR_LEN: usize = 6;

/// Admin Queue sizing.
pub const ICE_AQ_MAX_BUF_LEN: usize = 4096;
pub const ICE_AQ_LG_BUF: u16 = 512;
pub const ICE_AQ_NUM_DESC: u16 = 64;

/// Data-path descriptor counts and buffer sizes.
pub const ICE_TX_DESC_COUNT: u16 = 128;
pub const ICE_RX_DESC_COUNT: u16 = 128;
pub const ICE_RX_BUF_SIZE: u16 = 2048;
pub const ICE_TX_PKT_BUF_SIZE: u16 = 2048;

/// Tx batching constants.
pub const TX_BURST_SIZE: u16 = 64;
pub const TX_RS_THRESH: u16 = 32;

// =========================================================================
// AQ flag bits
// =========================================================================

pub const ICE_AQ_FLAG_LB: u16 = 1 << 9;
pub const ICE_AQ_FLAG_RD: u16 = 1 << 10;
pub const ICE_AQ_FLAG_BUF: u16 = 1 << 12;
pub const ICE_AQ_FLAG_SI: u16 = 1 << 13;

// =========================================================================
// AQ opcodes
// =========================================================================

pub const ICE_AQC_OPC_GET_VER: u16 = 0x0001;
pub const ICE_AQC_OPC_MANAGE_MAC_READ: u16 = 0x0107;
pub const ICE_AQC_OPC_GET_SW_CFG: u16 = 0x0200;
pub const ICE_AQC_OPC_ADD_SW_RULES: u16 = 0x02A0;
pub const ICE_AQC_OPC_REMOVE_SW_RULES: u16 = 0x02A2;
pub const ICE_AQC_OPC_GET_DFLT_TOPO: u16 = 0x0400;
pub const ICE_AQC_OPC_ADD_TXQS: u16 = 0x0C30;

// =========================================================================
// Manage MAC read constants
// =========================================================================

pub const ICE_AQC_MAN_MAC_LAN_ADDR_VALID: u16 = 1 << 4;
pub const ICE_AQC_MAN_MAC_READ_S: u16 = 4;
pub const ICE_AQC_MAN_MAC_READ_M: u16 = 0xF << ICE_AQC_MAN_MAC_READ_S;
pub const ICE_AQC_MAN_MAC_ADDR_TYPE_LAN: u8 = 0;

// =========================================================================
// Get switch config element parsing constants
// =========================================================================

pub const ICE_AQC_GET_SW_CONF_RESP_VSI_PORT_NUM_M: u16 = 0x03FF;
pub const ICE_AQC_GET_SW_CONF_RESP_TYPE_S: u16 = 14;
pub const ICE_AQC_GET_SW_CONF_RESP_TYPE_M: u16 = 0xC000;
pub const ICE_AQC_GET_SW_CONF_RESP_PHYS_PORT: u8 = 0;
pub const ICE_AQC_GET_SW_CONF_RESP_VSI: u8 = 2;
pub const ICE_AQC_GET_SW_CONF_RESP_IS_VF: u16 = 1 << 15;

// =========================================================================
// Switch rules constants
// =========================================================================

pub const ICE_DUMMY_ETH_HDR_LEN: usize = 16;
pub const ICE_AQC_SW_RULES_T_LKUP_RX: u16 = 0x0;
pub const ICE_SW_LKUP_MAC: u16 = 1;
pub const ICE_SINGLE_ACT_VSI_FORWARDING: u32 = 0x0;
pub const ICE_SINGLE_ACT_VSI_ID_S: u32 = 4;
pub const ICE_SINGLE_ACT_VSI_ID_M: u32 = 0x3FF << ICE_SINGLE_ACT_VSI_ID_S;
pub const ICE_SINGLE_ACT_VALID_BIT: u32 = 1 << 17;

// =========================================================================
// Scheduler / Add TxQ constants
// =========================================================================

pub const ICE_AQC_TOPO_MAX_LEVEL_NUM: usize = 9;
pub const ICE_AQC_ELEM_TYPE_LEAF: u8 = 0x5;
pub const ICE_AQC_ELEM_VALID_GENERIC: u8 = 1 << 0;
pub const ICE_AQC_ELEM_VALID_CIR: u8 = 1 << 1;
pub const ICE_AQC_ELEM_VALID_EIR: u8 = 1 << 2;
pub const ICE_SCHED_DFLT_RL_PROF_ID: u16 = 0;
pub const ICE_SCHED_DFLT_BW_WT: u16 = 4;

// =========================================================================
// Rx context / descriptor constants
// =========================================================================

pub const ICE_RXDID_FLEX_NIC: u32 = 2;
pub const ICE_RX_DTYPE_NO_SPLIT: u8 = 0;
pub const ICE_RLAN_CTX_DBUF_S: u32 = 7;
pub const ICE_RXQ_CTX_SIZE_DWORDS: usize = 8;

pub const ICE_RX_FLX_DESC_PKT_LEN_M: u16 = 0x3FFF;
pub const ICE_RX_FLEX_DESC_STATUS0_DD_S: u16 = 0;
pub const ICE_RX_FLEX_DESC_STATUS0_EOF_S: u16 = 1;
pub const ICE_RX_FLEX_DESC_STATUS0_RXE_S: u16 = 10;

// =========================================================================
// Tx descriptor constants
// =========================================================================

pub const ICE_TX_DESC_DTYPE_DATA: u64 = 0x0;
pub const ICE_TX_DESC_DTYPE_DESC_DONE: u64 = 0xF;
pub const ICE_TXD_QW1_DTYPE_S: u64 = 0;
pub const ICE_TXD_QW1_CMD_S: u64 = 4;
pub const ICE_TXD_QW1_TX_BUF_SZ_S: u64 = 34;
pub const ICE_TX_DESC_CMD_EOP: u16 = 0x0001;
pub const ICE_TX_DESC_CMD_RS: u16 = 0x0002;

// =========================================================================
// Tx context struct field constant
// =========================================================================

pub const ICE_TLAN_CTX_VMVF_TYPE_PF: u8 = 2;

// =========================================================================
// PCI constants
// =========================================================================

pub const PCI_COMMAND_OFF: u64 = 0x04;
pub const PCI_COMMAND_MEM: u16 = 0x2;
pub const PCI_COMMAND_MASTER: u16 = 0x4;

pub const VFIO_PCI_BAR0_REGION_INDEX: u32 = 0;
pub const VFIO_PCI_CONFIG_REGION_INDEX: u32 = 7;

pub const HUGETLBFS_MAGIC: u64 = 0x958458f6;

// =========================================================================
// Admin Queue descriptor (32 bytes)
// =========================================================================

/// The 16-byte params union inside an AQ descriptor.
///
/// In practice we access this as raw bytes and overlay the command-specific
/// structs when needed.  Using a `[u8; 16]` matches the C `union { … } params`
/// size without requiring an actual Rust union for every variant.
#[repr(C)]
#[derive(Clone, Copy)]
pub struct IceAqDesc {
    pub flags: u16,
    pub opcode: u16,
    pub datalen: u16,
    pub retval: u16,
    pub cookie_high: u32,
    pub cookie_low: u32,
    /// Raw 16-byte params union.  Overlay command-specific structs via
    /// [`Self::params_as`] / [`Self::params_as_mut`].
    pub params: [u8; 16],
}

const _: () = assert!(mem::size_of::<IceAqDesc>() == 32);

impl Default for IceAqDesc {
    fn default() -> Self {
        Self {
            flags: 0,
            opcode: 0,
            datalen: 0,
            retval: 0,
            cookie_high: 0,
            cookie_low: 0,
            params: [0u8; 16],
        }
    }
}

impl IceAqDesc {
    /// Create a default "direct" descriptor with the given opcode and SI flag set.
    ///
    /// Equivalent to the C `fill_dflt_direct_desc()`.
    pub fn new_direct(opcode: u16) -> Self {
        Self {
            flags: ICE_AQ_FLAG_SI.to_le(),
            opcode: opcode.to_le(),
            ..Self::default()
        }
    }

    /// Interpret the params region as a reference to `T`.
    ///
    /// # Safety
    ///
    /// `T` must be `#[repr(C)]` and `size_of::<T>() <= 16`.
    pub unsafe fn params_as<T>(&self) -> &T {
        debug_assert!(mem::size_of::<T>() <= 16);
        &*(self.params.as_ptr() as *const T)
    }

    /// Interpret the params region as a mutable reference to `T`.
    ///
    /// # Safety
    ///
    /// `T` must be `#[repr(C)]` and `size_of::<T>() <= 16`.
    pub unsafe fn params_as_mut<T>(&mut self) -> &mut T {
        debug_assert!(mem::size_of::<T>() <= 16);
        &mut *(self.params.as_mut_ptr() as *mut T)
    }
}

// =========================================================================
// AQ command-specific param structs (overlaid on IceAqDesc.params)
// =========================================================================

/// `ice_aqc_generic` — generic 4-dword param layout (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcGeneric {
    pub param0: u32,
    pub param1: u32,
    pub addr_high: u32,
    pub addr_low: u32,
}
const _: () = assert!(mem::size_of::<IceAqcGeneric>() == 16);

/// `ice_aqc_get_ver` — returned in params after GET_VER (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcGetVer {
    pub rom_ver: u32,
    pub fw_build: u32,
    pub fw_branch: u8,
    pub fw_major: u8,
    pub fw_minor: u8,
    pub fw_patch: u8,
    pub api_branch: u8,
    pub api_major: u8,
    pub api_minor: u8,
    pub api_patch: u8,
}
const _: () = assert!(mem::size_of::<IceAqcGetVer>() == 16);

/// `ice_aqc_manage_mac_read` — params for MANAGE_MAC_READ (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcManageMacRead {
    pub flags: u16,
    pub rsvd: [u8; 2],
    pub num_addr: u8,
    pub rsvd1: [u8; 3],
    pub addr_high: u32,
    pub addr_low: u32,
}
const _: () = assert!(mem::size_of::<IceAqcManageMacRead>() == 16);

/// Single entry in the MANAGE_MAC_READ response buffer (8 bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcManageMacReadResp {
    pub lport_num: u8,
    pub addr_type: u8,
    pub mac_addr: [u8; ETHER_ADDR_LEN],
}
const _: () = assert!(mem::size_of::<IceAqcManageMacReadResp>() == 8);

/// `ice_aqc_get_sw_cfg` — params for GET_SW_CFG (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcGetSwCfg {
    pub flags: u16,
    pub element: u16,
    pub num_elems: u16,
    pub rsvd: u16,
    pub addr_high: u32,
    pub addr_low: u32,
}
const _: () = assert!(mem::size_of::<IceAqcGetSwCfg>() == 16);

/// Single element in the GET_SW_CFG response (6 bytes, packed).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcGetSwCfgRespElem {
    pub vsi_port_num: u16,
    pub swid: u16,
    pub pf_vf_num: u16,
}
const _: () = assert!(mem::size_of::<IceAqcGetSwCfgRespElem>() == 6);

/// `ice_aqc_get_topo` — params for GET_DFLT_TOPO (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcGetTopo {
    pub port_num: u8,
    pub num_branches: u8,
    pub reserved1: u16,
    pub reserved2: u32,
    pub addr_high: u32,
    pub addr_low: u32,
}
const _: () = assert!(mem::size_of::<IceAqcGetTopo>() == 16);

/// `ice_aqc_sw_rules` — params for ADD_SW_RULES / REMOVE_SW_RULES (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcSwRules {
    pub num_rules_fltr_entry_index: u16,
    pub reserved: [u8; 6],
    pub addr_high: u32,
    pub addr_low: u32,
}
const _: () = assert!(mem::size_of::<IceAqcSwRules>() == 16);

/// `ice_aqc_add_txqs` — params for ADD_TXQS (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcAddTxqs {
    pub num_qgrps: u8,
    pub reserved: [u8; 3],
    pub reserved1: u32,
    pub addr_high: u32,
    pub addr_low: u32,
}
const _: () = assert!(mem::size_of::<IceAqcAddTxqs>() == 16);

// =========================================================================
// Scheduler / Topology structs (used in AQ command buffers)
// =========================================================================

/// `ice_aqc_elem_info_bw` — bandwidth profile entry (4 bytes).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcElemInfoBw {
    pub bw_profile_idx: u16,
    pub bw_alloc: u16,
}
const _: () = assert!(mem::size_of::<IceAqcElemInfoBw>() == 4);

/// `ice_aqc_txsched_elem` — scheduler element data (12 bytes, packed).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcTxschedElem {
    pub elem_type: u8,
    pub valid_sections: u8,
    pub generic: u8,
    pub flags: u8,
    pub cir_bw: IceAqcElemInfoBw,
    pub eir_bw: IceAqcElemInfoBw,
    pub srl_id: u16,
    pub reserved2: u16,
}
const _: () = assert!(mem::size_of::<IceAqcTxschedElem>() == 16);

/// `ice_aqc_txsched_elem_data` — node in the scheduler tree (24 bytes, packed).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcTxschedElemData {
    pub parent_teid: u32,
    pub node_teid: u32,
    pub data: IceAqcTxschedElem,
}
const _: () = assert!(mem::size_of::<IceAqcTxschedElemData>() == 24);

/// `ice_aqc_txsched_topo_grp_info_hdr` — topology group header (8 bytes, packed).
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcTopoGrpInfoHdr {
    pub parent_teid: u32,
    pub num_elems: u16,
    pub reserved2: u16,
}
const _: () = assert!(mem::size_of::<IceAqcTopoGrpInfoHdr>() == 8);

/// `ice_aqc_get_topo_elem` — one branch in the GET_DFLT_TOPO response.
///
/// Header (8 B) + up to 9 element data entries (24 B each) = 224 bytes.
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct IceAqcGetTopoElem {
    pub hdr: IceAqcTopoGrpInfoHdr,
    pub generic: [IceAqcTxschedElemData; ICE_AQC_TOPO_MAX_LEVEL_NUM],
}
const _: () = assert!(mem::size_of::<IceAqcGetTopoElem>() == 8 + 24 * ICE_AQC_TOPO_MAX_LEVEL_NUM);

impl Default for IceAqcGetTopoElem {
    fn default() -> Self {
        Self {
            hdr: IceAqcTopoGrpInfoHdr::default(),
            generic: [IceAqcTxschedElemData::default(); ICE_AQC_TOPO_MAX_LEVEL_NUM],
        }
    }
}

/// `ice_aqc_add_txqs_perq` — per-queue data in ADD_TXQS (40 bytes, packed).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct IceAqcAddTxqsPerq {
    pub txq_id: u16,
    pub rsvd: [u8; 2],
    pub q_teid: u32,
    pub txq_ctx: [u8; 22],
    pub rsvd2: [u8; 2],
    pub info: IceAqcTxschedElem,
}
const _: () = assert!(mem::size_of::<IceAqcAddTxqsPerq>() == 48);

impl Default for IceAqcAddTxqsPerq {
    fn default() -> Self {
        Self {
            txq_id: 0,
            rsvd: [0; 2],
            q_teid: 0,
            txq_ctx: [0; 22],
            rsvd2: [0; 2],
            info: IceAqcTxschedElem::default(),
        }
    }
}

/// `ice_aqc_add_tx_qgrp` header — the variable-length queue group for ADD_TXQS.
///
/// In C this uses a "struct hack" trailing array.  In Rust we represent just the
/// 8-byte header; the per-queue entries are serialized separately into a `Vec<u8>`.
#[repr(C, packed)]
#[derive(Clone, Copy, Default)]
pub struct IceAqcAddTxQgrpHdr {
    pub parent_teid: u32,
    pub num_txqs: u8,
    pub rsvd: [u8; 3],
}
const _: () = assert!(mem::size_of::<IceAqcAddTxQgrpHdr>() == 8);

// =========================================================================
// Switch rule struct (used in ADD_SW_RULES / REMOVE_SW_RULES buffer)
// =========================================================================

/// `my_sw_rule_lkup_rx_tx` — a switch rule for Rx/Tx MAC lookup.
///
/// This matches the C `struct my_sw_rule_lkup_rx_tx` exactly (32 bytes packed).
#[repr(C, packed)]
#[derive(Clone, Copy)]
pub struct SwRuleLkupRxTx {
    pub hdr_type: u16,
    pub hdr_status: u16,
    pub recipe_id: u16,
    pub src: u16,
    pub act: u32,
    pub index: u16,
    pub hdr_len: u16,
    pub hdr_data: [u8; ICE_DUMMY_ETH_HDR_LEN],
}
const _: () = assert!(mem::size_of::<SwRuleLkupRxTx>() == 32);

impl Default for SwRuleLkupRxTx {
    fn default() -> Self {
        Self {
            hdr_type: 0,
            hdr_status: 0,
            recipe_id: 0,
            src: 0,
            act: 0,
            index: 0,
            hdr_len: 0,
            hdr_data: [0u8; ICE_DUMMY_ETH_HDR_LEN],
        }
    }
}

// =========================================================================
// Tx descriptor (16 bytes)
// =========================================================================

/// `ice_tx_desc` — a single Tx descriptor (16 bytes).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceTxDesc {
    pub buf_addr: u64,
    pub cmd_type_offset_bsz: u64,
}
const _: () = assert!(mem::size_of::<IceTxDesc>() == 16);

// =========================================================================
// Rx flex descriptor (32 bytes)
// =========================================================================

/// The "read" format of the 32-byte Rx flex descriptor (filled by SW before
/// passing to HW).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RxFlexDescRead {
    pub pkt_addr: u64,
    pub hdr_addr: u64,
    pub rsvd1: u64,
    pub rsvd2: u64,
}
const _: () = assert!(mem::size_of::<RxFlexDescRead>() == 32);

/// The "write-back" format of the 32-byte Rx flex descriptor (filled by HW
/// after receiving a packet).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct RxFlexDescWb {
    pub rxdid: u8,
    pub mir_id_umb_cast: u8,
    pub ptype_flex_flags0: u16,
    pub pkt_len: u16,
    pub hdr_len_sph_flex_flags1: u16,
    pub status_error0: u16,
    pub l2tag1: u16,
    pub rss_hash: u32,
    pub status_error1: u16,
    pub flex_flags2: u8,
    pub ts_low: u8,
    pub l2tag2_1st: u16,
    pub l2tag2_2nd: u16,
    pub flow_id: u32,
    pub flex_ts: u32, // union of (rsvd+flow_id_ipv6) and ts_high
}
const _: () = assert!(mem::size_of::<RxFlexDescWb>() == 32);

/// `union ice_32b_rx_flex_desc` — represented as a Rust union.
///
/// The caller must know which variant is valid (read format before HW processes
/// it, wb format after the DD bit is set).
#[repr(C)]
#[derive(Clone, Copy)]
pub union Ice32bRxFlexDesc {
    pub read: RxFlexDescRead,
    pub wb: RxFlexDescWb,
}
const _: () = assert!(mem::size_of::<Ice32bRxFlexDesc>() == 32);

impl Default for Ice32bRxFlexDesc {
    fn default() -> Self {
        Self {
            read: RxFlexDescRead::default(),
        }
    }
}

// =========================================================================
// Rx/Tx queue context structs (used for set_ctx_bits packing)
// =========================================================================

/// `ice_rlan_ctx` — Rx LAN queue context (matches the C struct byte-for-byte
/// in field layout, though Rust padding may differ — only used with
/// `set_ctx_bits` which accesses fields by offset).
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceRlanCtx {
    pub head: u16,
    pub cpuid: u16,
    pub base: u64,
    pub qlen: u16,
    pub dbuf: u16,
    pub hbuf: u16,
    pub dtype: u8,
    pub dsize: u8,
    pub crcstrip: u8,
    pub l2tsel: u8,
    pub hsplit_0: u8,
    pub hsplit_1: u8,
    pub showiv: u8,
    pub rxmax: u32,
    pub tphrdesc_ena: u8,
    pub tphwdesc_ena: u8,
    pub tphdata_ena: u8,
    pub tphhead_ena: u8,
    pub lrxqthresh: u16,
    pub prefena: u8,
}

/// `ice_tlan_ctx` — Tx LAN queue context.
#[repr(C)]
#[derive(Clone, Copy, Default)]
pub struct IceTlanCtx {
    pub base: u64,
    pub port_num: u8,
    pub cgd_num: u16,
    pub pf_num: u8,
    pub vmvf_num: u16,
    pub vmvf_type: u8,
    pub src_vsi: u16,
    pub tsyn_ena: u8,
    pub internal_usage_flag: u8,
    pub alt_vlan: u8,
    pub cpuid: u16,
    pub wb_mode: u8,
    pub tphrd_desc: u8,
    pub tphrd: u8,
    pub tphwr_desc: u8,
    pub cmpq_id: u16,
    pub qnum_in_func: u16,
    pub itr_notification_mode: u8,
    pub adjust_prof_id: u8,
    pub qlen: u32,
    pub quanta_prof_idx: u8,
    pub tso_ena: u8,
    pub tso_qnum: u16,
    pub legacy_int: u8,
    pub drop_ena: u8,
    pub cache_prof_idx: u8,
    pub pkt_shaper_prof_idx: u8,
    pub int_q_state: u8,
    pub tail: u16,
}
