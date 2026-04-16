//! Top-level driver struct and operational modes.
//!
//! [`IceDriver`] ties together all subsystems (VFIO, DMA, Admin Queue, Rx, Tx)
//! and implements the four operational modes:
//!
//! * **[`run_rx_listen`](IceDriver::run_rx_listen)** — receive and print a single packet.
//! * **[`run_rx_reflect`](IceDriver::run_rx_reflect)** — receive packets and reflect them
//!   back with swapped MAC addresses.
//! * **[`run_tx_send`](IceDriver::run_tx_send)** — send a fixed number of packets with
//!   configurable interval.
//! * **[`run_tx_bench`](IceDriver::run_tx_bench)** — multi-queue high-throughput benchmark
//!   with per-second Gbps reports.
//!
//! All modes match the C implementation exactly.

use crate::admin_queue::{adminq_hw_init, AqRingCtx};
use crate::aq_commands::{
    add_tx_queues, aq_add_rx_mac_rule, aq_get_default_vsi_and_lport, aq_get_fw_ver,
    aq_get_qparent_teid, aq_manage_mac_read, aq_remove_sw_rule_best_effort, TxQueueSetupInfo,
};
use crate::descriptor::*;
use crate::dma::{calculate_dma_size, DmaBlock, DmaLayout};
use crate::error::{DriverError, Result};
use crate::mmio::MmioRegion;
use crate::registers;
use crate::rx::{
    dump_mdet_regs, dump_rx_desc_snapshot, poll_one_rx_desc, poll_one_rx_packet, rearm_rx_desc,
    rearm_rx_desc_no_advance, setup_and_enable_rxq, RxPollResult, RxRing,
};
use crate::tx::{tx_ring_init_all, TxEnqueueResult, TxqCtx};
use crate::vfio::VfioDevice;

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

// =========================================================================
// Configuration
// =========================================================================

/// Driver configuration parsed from CLI arguments.
pub struct DriverConfig {
    /// PCI BDF address (e.g. "0000:17:00.0").
    pub bdf: String,
    /// Number of Tx queues.
    pub txq_count: u16,
    /// Number of descriptors per Tx queue.
    pub tx_desc_count: u16,
    /// Use hugepages for DMA memory.
    pub use_hugepages: bool,
    /// Hugepage mount directory.
    pub hugepage_dir: String,
    /// Dump scheduler topology.
    pub dump_topo: bool,
    /// Override queue parent TEID.
    pub qparent_override: Option<u32>,
    /// Pin benchmark threads to CPUs.
    pub pin_cpus: bool,
}

impl Default for DriverConfig {
    fn default() -> Self {
        Self {
            bdf: String::new(),
            txq_count: 1,
            tx_desc_count: ICE_TX_DESC_COUNT,
            use_hugepages: false,
            hugepage_dir: "/mnt/huge".to_string(),
            dump_topo: false,
            qparent_override: None,
            pin_cpus: false,
        }
    }
}

// =========================================================================
// I/O context — MAC, VSI, lport, qparent
// =========================================================================

/// I/O context discovered during initialization.
struct IoCtx {
    mac: [u8; ETHER_ADDR_LEN],
    lport: u8,
    vsi_num: u16,
    qparent_teid: u32,
}

// =========================================================================
// IceDriver
// =========================================================================

/// Top-level driver state, owning all VFIO, DMA, and ring resources.
pub struct IceDriver {
    vfio: VfioDevice,
    dma: DmaBlock,
    #[allow(dead_code)]
    layout: DmaLayout,
    atq: AqRingCtx,
    #[allow(dead_code)]
    arq: AqRingCtx,
    rx_ring: RxRing,
    txqs: Vec<TxqCtx>,
    io: IoCtx,
    config: DriverConfig,
}

impl IceDriver {
    /// Construct an `IceDriver` from pre-built components.
    ///
    /// Used by [`crate::ffi::IceDriver::from_handoff`] and by tests.
    pub(crate) fn from_parts(
        vfio: VfioDevice,
        dma: DmaBlock,
        layout: DmaLayout,
        atq: AqRingCtx,
        arq: AqRingCtx,
        rx_ring: RxRing,
        txqs: Vec<TxqCtx>,
        mac: [u8; 6],
        lport: u8,
        config: DriverConfig,
    ) -> Self {
        Self {
            vfio,
            dma,
            layout,
            atq,
            arq,
            rx_ring,
            txqs,
            io: IoCtx {
                mac,
                lport,
                vsi_num: 0,
                qparent_teid: 0,
            },
            config,
        }
    }

    /// Initialize the driver: VFIO setup, DMA allocation, Admin Queue init,
    /// firmware version query, and MAC address read.
    ///
    /// This matches the C `main()` init sequence up to and including
    /// `aq_manage_mac_read()`.
    pub fn init(config: DriverConfig) -> Result<Self> {
        log::info!("[vfio_pci_e810_rust] opening VFIO device {}", config.bdf);
        let vfio = VfioDevice::open(&config.bdf)?;
        log::info!(
            "[vfio_pci_e810_rust] vfio init done, bar0_size=0x{:x}",
            vfio.bar0.size()
        );

        // Compute DMA size
        let dma_bytes = calculate_dma_size(config.txq_count, config.tx_desc_count);

        // Hugepage support
        let (dma_map_bytes, huge_fd) = if config.use_hugepages {
            log::info!(
                "[vfio_pci_e810_rust] using hugepages from {}",
                config.hugepage_dir
            );
            let (fd, aligned_size, _path) =
                crate::dma::prepare_hugepage_file(&config.hugepage_dir, dma_bytes)?;
            (aligned_size, Some(fd))
        } else {
            (dma_bytes, None)
        };

        // Allocate and map DMA
        let dma = DmaBlock::allocate(vfio.container_fd, dma_map_bytes, huge_fd)?;

        // Layout the DMA block
        let layout = DmaLayout::new(&dma, config.txq_count, config.tx_desc_count)?;

        // Build AQ ring contexts
        let mut atq = AqRingCtx {
            desc: layout.atq.desc,
            desc_iova: layout.atq.desc_iova,
            buf: layout.atq.buf,
            buf_iova: layout.atq.buf_iova,
            count: ICE_AQ_NUM_DESC,
            next_to_use: 0,
        };
        let mut arq = AqRingCtx {
            desc: layout.arq.desc,
            desc_iova: layout.arq.desc_iova,
            buf: layout.arq.buf,
            buf_iova: layout.arq.buf_iova,
            count: ICE_AQ_NUM_DESC,
            next_to_use: 0,
        };

        // Initialize Admin Queue hardware
        adminq_hw_init(&vfio.bar0, &mut atq, &mut arq)?;
        log::info!("[vfio_pci_e810_rust] adminq initialized, sending GET_VER");

        aq_get_fw_ver(&vfio.bar0, &mut atq)?;
        log::info!("[vfio_pci_e810_rust] GET_VER ok, sending MANAGE_MAC_READ");

        let (mac, lport) = aq_manage_mac_read(&vfio.bar0, &mut atq)?;

        // Build Rx ring (from layout, rxq_id will be set later)
        let rx_ring = RxRing::new(
            layout.rx.desc,
            layout.rx.desc_iova,
            layout.rx.bufs,
            layout.rx.bufs_iova,
            0, // rxq_id set later per-mode
        );

        // Build Tx queue contexts (from layout, txq_ids set later)
        let mut txqs = Vec::with_capacity(config.txq_count as usize);
        for i in 0..config.txq_count as usize {
            txqs.push(TxqCtx::new(
                0, // txq_id set later
                config.tx_desc_count,
                layout.tx_regions[i].desc,
                layout.tx_regions[i].desc_iova,
                layout.tx_regions[i].pkt_bufs,
                layout.tx_regions[i].pkt_iova,
            ));
        }

        Ok(Self {
            vfio,
            dma,
            layout,
            atq,
            arq,
            rx_ring,
            txqs,
            io: IoCtx {
                mac,
                lport,
                vsi_num: 0,
                qparent_teid: 0,
            },
            config,
        })
    }

