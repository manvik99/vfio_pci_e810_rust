//! High-level Admin Queue command wrappers.
//!
//! Each function corresponds to one Admin Queue command used by the driver.
//! They build the appropriate [`IceAqDesc`], call [`aq_send_cmd`], and parse
//! the firmware response.
//!
//! All functions match their C counterparts in `main.c` exactly.

use crate::admin_queue::{aq_send_cmd, AqRingCtx};
use crate::context::{set_ctx_bits, TLAN_CTX_INFO};
use crate::descriptor::*;
use crate::error::{DriverError, Result};
use crate::mmio::MmioRegion;

use log::info;

// =========================================================================
// aq_get_fw_ver
// =========================================================================

/// Query firmware and API version via GET_VER (opcode 0x0001).
///
/// Prints the version info and returns `Ok(())`.
pub fn aq_get_fw_ver(bar0: &MmioRegion, atq: &mut AqRingCtx) -> Result<()> {
    let mut desc = IceAqDesc::new_direct(ICE_AQC_OPC_GET_VER);
    aq_send_cmd(bar0, atq, &mut desc, None)?;

    let ver = unsafe { desc.params_as::<IceAqcGetVer>() };
    info!(
        "Firmware: {}.{}.{} build {} branch {}",
        ver.fw_major,
        ver.fw_minor,
        ver.fw_patch,
        u32::from_le(ver.fw_build),
        ver.fw_branch
    );
    info!(
        "API: {}.{}.{} branch {}",
        ver.api_major, ver.api_minor, ver.api_patch, ver.api_branch
    );

    Ok(())
}

// =========================================================================
// aq_manage_mac_read
// =========================================================================

/// Read the LAN MAC address and logical port from firmware.
///
/// Returns `(mac, lport)` on success.
pub fn aq_manage_mac_read(
    bar0: &MmioRegion,
    atq: &mut AqRingCtx,
) -> Result<([u8; ETHER_ADDR_LEN], u8)> {
    let mut desc = IceAqDesc::new_direct(ICE_AQC_OPC_MANAGE_MAC_READ);

    // Response buffer: up to 8 mac read response entries
    let mut resp_buf = [0u8; std::mem::size_of::<IceAqcManageMacReadResp>() * 8];
    aq_send_cmd(bar0, atq, &mut desc, Some(&mut resp_buf))?;

    let cmd = unsafe { desc.params_as::<IceAqcManageMacRead>() };
    let flags = u16::from_le(cmd.flags) & ICE_AQC_MAN_MAC_READ_M;

    if flags & ICE_AQC_MAN_MAC_LAN_ADDR_VALID == 0 {
        log::warn!(
            "LAN MAC not marked valid by firmware (flags=0x{:04x})",
            flags
        );
    }

    let num_addr = cmd.num_addr.min(8);
    let resp_entries: &[IceAqcManageMacReadResp] = unsafe {
        std::slice::from_raw_parts(
            resp_buf.as_ptr() as *const IceAqcManageMacReadResp,
            num_addr as usize,
        )
    };

    for entry in resp_entries {
        if entry.addr_type == ICE_AQC_MAN_MAC_ADDR_TYPE_LAN {
            let mut mac = [0u8; ETHER_ADDR_LEN];
            mac.copy_from_slice(&entry.mac_addr);
            info!(
                "MAC: {:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
                mac[0], mac[1], mac[2], mac[3], mac[4], mac[5]
            );
            return Ok((mac, entry.lport_num));
        }
    }

    Err(DriverError::NoLanMac)
}

// =========================================================================
// aq_get_default_vsi_and_lport
// =========================================================================

