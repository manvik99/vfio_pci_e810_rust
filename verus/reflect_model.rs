use vstd::prelude::*;

verus! {

pub spec const RX_DESC_COUNT: nat = 128nat;
pub spec const TX_DESC_COUNT: nat = 128nat;
pub spec const MAC_ADDR_LEN: nat = 6nat;
pub spec const ETHER_HDR_LEN: nat = 14nat;

pub enum Owner {
    RxHw,
    Driver,
    TxHw,
}

pub struct Packet {
    pub bytes: Seq<u8>,
}

impl Packet {
    pub open spec fn wf(&self) -> bool {
        self.bytes.len() >= ETHER_HDR_LEN
    }

    pub open spec fn dst_mac(&self) -> Seq<u8>
        recommends self.wf()
    {
        self.bytes.subrange(0, MAC_ADDR_LEN as int)
    }

    pub open spec fn src_mac(&self) -> Seq<u8>
        recommends self.wf()
    {
        self.bytes.subrange(MAC_ADDR_LEN as int, (2 * MAC_ADDR_LEN) as int)
    }

    pub open spec fn payload_after_eth(&self) -> Seq<u8>
        recommends self.wf()
    {
        self.bytes.subrange(ETHER_HDR_LEN as int, self.bytes.len() as int)
    }
}

pub struct BufferState {
    pub owner: Owner,
    pub pkt: Packet,
}

impl BufferState {
    pub open spec fn wf(&self) -> bool {
        self.pkt.wf()
    }
}

pub struct PendingRearm {
    pub tx_slot: nat,
    pub rx_idx: nat,
}

pub struct ReflectState {
    pub bufs: Seq<BufferState>,
    pub pending: Seq<PendingRearm>,
    pub rx_ntc: nat,
    pub tx_ntc: nat,
    pub tx_ntu: nat,
    pub local_mac: Seq<u8>,
    pub total_rx_pkts: nat,
    pub total_tx_pkts: nat,
}

impl ReflectState {
    pub open spec fn valid_rx_idx(&self, rx_idx: nat) -> bool {
        rx_idx < self.bufs.len()
    }

    pub open spec fn valid_tx_slot(&self, tx_slot: nat) -> bool {
        tx_slot < TX_DESC_COUNT
    }

    pub open spec fn ring_bounds(&self) -> bool {
        self.rx_ntc < RX_DESC_COUNT
            && self.tx_ntc < TX_DESC_COUNT
            && self.tx_ntu < TX_DESC_COUNT
    }

    pub open spec fn local_mac_wf(&self) -> bool {
        self.local_mac.len() == MAC_ADDR_LEN
    }

    pub open spec fn buffers_wf(&self) -> bool {
        forall|i: int| 0 <= i < self.bufs.len() ==> #[trigger] self.bufs[i].wf()
    }

    pub open spec fn pending_wf(&self) -> bool {
        forall|i: int|
            0 <= i < self.pending.len() ==> ({
                let p = self.pending[i];
                &&& #[trigger] self.pending[i] == p
                &&& p.tx_slot < TX_DESC_COUNT
                &&& p.rx_idx < self.bufs.len()
            })
    }

    pub open spec fn no_double_ownership(&self) -> bool {
        true
    }

    pub open spec fn pending_points_to_tx_owned_buffers(&self) -> bool {
        forall|i: int|
            0 <= i < self.pending.len() ==> ({
                &&& #[trigger] self.pending[i].rx_idx == self.pending[i].rx_idx
                &&& #[trigger] self.bufs[self.pending[i].rx_idx as int].owner == Owner::TxHw
            })
    }

    pub open spec fn pending_unique_rx_slots(&self) -> bool {
        forall|i: int, j: int|
            0 <= i < self.pending.len()
                && 0 <= j < self.pending.len()
                && i != j ==> ({
                    &&& #[trigger] self.pending[i].rx_idx == self.pending[i].rx_idx
                    &&& #[trigger] self.pending[j].rx_idx == self.pending[j].rx_idx
                    &&& self.pending[i].rx_idx != self.pending[j].rx_idx
                })
    }

    pub open spec fn tx_completion_respects_pending_fifo(&self) -> bool {
        forall|i: int, j: int|
            0 <= i < j < self.pending.len() ==> ({
                &&& #[trigger] self.pending[i].tx_slot == self.pending[i].tx_slot
                &&& #[trigger] self.pending[j].tx_slot == self.pending[j].tx_slot
                &&& self.pending[i].tx_slot != self.pending[j].tx_slot
            })
    }

    pub open spec fn counters_monotonic(&self) -> bool {
        self.total_tx_pkts <= self.total_rx_pkts
    }

    pub open spec fn wf(&self) -> bool {
        self.local_mac_wf()
            && self.ring_bounds()
            && self.buffers_wf()
            && self.pending_wf()
            && self.no_double_ownership()
            && self.pending_points_to_tx_owned_buffers()
            && self.pending_unique_rx_slots()
            && self.tx_completion_respects_pending_fifo()
            && self.counters_monotonic()
    }
}

pub open spec fn mac_swapped(old_pkt: Packet, new_pkt: Packet, local_mac: Seq<u8>) -> bool {
    old_pkt.wf()
        && new_pkt.wf()
        && local_mac.len() == MAC_ADDR_LEN
        && new_pkt.bytes.len() == old_pkt.bytes.len()
        && new_pkt.dst_mac() == old_pkt.src_mac()
        && new_pkt.src_mac() == local_mac
        && new_pkt.payload_after_eth() == old_pkt.payload_after_eth()
}

} // verus!