    /// Reference to the BAR0 MMIO region.
    fn bar0(&self) -> &MmioRegion {
        &self.vfio.bar0
    }

    // =====================================================================
    // Queue allocation helpers
    // =====================================================================

    /// Read PFLAN_RX_QALLOC and return the first Rx queue ID.
    fn get_rx_queue_id(&self) -> Result<u16> {
        let rx_alloc = self.bar0().read32(registers::PFLAN_RX_QALLOC);
        if rx_alloc & registers::PFLAN_RX_QALLOC_VALID_M == 0 {
            return Err(DriverError::QueueAllocInvalid {
                register: "PFLAN_RX_QALLOC",
                value: rx_alloc,
            });
        }
        Ok((rx_alloc & registers::PFLAN_RX_QALLOC_FIRSTQ_M) as u16)
    }

    /// Read PFLAN_TX_QALLOC and assign Tx queue IDs to self.txqs.
    ///
    /// Returns `(first_q, avail_q)`.
    fn assign_tx_queue_ids(&mut self) -> Result<(u16, u16)> {
        let tx_alloc = self.bar0().read32(registers::PFLAN_TX_QALLOC);
        if tx_alloc & registers::PFLAN_TX_QALLOC_VALID_M == 0 {
            return Err(DriverError::QueueAllocInvalid {
                register: "PFLAN_TX_QALLOC",
                value: tx_alloc,
            });
        }

        let first_q = (tx_alloc & registers::PFLAN_TX_QALLOC_FIRSTQ_M) as u16;
        let last_q = ((tx_alloc & registers::PFLAN_TX_QALLOC_LASTQ_M)
            >> registers::PFLAN_TX_QALLOC_LASTQ_S) as u16;
        let avail_q = last_q - first_q + 1;

        if avail_q == 0 {
            return Err(DriverError::Msg(format!(
                "no available TX queues (first={} last={})",
                first_q, last_q
            )));
        }

        let txq_count = self.txqs.len() as u16;
        if txq_count > avail_q {
            log::warn!(
                "[vfio_pci_e810_rust] requested {} tx queues, clamping to {} available",
                txq_count,
                avail_q
            );
            self.txqs.truncate(avail_q as usize);
        }

        for (i, q) in self.txqs.iter_mut().enumerate() {
            q.txq_id = first_q + i as u16;
        }

        Ok((first_q, avail_q))
    }

    /// Discover VSI, lport, and qparent TEID.
    ///
    /// Matches the C init sequence: `aq_get_default_vsi_and_lport` sets both
    /// `vsi_num` and `lport` (overwriting the lport from MAC read, just as C does).
    fn discover_vsi_and_topo(&mut self) -> Result<()> {
        let bar0 = &self.vfio.bar0;
        let (vsi_num, lport) = aq_get_default_vsi_and_lport(bar0, &mut self.atq)?;
        self.io.vsi_num = vsi_num;
        // C overwrites lport with the value from GET_SW_CFG, so we do too.
        self.io.lport = lport;

        let qparent_teid = aq_get_qparent_teid(
            bar0,
            &mut self.atq,
            self.io.lport,
            self.config.qparent_override,
            self.config.dump_topo,
        )?;
        self.io.qparent_teid = qparent_teid;

        Ok(())
    }

    /// Set up Tx queues via the ADD_TXQS AQ command.
    fn add_tx_queues(&mut self, count: usize) -> Result<()> {
        let infos: Vec<TxQueueSetupInfo> = self.txqs[..count]
            .iter()
            .map(|q| TxQueueSetupInfo {
                txq_id: q.txq_id,
                tx_desc_iova: q.desc_iova,
                tx_desc_count: q.desc_count,
            })
            .collect();

        let bar0 = &self.vfio.bar0;
        add_tx_queues(
            bar0,
            &mut self.atq,
            self.io.lport,
            self.io.vsi_num,
            self.io.qparent_teid,
            &infos,
        )
    }

    // =====================================================================
    // rx-listen
    // =====================================================================