/// Discover the default VSI number and physical logical port via GET_SW_CFG.
///
/// Returns `(vsi_num, lport)` on success.
pub fn aq_get_default_vsi_and_lport(bar0: &MmioRegion, atq: &mut AqRingCtx) -> Result<(u16, u8)> {
    let mut got_vsi = false;
    let mut got_lport = false;
    let mut vsi_num: u16 = 0;
    let mut lport: u8 = 0;
    let mut req_desc: u16 = 0;

    loop {
        let mut buf = [0u8; 256 * std::mem::size_of::<IceAqcGetSwCfgRespElem>()];
        let mut desc = IceAqDesc::new_direct(ICE_AQC_OPC_GET_SW_CFG);

        // Set the starting element
        {
            let sw_conf = unsafe { desc.params_as_mut::<IceAqcGetSwCfg>() };
            sw_conf.element = req_desc.to_le();
        }

        aq_send_cmd(bar0, atq, &mut desc, Some(&mut buf))?;

        let sw_conf = unsafe { desc.params_as::<IceAqcGetSwCfg>() };
        req_desc = u16::from_le(sw_conf.element);
        let num_elems = u16::from_le(sw_conf.num_elems)
            .min((buf.len() / std::mem::size_of::<IceAqcGetSwCfgRespElem>()) as u16);

        let elems: &[IceAqcGetSwCfgRespElem] = unsafe {
            std::slice::from_raw_parts(
                buf.as_ptr() as *const IceAqcGetSwCfgRespElem,
                num_elems as usize,
            )
        };

        for elem in elems {
            let vsi_port_num = u16::from_le(elem.vsi_port_num);
            let pf_vf_num = u16::from_le(elem.pf_vf_num);
            let num = vsi_port_num & ICE_AQC_GET_SW_CONF_RESP_VSI_PORT_NUM_M;
            let elem_type = ((vsi_port_num & ICE_AQC_GET_SW_CONF_RESP_TYPE_M)
                >> ICE_AQC_GET_SW_CONF_RESP_TYPE_S) as u8;
            let is_vf = pf_vf_num & ICE_AQC_GET_SW_CONF_RESP_IS_VF != 0;

            if is_vf {
                continue;
            }

            if elem_type == ICE_AQC_GET_SW_CONF_RESP_PHYS_PORT && !got_lport {
                lport = (num & 0xFF) as u8;
                got_lport = true;
            }

            if elem_type == ICE_AQC_GET_SW_CONF_RESP_VSI && !got_vsi {
                vsi_num = num;
                got_vsi = true;
            }
        }

        if req_desc == 0 {
            break;
        }
    }

    if !got_vsi {
        return Err(DriverError::DiscoveryFailed(
            "default VSI number from GET_SW_CFG",
        ));
    }
    if !got_lport {
        return Err(DriverError::DiscoveryFailed(
            "physical lport from GET_SW_CFG",
        ));
    }

    Ok((vsi_num, lport))
}

// =========================================================================
// aq_get_qparent_teid
// =========================================================================

/// Discover the queue parent TEID from the default scheduler topology.
///
/// If `override_teid` is `Some(teid)`, uses that value directly without querying.
pub fn aq_get_qparent_teid(
    bar0: &MmioRegion,
    atq: &mut AqRingCtx,
    lport: u8,
    override_teid: Option<u32>,
    dump_topo: bool,
) -> Result<u32> {
    if let Some(teid) = override_teid {
        log::info!(
            "[vfio_pci_e810_rust] using override qparent_teid=0x{:08x}",
            teid
        );
        return Ok(teid);
    }

    let mut topo_buf = [0u8; ICE_AQ_MAX_BUF_LEN];
    let mut desc = IceAqDesc::new_direct(ICE_AQC_OPC_GET_DFLT_TOPO);

    {
        let topo_cmd = unsafe { desc.params_as_mut::<IceAqcGetTopo>() };
        topo_cmd.port_num = lport;
    }

    aq_send_cmd(bar0, atq, &mut desc, Some(&mut topo_buf))?;

    let num_branches = unsafe { desc.params_as::<IceAqcGetTopo>() }.num_branches;

    if dump_topo {
        dump_topo_response(&topo_buf, num_branches);
    }

    if num_branches < 1 || num_branches > 8 {
        return Err(DriverError::Msg(format!(
            "GET_DFLT_TOPO invalid num_branches={}",
            num_branches
        )));
    }

    // Parse first branch
    let topo: &IceAqcGetTopoElem = unsafe { &*(topo_buf.as_ptr() as *const IceAqcGetTopoElem) };
    let num_elems = u16::from_le(topo.hdr.num_elems);

    if num_elems < 2 || num_elems > ICE_AQC_TOPO_MAX_LEVEL_NUM as u16 {
        return Err(DriverError::Msg(format!(
            "GET_DFLT_TOPO invalid num_elems={}",
            num_elems
        )));
    }

    let last = &topo.generic[num_elems as usize - 1];
    let qparent_teid = if last.data.elem_type == ICE_AQC_ELEM_TYPE_LEAF {
        u32::from_le(topo.generic[num_elems as usize - 2].node_teid)
    } else {
        u32::from_le(last.node_teid)
    };

    log::info!(
        "[vfio_pci_e810_rust] selected qparent_teid=0x{:08x}",
        qparent_teid
    );
    Ok(qparent_teid)
}