    /// Run the rx-listen mode: receive and print a single packet.
    ///
    /// `timeout_ms` is the number of milliseconds to wait (polling at 1ms intervals).
    ///
    /// Matches the C `run_rx_listen()`.
    pub fn run_rx_listen(&mut self, timeout_ms: u32) -> Result<()> {
        let rxq_id = self.get_rx_queue_id()?;
        self.rx_ring.rxq_id = rxq_id;

        let bar0 = &self.vfio.bar0;
        let (vsi_num, lport) = aq_get_default_vsi_and_lport(bar0, &mut self.atq)?;
        self.io.vsi_num = vsi_num;
        self.io.lport = lport; // C overwrites lport here too

        log::info!(
            "[vfio_pci_e810_rust] rx-listen on vsi={} lport={} rxq={} mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x}",
            self.io.vsi_num,
            self.io.lport,
            self.rx_ring.rxq_id,
            self.io.mac[0], self.io.mac[1], self.io.mac[2],
            self.io.mac[3], self.io.mac[4], self.io.mac[5]
        );

        let bar0 = &self.vfio.bar0;
        setup_and_enable_rxq(bar0, &mut self.rx_ring)?;

        let rx_mac_rule_idx;
        let bar0 = &self.vfio.bar0;
        let rule_result = aq_add_rx_mac_rule(
            bar0,
            &mut self.atq,
            &self.io.mac,
            self.io.lport,
            self.io.vsi_num,
        );
        match rule_result {
            Ok(idx) => rx_mac_rule_idx = idx,
            Err(e) => {
                log::error!("[vfio_pci_e810_rust] failed to add RX MAC rule: {}", e);
                return Err(e);
            }
        }

        let bar0 = &self.vfio.bar0;
        let gorc_before = bar0.read_counter64(
            registers::glv_gorcl(self.io.vsi_num),
            registers::glv_gorch(self.io.vsi_num),
        );

        let mut rxpkt = [0u8; 2048];
        let mut result = Err(DriverError::Msg(
            "[vfio_pci_e810_rust] rx-listen timeout".into(),
        ));

        for _i in 0..timeout_ms {
            let bar0 = &self.vfio.bar0;
            match poll_one_rx_packet(bar0, &mut self.rx_ring, &mut rxpkt) {
                Ok(Some(rxlen)) => {
                    if rxlen >= 14 {
                        println!(
                            "RXLISTEN: received {} bytes, dst={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} src={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} ethertype=0x{:02x}{:02x}",
                            rxlen,
                            rxpkt[0], rxpkt[1], rxpkt[2], rxpkt[3], rxpkt[4], rxpkt[5],
                            rxpkt[6], rxpkt[7], rxpkt[8], rxpkt[9], rxpkt[10], rxpkt[11],
                            rxpkt[12], rxpkt[13]
                        );
                    } else {
                        println!("RXLISTEN: received {} bytes", rxlen);
                    }
                    print_payload_dump(&rxpkt, rxlen);
                    result = Ok(());
                    break;
                }
                Ok(None) => {
                    // No packet yet, sleep 1ms
                    std::thread::sleep(Duration::from_millis(1));
                }
                Err(e) => {
                    dump_mdet_regs(&self.vfio.bar0);
                    result = Err(e);
                    break;
                }
            }
        }

        if result.is_err() {
            let bar0 = &self.vfio.bar0;
            let gorc_after = bar0.read_counter64(
                registers::glv_gorcl(self.io.vsi_num),
                registers::glv_gorch(self.io.vsi_num),
            );
            log::warn!(
                "[vfio_pci_e810_rust] rx-listen timeout, VSI{} GORC +{} bytes",
                self.io.vsi_num,
                gorc_after - gorc_before
            );
            dump_rx_desc_snapshot(&self.rx_ring);
            dump_mdet_regs(&self.vfio.bar0);
        }

        let bar0 = &self.vfio.bar0;
        aq_remove_sw_rule_best_effort(
            bar0,
            &mut self.atq,
            ICE_AQC_SW_RULES_T_LKUP_RX,
            rx_mac_rule_idx,
        );

        result
    }

    // =====================================================================
    // rx-reflect
    // =====================================================================

    /// Run the rx-reflect mode: receive packets and bounce them back with
    /// swapped MAC addresses.
    ///
    /// Matches the C `run_rx_reflect()`.
    pub fn run_rx_reflect(&mut self, timeout_ms: u32) -> Result<()> {
        let reflect_batch: u16 = 64;

        // Force single Tx queue for reflect
        if self.txqs.len() != 1 {
            log::warn!(
                "[vfio_pci_e810_rust] rx-reflect uses one TX queue, forcing txq_count=1 (was {})",
                self.txqs.len()
            );
            self.txqs.truncate(1);
        }

        // Get Rx queue
        let rxq_id = self.get_rx_queue_id()?;
        self.rx_ring.rxq_id = rxq_id;

        // Get Tx queue
        self.assign_tx_queue_ids()?;

        // Discover VSI/lport and topology
        self.discover_vsi_and_topo()?;

        // Setup Rx
        {
            let bar0 = &self.vfio.bar0;
            setup_and_enable_rxq(bar0, &mut self.rx_ring)?;
        }

        // Add MAC rule
        let mut rx_mac_rule_idx = u16::MAX;
        {
            let bar0 = &self.vfio.bar0;
            match aq_add_rx_mac_rule(
                bar0,
                &mut self.atq,
                &self.io.mac,
                self.io.lport,
                self.io.vsi_num,
            ) {
                Ok(idx) => rx_mac_rule_idx = idx,
                Err(e) => {
                    log::error!("[vfio_pci_e810_rust] failed to add RX MAC rule: {}", e);
                    let bar0 = &self.vfio.bar0;
                    aq_remove_sw_rule_best_effort(
                        bar0,
                        &mut self.atq,
                        ICE_AQC_SW_RULES_T_LKUP_RX,
                        rx_mac_rule_idx,
                    );
                    return Err(e);
                }
            }
        }

        // Setup Tx queue via AQ
        if let Err(e) = self.add_tx_queues(1) {
            log::error!("[vfio_pci_e810_rust] add tx queues failed: {}", e);
            let bar0 = &self.vfio.bar0;
            aq_remove_sw_rule_best_effort(
                bar0,
                &mut self.atq,
                ICE_AQC_SW_RULES_T_LKUP_RX,
                rx_mac_rule_idx,
            );
            return Err(e);
        }

        tx_ring_init_all(&mut self.txqs);

        let q_txq_id = self.txqs[0].txq_id;
        log::info!(
            "[vfio_pci_e810_rust] rx-reflect on vsi={} lport={} rxq={} txq={} local-mac={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} timeout_ms={}",
            self.io.vsi_num, self.io.lport, self.rx_ring.rxq_id, q_txq_id,
            self.io.mac[0], self.io.mac[1], self.io.mac[2],
            self.io.mac[3], self.io.mac[4], self.io.mac[5],
            timeout_ms
        );

        let bar0 = &self.vfio.bar0;
        let gorc_before = bar0.read_counter64(
            registers::glv_gorcl(self.io.vsi_num),
            registers::glv_gorch(self.io.vsi_num),
        );
        let gotc_before = bar0.read_counter64(
            registers::glv_gotcl(self.io.vsi_num),
            registers::glv_gotch(self.io.vsi_num),
        );

        let start = Instant::now();
        let timeout = Duration::from_millis(timeout_ms as u64);

        let mut rx_pkts: u64 = 0;
        let mut rx_bytes: u64 = 0;
        let mut tx_pkts: u64 = 0;
        let mut tx_bytes: u64 = 0;
        let mut tx_ring_full: u64 = 0;
        let mut rx_short: u64 = 0;
        let mut rx_errors: u64 = 0;
        let mut doorbells: u64 = 0;
        let mut last_status = Instant::now();
        let mut last_status_rx_pkts: u64 = 0;
        let mut last_status_rx_bytes: u64 = 0;
        let mut last_status_tx_pkts: u64 = 0;
        let mut last_status_tx_bytes: u64 = 0;
        let mut poll_empty: u64 = 0;

        // Deferred rearms: RX slots whose buffers are still owned by an in-flight TX
        // descriptor.  Each entry is (tx_slot_index, rx_buf_index).  We only rearm an RX
        // slot after the TX head (ntc) has advanced past the corresponding TX slot.
        let mut pending_rearm: VecDeque<(u16, u16)> = VecDeque::new();

        let mut rc: Result<()> = Ok(());

        while start.elapsed() < timeout {
            let mut enqueued: u16 = 0;
            let mut rx_seen = false;
            let mut tx_blocked = false;

            while enqueued < reflect_batch {
                let bar0 = &self.vfio.bar0;
                match poll_one_rx_desc(bar0, &mut self.rx_ring) {
                    Ok(RxPollResult::Empty) => {
                        poll_empty += 1;
                        break;
                    }
                    Ok(RxPollResult::Packet {
                        index: rx_idx,
                        len: rx_len,
                    }) => {
                        rx_seen = true;

                        if rx_len < 14 {
                            rx_short += 1;
                            let bar0 = &self.vfio.bar0;
                            rearm_rx_desc(bar0, &mut self.rx_ring, rx_idx);
                            continue;
                        }
                        // Zero-copy reflect: swap MACs in-place in the RX buffer,
                        // then point the TX descriptor directly at the RX buffer IOVA.
                        // Save original MACs first so we can restore them if TX is full
                        // (poll_one_rx_desc would return the same slot again on retry).
                        let rxbuf_ptr = unsafe {
                            self.rx_ring
                                .bufs
                                .add(rx_idx as usize * ICE_RX_BUF_SIZE as usize)
                        };
                        let rxbuf_iova =
                            self.rx_ring.bufs_iova + rx_idx as u64 * ICE_RX_BUF_SIZE as u64;

                        let orig_dst_mac: [u8; ETHER_ADDR_LEN] =
                            unsafe { std::ptr::read(rxbuf_ptr as *const [u8; ETHER_ADDR_LEN]) };
                        let orig_src_mac: [u8; ETHER_ADDR_LEN] = unsafe {
                            std::ptr::read(
                                rxbuf_ptr.add(ETHER_ADDR_LEN) as *const [u8; ETHER_ADDR_LEN]
                            )
                        };

                        // dst = original sender's MAC, src = our MAC
                        let new_dst = orig_src_mac;
                        let new_src = self.io.mac;
                        if rx_pkts < 10 {
                            // Read ethertype from bytes [12..14] of the RX buffer
                            let ethertype = unsafe {
                                u16::from_be(std::ptr::read(rxbuf_ptr.add(12) as *const u16))
                            };
                            // Read first 20 raw bytes before MAC swap for hex dump
                            let dump_len = (rx_len as usize).min(20);
                            let raw_bytes: Vec<u8> =
                                unsafe { std::slice::from_raw_parts(rxbuf_ptr, dump_len).to_vec() };
                            log::debug!(
                                "REFLECT[{}]: rx_idx={} rx_len={} ethertype=0x{:04x} old_dst={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} old_src={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} -> new_dst={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} new_src={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} raw_hex={:02x?}",
                                rx_pkts,
                                rx_idx, rx_len, ethertype,
                                orig_dst_mac[0], orig_dst_mac[1], orig_dst_mac[2],
                                orig_dst_mac[3], orig_dst_mac[4], orig_dst_mac[5],
                                orig_src_mac[0], orig_src_mac[1], orig_src_mac[2],
                                orig_src_mac[3], orig_src_mac[4], orig_src_mac[5],
                                new_dst[0], new_dst[1], new_dst[2],
                                new_dst[3], new_dst[4], new_dst[5],
                                new_src[0], new_src[1], new_src[2],
                                new_src[3], new_src[4], new_src[5],
                                raw_bytes,
                            );
                        }
                        unsafe {
                            std::ptr::copy_nonoverlapping(
                                new_dst.as_ptr(),
                                rxbuf_ptr,
                                ETHER_ADDR_LEN,
                            );
                            std::ptr::copy_nonoverlapping(
                                new_src.as_ptr(),
                                rxbuf_ptr.add(ETHER_ADDR_LEN),
                                ETHER_ADDR_LEN,
                            );
                        }

                        // Dump the TX-ready buffer (after MAC swap) for first packet
                        if rx_pkts == 0 {
                            let dump_len = (rx_len as usize).min(20);
                            let tx_ready: Vec<u8> =
                                unsafe { std::slice::from_raw_parts(rxbuf_ptr, dump_len).to_vec() };
                            log::debug!(
                                "TX_READY[0]: iova=0x{:016x} len={} hex={:02x?}",
                                rxbuf_iova, rx_len, tx_ready,
                            );
                        }

                        let tx_slot = self.txqs[0].ntu;
                        let bar0 = &self.vfio.bar0;
                        let enq = self.txqs[0].try_enqueue_zerocopy(bar0, rxbuf_iova, rx_len);

                        match enq {
                            TxEnqueueResult::Enqueued => {
                                // RX buffer is now owned by the in-flight TX descriptor;
                                // defer rearming until TX has processed that slot.
                                pending_rearm.push_back((tx_slot, rx_idx));
                                // Advance rx_ntc now so the next poll_one_rx_desc
                                // skips this consumed descriptor.  The actual rearm
                                // (descriptor + QRX_TAIL write) is deferred until
                                // the TX completes via drain_pending_rearms.
                                self.rx_ring.rx_ntc = (rx_idx + 1) % ICE_RX_DESC_COUNT;

                                // Clear the DD bit so poll_one_rx_desc won't
                                // re-poll this consumed descriptor before it
                                // is eventually rearmed by drain_pending_rearms.
                                unsafe {
                                    let rxd = &mut *self.rx_ring.desc.add(rx_idx as usize);
                                    rxd.wb.status_error0 = 0;
                                }

                                enqueued += 1;
                                rx_pkts += 1;
                                rx_bytes += rx_len as u64;
                                tx_pkts += 1;
                                tx_bytes += rx_len as u64;
                            }
                            TxEnqueueResult::RingFull => {
                                // Restore original MACs so the next retry reflects correctly.
                                unsafe {
                                    std::ptr::copy_nonoverlapping(
                                        orig_dst_mac.as_ptr(),
                                        rxbuf_ptr,
                                        ETHER_ADDR_LEN,
                                    );
                                    std::ptr::copy_nonoverlapping(
                                        orig_src_mac.as_ptr(),
                                        rxbuf_ptr.add(ETHER_ADDR_LEN),
                                        ETHER_ADDR_LEN,
                                    );
                                }
                                tx_ring_full += 1;
                                tx_blocked = true;
                                break;
                            }
                            TxEnqueueResult::Invalid => {
                                // len > 2048 should never happen, but if it does: restore
                                // MACs (buffer goes back to HW) and rearm the slot.
                                unsafe {
                                    std::ptr::copy_nonoverlapping(
                                        orig_dst_mac.as_ptr(),
                                        rxbuf_ptr,
                                        ETHER_ADDR_LEN,
                                    );
                                    std::ptr::copy_nonoverlapping(
                                        orig_src_mac.as_ptr(),
                                        rxbuf_ptr.add(ETHER_ADDR_LEN),
                                        ETHER_ADDR_LEN,
                                    );
                                }
                                rx_errors += 1;
                                let bar0 = &self.vfio.bar0;
                                rearm_rx_desc(bar0, &mut self.rx_ring, rx_idx);
                                continue;
                            }
                        }
                    }
                    Err(e) => {
                        rx_errors += 1;
                        dump_mdet_regs(&self.vfio.bar0);
                        rc = Err(e);
                        break;
                    }
                }
            }

            if rc.is_err() {
                break;
            }

            if enqueued > 0 {
                self.txqs[0].ring_doorbell(&self.vfio.bar0);
                doorbells += 1;
                // Opportunistically drain any RX slots freed up by TX progress.
                self.txqs[0].update_free(&self.vfio.bar0);
                drain_pending_rearms(
                    &self.txqs[0],
                    &self.vfio.bar0,
                    &mut self.rx_ring,
                    &mut pending_rearm,
                );
            }

            if tx_blocked {
                self.txqs[0].update_free(&self.vfio.bar0);
                drain_pending_rearms(
                    &self.txqs[0],
                    &self.vfio.bar0,
                    &mut self.rx_ring,
                    &mut pending_rearm,
                );
                std::thread::sleep(Duration::from_micros(50));
                continue;
            }

            if !rx_seen {
                // Even when no new packets arrive, drain any pending RX
                // descriptor rearms so hardware can refill the ring.
                // Without this, once all descriptors are consumed and
                // deferred, no rearms ever happen and the ring starves.
                if !pending_rearm.is_empty() {
                    self.txqs[0].update_free(&self.vfio.bar0);
                    drain_pending_rearms(
                        &self.txqs[0],
                        &self.vfio.bar0,
                        &mut self.rx_ring,
                        &mut pending_rearm,
                    );
                }
                std::thread::sleep(Duration::from_millis(1));
            }

            // Periodic status every 2 seconds
            if last_status.elapsed() >= Duration::from_secs(2) {
                let elapsed_s = start.elapsed().as_secs_f64();
                let interval_s = last_status.elapsed().as_secs_f64();
                let interval_rx_pkts = rx_pkts - last_status_rx_pkts;
                let interval_rx_bytes = rx_bytes - last_status_rx_bytes;
                let interval_tx_pkts = tx_pkts - last_status_tx_pkts;
                let interval_tx_bytes = tx_bytes - last_status_tx_bytes;
                let rx_mpps = if interval_s > 0.0 {
                    interval_rx_pkts as f64 / interval_s / 1e6
                } else {
                    0.0
                };
                let tx_mpps = if interval_s > 0.0 {
                    interval_tx_pkts as f64 / interval_s / 1e6
                } else {
                    0.0
                };
                let rx_gbps = if interval_s > 0.0 {
                    interval_rx_bytes as f64 * 8.0 / interval_s / 1e9
                } else {
                    0.0
                };
                let tx_gbps = if interval_s > 0.0 {
                    interval_tx_bytes as f64 * 8.0 / interval_s / 1e9
                } else {
                    0.0
                };
                println!(
                    "STATUS t={:.1}s: rx={:.3} Gbps ({:.3} Mpps) tx={:.3} Gbps ({:.3} Mpps) total_rx_pkts={} total_tx_pkts={}",
                    elapsed_s,
                    rx_gbps,
                    rx_mpps,
                    tx_gbps,
                    tx_mpps,
                    rx_pkts,
                    tx_pkts,
                );
                last_status = Instant::now();
                last_status_rx_pkts = rx_pkts;
                last_status_rx_bytes = rx_bytes;
                last_status_tx_pkts = tx_pkts;
                last_status_tx_bytes = tx_bytes;
            }
        }

        self.txqs[0].wait_drain(&self.vfio.bar0, 1000);

        // All TX descriptors are done; rearm any remaining deferred RX slots.
        {
            let bar0 = &self.vfio.bar0;
            for (_, rx_idx) in pending_rearm.drain(..) {
                rearm_rx_desc_no_advance(bar0, &self.rx_ring, rx_idx);
            }
        }

        let elapsed = start.elapsed();
        let bar0 = &self.vfio.bar0;
        let gorc_after = bar0.read_counter64(
            registers::glv_gorcl(self.io.vsi_num),
            registers::glv_gorch(self.io.vsi_num),
        );
        let gotc_after = bar0.read_counter64(
            registers::glv_gotcl(self.io.vsi_num),
            registers::glv_gotch(self.io.vsi_num),
        );

        log::info!(
            "[vfio_pci_e810_rust] rx-reflect done: seconds={:.3} rx_pkts={} rx_bytes={} tx_pkts={} tx_bytes={} tx_ring_full={} rx_short={} rx_errors={} doorbells={} VSI{} GORC_delta={} GOTC_delta={}",
            elapsed.as_secs_f64(),
            rx_pkts, rx_bytes, tx_pkts, tx_bytes,
            tx_ring_full, rx_short, rx_errors, doorbells,
            self.io.vsi_num,
            gorc_after - gorc_before,
            gotc_after - gotc_before
        );

        {
            let bar0 = &self.vfio.bar0;
            aq_remove_sw_rule_best_effort(
                bar0,
                &mut self.atq,
                ICE_AQC_SW_RULES_T_LKUP_RX,
                rx_mac_rule_idx,
            );
        }

        rc
    }