/// Dump topology response for debugging (matching C `dump_topo_response`).
fn dump_topo_response(buf: &[u8], num_branches: u8) {
    let topo_size = std::mem::size_of::<IceAqcGetTopoElem>();
    let max_branches = buf.len() / topo_size;

    let branches = if num_branches == 0 || num_branches as usize > max_branches {
        max_branches
    } else {
        num_branches as usize
    };

    log::info!(
        "[vfio_pci_e810_rust] topo dump: branches={} (max={})",
        branches,
        max_branches
    );

    for b in 0..branches {
        let topo: &IceAqcGetTopoElem =
            unsafe { &*(buf.as_ptr().add(b * topo_size) as *const IceAqcGetTopoElem) };
        let num_elems = u16::from_le(topo.hdr.num_elems).min(ICE_AQC_TOPO_MAX_LEVEL_NUM as u16);

        log::info!(
            "  branch {}: parent_teid=0x{:08x} num_elems={}",
            b,
            u32::from_le(topo.hdr.parent_teid),
            num_elems
        );

        for i in 0..num_elems as usize {
            let e = &topo.generic[i];
            log::info!(
                "    [{}] type={} node_teid=0x{:08x} parent_teid=0x{:08x} valid=0x{:02x}",
                i,
                e.data.elem_type,
                u32::from_le(e.node_teid),
                u32::from_le(e.parent_teid),
                e.data.valid_sections
            );
        }
    }
}

// =========================================================================
// aq_add_rx_mac_rule
// =========================================================================

/// Add an Rx MAC switch rule for the given MAC address and VSI.
///
/// Returns the rule index on success (used for later removal).
pub fn aq_add_rx_mac_rule(
    bar0: &MmioRegion,
    atq: &mut AqRingCtx,
    mac: &[u8; ETHER_ADDR_LEN],
    lport: u8,
    vsi_num: u16,
) -> Result<u16> {
    static DUMMY_ETH_HEADER: [u8; ICE_DUMMY_ETH_HDR_LEN] = [
        0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x02, 0x00, 0x00, 0x00, 0x00, 0x00, 0x81, 0x00, 0x00,
        0x00,
    ];

    let mut rule = SwRuleLkupRxTx::default();
    rule.hdr_type = (ICE_AQC_SW_RULES_T_LKUP_RX).to_le();
    rule.recipe_id = (ICE_SW_LKUP_MAC).to_le();
    rule.src = (lport as u16).to_le();

    let mut act: u32 = 0;
    act |= ((vsi_num as u32) << ICE_SINGLE_ACT_VSI_ID_S) & ICE_SINGLE_ACT_VSI_ID_M;
    act |= ICE_SINGLE_ACT_VSI_FORWARDING | ICE_SINGLE_ACT_VALID_BIT;
    rule.act = act.to_le();
    rule.hdr_len = (ICE_DUMMY_ETH_HDR_LEN as u16).to_le();

    // Copy dummy header, then overwrite dst MAC
    rule.hdr_data = DUMMY_ETH_HEADER;
    rule.hdr_data[..ETHER_ADDR_LEN].copy_from_slice(mac);

    let mut desc = IceAqDesc::new_direct(ICE_AQC_OPC_ADD_SW_RULES);
    {
        let flags = u16::from_le(desc.flags) | ICE_AQ_FLAG_RD;
        desc.flags = flags.to_le();
        let sw = unsafe { desc.params_as_mut::<IceAqcSwRules>() };
        sw.num_rules_fltr_entry_index = 1u16.to_le();
    }

    let rule_bytes: &mut [u8] = unsafe {
        std::slice::from_raw_parts_mut(
            &mut rule as *mut SwRuleLkupRxTx as *mut u8,
            std::mem::size_of::<SwRuleLkupRxTx>(),
        )
    };

    aq_send_cmd(bar0, atq, &mut desc, Some(rule_bytes))?;

    let rule_idx = u16::from_le(rule.index);
    log::info!("[vfio_pci_e810_rust] ADD_SW_RULES RX MAC index={}", rule_idx);
    Ok(rule_idx)
}