    // =====================================================================
    // tx-send
    // =====================================================================

    /// Run the tx-send mode: transmit `count` packets with optional interval.
    ///
    /// Matches the C `run_tx_send()`.
    pub fn run_tx_send(
        &mut self,
        dst_mac: &[u8; ETHER_ADDR_LEN],
        count: u32,
        interval_ms: u32,
        payload: &str,
    ) -> Result<()> {
        self.assign_tx_queue_ids()?;
        self.discover_vsi_and_topo()?;
        self.add_tx_queues(self.txqs.len())?;

        tx_ring_init_all(&mut self.txqs);

        // Build packet
        let mut pkt = [0u8; ICE_TX_PKT_BUF_SIZE as usize];
        pkt[..ETHER_ADDR_LEN].copy_from_slice(dst_mac);
        pkt[ETHER_ADDR_LEN..2 * ETHER_ADDR_LEN].copy_from_slice(&self.io.mac);
        pkt[12] = 0x88;
        pkt[13] = 0xB5;

        let payload_bytes = payload.as_bytes();
        let payload_len = payload_bytes.len().min(ICE_TX_PKT_BUF_SIZE as usize - 14);
        if payload_len > 0 {
            pkt[14..14 + payload_len].copy_from_slice(&payload_bytes[..payload_len]);
        }

        let mut frame_len = (14 + payload_len) as u16;
        if frame_len < 60 {
            frame_len = 60;
        }

        let q_txq_id = self.txqs[0].txq_id;
        log::info!(
            "[vfio_pci_e810_rust] tx-send on vsi={} lport={} txq={} src={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} dst={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} count={} interval_ms={} payload_len={} frame_len={}",
            self.io.vsi_num, self.io.lport, q_txq_id,
            self.io.mac[0], self.io.mac[1], self.io.mac[2],
            self.io.mac[3], self.io.mac[4], self.io.mac[5],
            dst_mac[0], dst_mac[1], dst_mac[2],
            dst_mac[3], dst_mac[4], dst_mac[5],
            count, interval_ms, payload_len, frame_len
        );

        let gotc_before = self.vfio.bar0.read_counter64(
            registers::glv_gotcl(self.io.vsi_num),
            registers::glv_gotch(self.io.vsi_num),
        );

        for i in 0..count {
            let mut sent = false;
            for _tries in 0..100_000u32 {
                if self.txqs[0].free == 0 {
                    self.txqs[0].update_free(&self.vfio.bar0);
                }
                let bar0 = &self.vfio.bar0;
                let enq = self.txqs[0].try_enqueue(bar0, &pkt, frame_len, true, None, None);
                match enq {
                    TxEnqueueResult::Enqueued => {
                        self.txqs[0].ring_doorbell(&self.vfio.bar0);
                        sent = true;
                        break;
                    }
                    TxEnqueueResult::RingFull => {
                        // Retry
                        continue;
                    }
                    TxEnqueueResult::Invalid => {
                        log::error!(
                            "[vfio_pci_e810_rust] tx-send invalid packet at {}/{}",
                            i + 1,
                            count
                        );
                        return Err(DriverError::Msg(format!(
                            "tx-send invalid packet at {}/{}",
                            i + 1,
                            count
                        )));
                    }
                }
            }
            if !sent {
                log::error!(
                    "[vfio_pci_e810_rust] tx-send ring full at packet {}/{}",
                    i + 1,
                    count
                );
                return Err(DriverError::TxRingFull);
            }
            if interval_ms > 0 {
                std::thread::sleep(Duration::from_millis(interval_ms as u64));
            }
        }

        self.txqs[0].wait_drain(&self.vfio.bar0, 1000);

        let gotc_after = self.vfio.bar0.read_counter64(
            registers::glv_gotcl(self.io.vsi_num),
            registers::glv_gotch(self.io.vsi_num),
        );
        log::info!(
            "[vfio_pci_e810_rust] tx-send done, VSI{} GOTC +{} bytes",
            self.io.vsi_num,
            gotc_after - gotc_before
        );

        Ok(())
    }