// =========================================================================
// aq_remove_sw_rule_best_effort
// =========================================================================

/// Remove a switch rule (best-effort, does not propagate errors).
pub fn aq_remove_sw_rule_best_effort(
    bar0: &MmioRegion,
    atq: &mut AqRingCtx,
    rule_type: u16,
    rule_idx: u16,
) {
    if rule_idx == u16::MAX {
        return;
    }

    let mut rule = SwRuleLkupRxTx::default();
    rule.hdr_type = rule_type.to_le();
    rule.index = rule_idx.to_le();

    let mut desc = IceAqDesc::new_direct(ICE_AQC_OPC_REMOVE_SW_RULES);
    {
        let flags = u16::from_le(desc.flags) | ICE_AQ_FLAG_RD;
        desc.flags = flags.to_le();
        let sw = unsafe { desc.params_as_mut::<IceAqcSwRules>() };
        sw.num_rules_fltr_entry_index = 1u16.to_le();
    }

    let rule_bytes: &mut [u8] = unsafe {
        std::slice::from_raw_parts_mut(
            &mut rule as *mut SwRuleLkupRxTx as *mut u8,
            std::mem::size_of::<SwRuleLkupRxTx>(),
        )
    };

    match aq_send_cmd(bar0, atq, &mut desc, Some(rule_bytes)) {
        Ok(()) => log::info!("[vfio_pci_e810_rust] removed switch rule {}", rule_idx),
        Err(e) => log::warn!(
            "[vfio_pci_e810_rust] warning: failed to remove switch rule {}: {}",
            rule_idx,
            e
        ),
    }
}

// =========================================================================
// add_tx_queues
// =========================================================================

/// Tx queue info needed for the ADD_TXQS command.
pub struct TxQueueSetupInfo {
    pub txq_id: u16,
    pub tx_desc_iova: u64,
    pub tx_desc_count: u16,
}