    // =====================================================================
    // tx-bench
    // =====================================================================

    /// Run the tx-bench mode: multi-queue high-throughput benchmark.
    ///
    /// Spawns one thread per Tx queue, each doing burst-mode enqueue + doorbell.
    /// The main thread polls GLV_GOTC for per-second Gbps reports.
    ///
    /// Matches the C `run_tx_bench()`.
    pub fn run_tx_bench(
        &mut self,
        dst_mac: &[u8; ETHER_ADDR_LEN],
        seconds: u32,
        payload_len: usize,
    ) -> Result<()> {
        self.assign_tx_queue_ids()?;
        self.discover_vsi_and_topo()?;
        self.add_tx_queues(self.txqs.len())?;

        tx_ring_init_all(&mut self.txqs);

        // Build packet template
        let mut pkt = [0u8; ICE_TX_PKT_BUF_SIZE as usize];
        pkt[..ETHER_ADDR_LEN].copy_from_slice(dst_mac);
        pkt[ETHER_ADDR_LEN..2 * ETHER_ADDR_LEN].copy_from_slice(&self.io.mac);
        pkt[12] = 0x88;
        pkt[13] = 0xB5;
        if payload_len > 0 {
            let fill_len = payload_len.min(ICE_TX_PKT_BUF_SIZE as usize - 14);
            for b in pkt[14..14 + fill_len].iter_mut() {
                *b = b'A';
            }
        }

        let mut frame_len = (14 + payload_len) as u16;
        if frame_len < 60 {
            frame_len = 60;
        }

        // Pre-copy packets to all descriptor buffers
        for q in self.txqs.iter() {
            for di in 0..q.desc_count {
                let buf = unsafe { q.pkt_buf_ptr(di) };
                unsafe {
                    std::ptr::copy_nonoverlapping(pkt.as_ptr(), buf, frame_len as usize);
                }
            }
        }

        // Build CPU affinity list
        let cpu_list = if self.config.pin_cpus {
            match build_cpu_list() {
                Some(list) if !list.is_empty() => {
                    log::info!(
                        "[vfio_pci_e810_rust] pinning tx threads to CPUs (count={})",
                        list.len()
                    );
                    Some(list)
                }
                _ => {
                    log::warn!(
                        "[vfio_pci_e810_rust] warning: failed to read CPU affinity, disabling pinning"
                    );
                    None
                }
            }
        } else {
            None
        };

        let txq_base = self.txqs[0].txq_id;
        let txq_count = self.txqs.len();
        log::info!(
            "[vfio_pci_e810_rust] tx-bench on vsi={} lport={} txqs={} txq_base={} src={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} dst={:02x}:{:02x}:{:02x}:{:02x}:{:02x}:{:02x} seconds={} payload_len={} frame_len={}",
            self.io.vsi_num, self.io.lport, txq_count, txq_base,
            self.io.mac[0], self.io.mac[1], self.io.mac[2],
            self.io.mac[3], self.io.mac[4], self.io.mac[5],
            dst_mac[0], dst_mac[1], dst_mac[2],
            dst_mac[3], dst_mac[4], dst_mac[5],
            seconds, payload_len, frame_len
        );

        let gotc_start = self.vfio.bar0.read_counter64(
            registers::glv_gotcl(self.io.vsi_num),
            registers::glv_gotch(self.io.vsi_num),
        );
        let mut gotc_prev = gotc_start;

        let start = Instant::now();
        let end_duration = Duration::from_secs(seconds as u64);
        let one_sec = Duration::from_secs(1);
        let mut last_report = start;
        let mut next_report = start + one_sec;

        // We need to share the BAR0 pointer with worker threads.
        // MmioRegion is Send+Sync, so we pass raw pointers safely.
        let bar0_base = self.vfio.bar0.base();
        let bar0_size = self.vfio.bar0.size();

        // Shared stop flag
        let stop = Arc::new(AtomicBool::new(false));

        // Spawn worker threads
        let mut handles = Vec::with_capacity(txq_count);
        let mut worker_errors: Vec<Arc<AtomicBool>> = Vec::with_capacity(txq_count);

        for q_idx in 0..txq_count {
            let q = &mut self.txqs[q_idx];
            let stop_flag = Arc::clone(&stop);
            let err_flag = Arc::new(AtomicBool::new(false));
            let err_flag_clone = Arc::clone(&err_flag);

            // Copy per-queue state to the worker
            let txq_id = q.txq_id;
            let desc_count = q.desc_count;
            let desc_ptr = q.desc as usize;
            let pkt_bufs_ptr = q.pkt_bufs as usize;
            let pkt_iova = q.pkt_iova;
            let desc_iova = q.desc_iova;
            let bar0_base_usize = bar0_base as usize;
            let cpu_id = cpu_list
                .as_ref()
                .map(|list| list[q_idx % list.len()])
                .unwrap_or(-1);

            let handle = std::thread::spawn(move || {
                if cpu_id >= 0 {
                    pin_thread_to_cpu(cpu_id);
                }

                // Reconstruct MmioRegion in worker thread
                let bar0 = unsafe { MmioRegion::new(bar0_base_usize as *mut u8, bar0_size) };

                // Reconstruct TxqCtx in worker thread
                let mut wq = TxqCtx::new(
                    txq_id,
                    desc_count,
                    desc_ptr as *mut IceTxDesc,
                    desc_iova,
                    pkt_bufs_ptr as *mut u8,
                    pkt_iova,
                );
                // The ring was already initialized, set state
                wq.ntu = 0;
                wq.ntc = 0;
                wq.free = desc_count - 1;
                wq.pkts_since_rs = 0;

                while !stop_flag.load(Ordering::Relaxed) {
                    if wq.free < TX_BURST_SIZE {
                        wq.update_free(&bar0);
                    }

                    let mut burst_pkts = 0u16;
                    for _ in 0..TX_BURST_SIZE {
                        // pkt data is already pre-copied, so copy=false, no MAC override
                        let enq = wq.try_enqueue(&bar0, &[], frame_len, false, None, None);
                        match enq {
                            TxEnqueueResult::Enqueued => {
                                burst_pkts += 1;
                            }
                            TxEnqueueResult::Invalid => {
                                err_flag_clone.store(true, Ordering::Relaxed);
                                return;
                            }
                            TxEnqueueResult::RingFull => break,
                        }
                    }

                    if burst_pkts > 0 {
                        wq.ring_doorbell(&bar0);
                    } else {
                        wq.update_free(&bar0);
                    }
                }
            });

            handles.push(handle);
            worker_errors.push(err_flag);
        }

        // Main thread: periodic Gbps reporting
        while start.elapsed() < end_duration {
            let now = Instant::now();
            if now >= next_report {
                let gotc_now = self.vfio.bar0.read_counter64(
                    registers::glv_gotcl(self.io.vsi_num),
                    registers::glv_gotch(self.io.vsi_num),
                );
                let interval_dur = now.duration_since(last_report);
                let interval_s = interval_dur.as_secs_f64();
                let interval_bytes = gotc_now.wrapping_sub(gotc_prev);
                let gbps = if interval_s > 0.0 {
                    (interval_bytes as f64 * 8.0) / (interval_s * 1e9)
                } else {
                    0.0
                };

                log::info!(
                    "[vfio_pci_e810_rust] tx-bench t={:.2}s interval: Gbps={:.3}",
                    start.elapsed().as_secs_f64(),
                    gbps
                );

                last_report = now;
                gotc_prev = gotc_now;
                next_report += one_sec;
                if next_report < now {
                    next_report = now + one_sec;
                }
            }
            std::thread::sleep(Duration::from_millis(1));
        }

        // Signal workers to stop
        stop.store(true, Ordering::Relaxed);

        // Join all threads
        for handle in handles {
            let _ = handle.join();
        }

        // Drain all queues
        {
            let bar0 = &self.vfio.bar0;
            for q in self.txqs.iter_mut() {
                q.wait_drain(bar0, 1000);
            }
        }

        // Check for worker errors
        for (q_idx, err_flag) in worker_errors.iter().enumerate() {
            if err_flag.load(Ordering::Relaxed) {
                log::error!(
                    "[vfio_pci_e810_rust] tx-bench worker {} reported error",
                    q_idx
                );
                return Err(DriverError::Msg(format!(
                    "tx-bench worker {} reported error",
                    q_idx
                )));
            }
        }

        let total_elapsed = start.elapsed();
        let gotc_now = self.vfio.bar0.read_counter64(
            registers::glv_gotcl(self.io.vsi_num),
            registers::glv_gotch(self.io.vsi_num),
        );
        let total_s = total_elapsed.as_secs_f64();
        let total_bytes = gotc_now.wrapping_sub(gotc_start);
        let avg_gbps = if total_s > 0.0 {
            (total_bytes as f64 * 8.0) / (total_s * 1e9)
        } else {
            0.0
        };

        log::info!(
            "[vfio_pci_e810_rust] tx-bench done: seconds={:.3} avg_Gbps={:.3}",
            total_s,
            avg_gbps
        );

        Ok(())
    }

    // =====================================================================
    // Cleanup
    // =====================================================================

    /// Explicit cleanup matching the C `cleanup()` function.
    ///
    /// Unmaps DMA from the IOMMU, unmaps the virtual memory, and closes FDs.
    /// This is called automatically when `IceDriver` is dropped, but can also
    /// be called explicitly.
    pub fn cleanup(&mut self) {
        // DMA unmap via VFIO ioctl
        let unmap = crate::dma::VfioIommuType1DmaUnmap {
            argsz: std::mem::size_of::<crate::dma::VfioIommuType1DmaUnmap>() as u32,
            flags: 0,
            iova: self.dma.iova,
            size: self.dma.size as u64,
        };
        unsafe {
            libc::ioctl(
                self.vfio.container_fd,
                crate::dma::VFIO_IOMMU_UNMAP_DMA as libc::c_ulong,
                &unmap,
            );
        }

        // Munmap DMA
        if !self.dma.vaddr.is_null() {
            unsafe {
                libc::munmap(self.dma.vaddr as *mut libc::c_void, self.dma.size);
            }
        }
    }
}

impl Drop for IceDriver {
    fn drop(&mut self) {
        self.cleanup();
    }
}

// =========================================================================
// Zero-copy reflect helpers
// =========================================================================

/// Returns `true` if `slot` is currently in-flight in the TX ring, i.e. hardware
/// has not yet processed it.  In-flight slots occupy the arc `[ntc, ntu)` in the
/// circular ring.
fn tx_slot_in_flight(slot: u16, ntc: u16, ntu: u16, _ring_size: u16) -> bool {
    if ntc == ntu {
        return false; // ring fully drained
    }
    if ntc < ntu {
        slot >= ntc && slot < ntu
    } else {
        // ring has wrapped: in-flight region is [ntc, ring_size) ∪ [0, ntu)
        slot >= ntc || slot < ntu
    }
}