/// Add Tx queues via ADD_TXQS (opcode 0x0C30).
///
/// Builds the variable-length queue group buffer with embedded Tx LAN context
/// and scheduler element info, then sends the command.
pub fn add_tx_queues(
    bar0: &MmioRegion,
    atq: &mut AqRingCtx,
    lport: u8,
    vsi_num: u16,
    qparent_teid: u32,
    queues: &[TxQueueSetupInfo],
) -> Result<()> {
    let count = queues.len().min(255) as u8;
    if count == 0 {
        return Err(DriverError::Msg("add_tx_queues: count=0".into()));
    }

    // Build the buffer: header + count * perq entries
    let hdr_size = std::mem::size_of::<IceAqcAddTxQgrpHdr>();
    let perq_size = std::mem::size_of::<IceAqcAddTxqsPerq>();
    let buf_size = hdr_size + count as usize * perq_size;
    let mut buf = vec![0u8; buf_size];

    // Fill header
    {
        let hdr = unsafe { &mut *(buf.as_mut_ptr() as *mut IceAqcAddTxQgrpHdr) };
        hdr.parent_teid = qparent_teid.to_le();
        hdr.num_txqs = count;
    }

    // Fill per-queue entries
    for (i, qi) in queues.iter().take(count as usize).enumerate() {
        let perq = unsafe {
            &mut *(buf.as_mut_ptr().add(hdr_size + i * perq_size) as *mut IceAqcAddTxqsPerq)
        };

        // Build Tx LAN context
        let mut tlan = IceTlanCtx::default();
        tlan.port_num = lport;
        tlan.qlen = qi.tx_desc_count as u32;
        tlan.base = qi.tx_desc_iova >> 7;
        tlan.pf_num = 0;
        tlan.vmvf_type = ICE_TLAN_CTX_VMVF_TYPE_PF;
        tlan.src_vsi = vsi_num;
        tlan.tso_ena = 1;
        tlan.internal_usage_flag = 1;
        tlan.tso_qnum = qi.txq_id;
        tlan.legacy_int = 1;

        perq.txq_id = qi.txq_id.to_le();

        // Pack tlan context into perq.txq_ctx
        unsafe {
            set_ctx_bits(
                &tlan as *const IceTlanCtx as *const u8,
                &mut perq.txq_ctx,
                TLAN_CTX_INFO,
            );
        }

        // Scheduler element info
        perq.info.valid_sections =
            ICE_AQC_ELEM_VALID_GENERIC | ICE_AQC_ELEM_VALID_CIR | ICE_AQC_ELEM_VALID_EIR;
        perq.info.generic = 0;
        perq.info.cir_bw.bw_profile_idx = ICE_SCHED_DFLT_RL_PROF_ID.to_le();
        perq.info.cir_bw.bw_alloc = ICE_SCHED_DFLT_BW_WT.to_le();
        perq.info.eir_bw.bw_profile_idx = ICE_SCHED_DFLT_RL_PROF_ID.to_le();
        perq.info.eir_bw.bw_alloc = ICE_SCHED_DFLT_BW_WT.to_le();
    }

    let mut desc = IceAqDesc::new_direct(ICE_AQC_OPC_ADD_TXQS);
    {
        let flags = u16::from_le(desc.flags) | ICE_AQ_FLAG_RD;
        desc.flags = flags.to_le();
        let add = unsafe { desc.params_as_mut::<IceAqcAddTxqs>() };
        add.num_qgrps = 1;
    }

    // Log ADD_TXQS parameters before sending (always visible)
    log::info!(
        "[vfio_pci_e810_rust] ADD_TXQS: lport={} vsi={} qparent_teid=0x{:08x} count={}",
        lport,
        vsi_num,
        qparent_teid,
        count
    );
    for (i, qi) in queues.iter().enumerate() {
        log::info!(
            "[vfio_pci_e810_rust] ADD_TXQS q[{}]: txq_id={} desc_iova=0x{:016x} desc_count={} base=0x{:016x}",
            i,
            qi.txq_id,
            qi.tx_desc_iova,
            qi.tx_desc_count,
            qi.tx_desc_iova >> 7,
        );
    }
    {
        let mut hex = String::new();
        for (i, b) in buf.iter().enumerate() {
            if i % 16 == 0 {
                hex.push_str(&format!("\n  {:04x}:", i));
            }
            hex.push_str(&format!(" {:02x}", b));
        }
        log::info!(
            "[vfio_pci_e810_rust] ADD_TXQS buf ({} bytes):{}",
            buf.len(),
            hex
        );
    }

    aq_send_cmd(bar0, atq, &mut desc, Some(&mut buf))?;

    // Log response
    let mut resp_parts = Vec::new();
    for i in 0..count as usize {
        let perq =
            unsafe { &*(buf.as_ptr().add(hdr_size + i * perq_size) as *const IceAqcAddTxqsPerq) };
        resp_parts.push(format!(
            "txq_id={} q_teid=0x{:x}",
            u16::from_le(perq.txq_id),
            u32::from_le(perq.q_teid)
        ));
    }
    log::info!(
        "[vfio_pci_e810_rust] ADD_TXQS resp: {}",
        resp_parts.join(" ")
    );

    Ok(())
}