/// Rearm any RX slots whose TX descriptors have been completed by hardware.
///
/// `pending` is a FIFO queue of `(tx_slot, rx_buf_idx)` pairs in submission order.
/// We drain from the front as long as the front TX slot is no longer in-flight.
fn drain_pending_rearms(
    txq: &crate::tx::TxqCtx,
    bar0: &MmioRegion,
    rx_ring: &mut RxRing,
    pending: &mut VecDeque<(u16, u16)>,
) {
    let ntc = txq.ntc;
    let ntu = txq.ntu;
    let ring_size = txq.desc_count;

    while let Some(&(tx_slot, rx_idx)) = pending.front() {
        if tx_slot_in_flight(tx_slot, ntc, ntu, ring_size) {
            break;
        }
        // Use no_advance variant: rx_ntc was already advanced at consume
        // time (when the RX descriptor was handed to TX).
        rearm_rx_desc_no_advance(bar0, rx_ring, rx_idx);
        pending.pop_front();
    }
}

// =========================================================================
// Payload dump (matches C print_payload_dump)
// =========================================================================

/// Print a hex/ASCII dump of the packet payload (bytes after the L2 header).
///
/// Matches the C `print_payload_dump()`.
pub fn print_payload_dump(pkt: &[u8], len: u16) {
    let l2_len: u16 = 14;
    let dump_cap: u16 = 256;

    if len <= l2_len {
        println!("Payload: <none>");
        return;
    }

    let payload_len = len - l2_len;
    let n = payload_len.min(dump_cap);

    println!("Payload: {} bytes (showing {})", payload_len, n);

    // ASCII line
    print!("Payload ASCII: ");
    for i in 0..n {
        let c = pkt[(l2_len + i) as usize];
        if c >= 32 && c <= 126 {
            print!("{}", c as char);
        } else {
            print!(".");
        }
    }
    println!();

    // Hex dump
    println!("Payload HEX:");
    let mut i: u16 = 0;
    while i < n {
        let line_end = (i + 16).min(n);
        print!("  {:04x}: ", i);
        for j in i..line_end {
            print!("{:02x} ", pkt[(l2_len + j) as usize]);
        }
        println!();
        i += 16;
    }
}

// =========================================================================
// CPU affinity helpers (match C pin_thread_to_cpu / build_cpu_list)
// =========================================================================

/// Build a list of CPUs available to this process based on sched_getaffinity.
///
/// Returns `None` if the affinity query fails.
fn build_cpu_list() -> Option<Vec<i32>> {
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        if libc::sched_getaffinity(0, std::mem::size_of::<libc::cpu_set_t>(), &mut set) != 0 {
            return None;
        }

        let mut cpus = Vec::new();
        // CPU_SETSIZE is typically 1024
        for cpu in 0..1024i32 {
            if libc::CPU_ISSET(cpu as usize, &set) {
                cpus.push(cpu);
            }
        }
        Some(cpus)
    }
}

/// Pin the current thread to a specific CPU.
///
/// Matches the C `pin_thread_to_cpu()`.
fn pin_thread_to_cpu(cpu: i32) {
    unsafe {
        let mut set: libc::cpu_set_t = std::mem::zeroed();
        libc::CPU_SET(cpu as usize, &mut set);
        libc::pthread_setaffinity_np(
            libc::pthread_self(),
            std::mem::size_of::<libc::cpu_set_t>(),
            &set,
        );
    }
}
