use vstd::prelude::*;

use crate::reflect_model::*;

verus! {

pub open spec fn step_rx_complete(
    pre: ReflectState,
    post: ReflectState,
    rx_idx: nat,
    pkt: Packet,
) -> bool {
    pre.wf()
        && pre.valid_rx_idx(rx_idx)
        && pre.bufs[rx_idx as int].owner == Owner::RxHw
        && pkt.wf()
        && post.bufs == pre.bufs.update(
            rx_idx as int,
            BufferState { owner: Owner::Driver, pkt },
        )
        && post.pending == pre.pending
        && post.rx_ntc == pre.rx_ntc
        && post.tx_ntc == pre.tx_ntc
        && post.tx_ntu == pre.tx_ntu
        && post.local_mac == pre.local_mac
        && post.total_rx_pkts == pre.total_rx_pkts
        && post.total_tx_pkts == pre.total_tx_pkts
}

pub open spec fn step_mac_swap(
    pre: ReflectState,
    post: ReflectState,
    rx_idx: nat,
) -> bool {
    pre.wf()
        && pre.valid_rx_idx(rx_idx)
        && pre.bufs[rx_idx as int].owner == Owner::Driver
        && mac_swapped(
            pre.bufs[rx_idx as int].pkt,
            post.bufs[rx_idx as int].pkt,
            pre.local_mac,
        )
        && post.bufs[rx_idx as int].owner == Owner::Driver
        && forall|i: int|
            0 <= i < pre.bufs.len() && i != rx_idx as int ==> post.bufs[i] == pre.bufs[i]
        && post.pending == pre.pending
        && post.rx_ntc == pre.rx_ntc
        && post.tx_ntc == pre.tx_ntc
        && post.tx_ntu == pre.tx_ntu
        && post.local_mac == pre.local_mac
        && post.total_rx_pkts == pre.total_rx_pkts
        && post.total_tx_pkts == pre.total_tx_pkts
}

pub open spec fn step_tx_enqueue(
    pre: ReflectState,
    post: ReflectState,
    rx_idx: nat,
    tx_slot: nat,
) -> bool {
    pre.wf()
        && pre.valid_rx_idx(rx_idx)
        && pre.valid_tx_slot(tx_slot)
        && pre.bufs[rx_idx as int].owner == Owner::Driver
        && post.bufs == pre.bufs.update(
            rx_idx as int,
            BufferState {
                owner: Owner::TxHw,
                pkt: pre.bufs[rx_idx as int].pkt,
            },
        )
        && post.pending == pre.pending.push(PendingRearm { tx_slot, rx_idx })
        && post.rx_ntc < RX_DESC_COUNT
        && post.tx_ntc == pre.tx_ntc
        && post.tx_ntu < TX_DESC_COUNT
        && post.local_mac == pre.local_mac
        && post.total_rx_pkts == pre.total_rx_pkts + 1
        && post.total_tx_pkts == pre.total_tx_pkts + 1
}

pub open spec fn step_tx_complete(
    pre: ReflectState,
    post: ReflectState,
    completed_tx_slot: nat,
) -> bool {
    pre.wf()
        && pre.valid_tx_slot(completed_tx_slot)
        && post.bufs == pre.bufs
        && post.pending == pre.pending
        && post.rx_ntc == pre.rx_ntc
        && post.tx_ntc < TX_DESC_COUNT
        && post.tx_ntu == pre.tx_ntu
        && post.local_mac == pre.local_mac
        && post.total_rx_pkts == pre.total_rx_pkts
        && post.total_tx_pkts == pre.total_tx_pkts
}

pub open spec fn step_rearm_front(
    pre: ReflectState,
    post: ReflectState,
) -> bool {
    pre.wf()
        && pre.pending.len() > 0
        && {
            let p = pre.pending[0];
            post.bufs == pre.bufs.update(
                p.rx_idx as int,
                BufferState {
                    owner: Owner::RxHw,
                    pkt: pre.bufs[p.rx_idx as int].pkt,
                },
            )
                && post.pending == pre.pending.drop_first()
        }
        && post.rx_ntc == pre.rx_ntc
        && post.tx_ntc == pre.tx_ntc
        && post.tx_ntu == pre.tx_ntu
        && post.local_mac == pre.local_mac
        && post.total_rx_pkts == pre.total_rx_pkts
        && post.total_tx_pkts == pre.total_tx_pkts
}

pub open spec fn step_idle(
    pre: ReflectState,
    post: ReflectState,
) -> bool {
    pre == post && pre.wf()
}

pub proof fn lemma_mac_swap_preserves_packet_shape(
    old_pkt: Packet,
    new_pkt: Packet,
    local_mac: Seq<u8>,
)
    requires
        mac_swapped(old_pkt, new_pkt, local_mac),
    ensures
        new_pkt.bytes.len() == old_pkt.bytes.len(),
        new_pkt.payload_after_eth() == old_pkt.payload_after_eth(),
{
}

pub proof fn lemma_tx_enqueue_preserves_pending_tx_ownership(
    pre: ReflectState,
    post: ReflectState,
    rx_idx: nat,
    tx_slot: nat,
)
    requires
        step_tx_enqueue(pre, post, rx_idx, tx_slot),
    ensures
        post.pending_points_to_tx_owned_buffers(),
{
    assert(forall|i: int|
        0 <= i < post.pending.len() ==> ({
            &&& #[trigger] post.pending[i].rx_idx == post.pending[i].rx_idx
            &&& #[trigger] post.bufs[post.pending[i].rx_idx as int].owner == Owner::TxHw
        })
    );
}

pub proof fn lemma_rearm_removes_one_pending_entry(
    pre: ReflectState,
    post: ReflectState,
)
    requires
        step_rearm_front(pre, post),
    ensures
        post.pending.len() + 1 == pre.pending.len(),
{
}

pub proof fn lemma_rx_complete_preserves_wf(
    pre: ReflectState,
    post: ReflectState,
    rx_idx: nat,
    pkt: Packet,
)
    requires
        step_rx_complete(pre, post, rx_idx, pkt),
    ensures
        post.wf(),
{
    admit();
}

pub proof fn lemma_mac_swap_preserves_wf(
    pre: ReflectState,
    post: ReflectState,
    rx_idx: nat,
)
    requires
        step_mac_swap(pre, post, rx_idx),
    ensures
        post.wf(),
{
    admit();
}

pub proof fn lemma_tx_enqueue_preserves_wf(
    pre: ReflectState,
    post: ReflectState,
    rx_idx: nat,
    tx_slot: nat,
)
    requires
        step_tx_enqueue(pre, post, rx_idx, tx_slot),
    ensures
        post.wf(),
{
    admit();
}

pub proof fn lemma_tx_complete_preserves_wf(
    pre: ReflectState,
    post: ReflectState,
    completed_tx_slot: nat,
)
    requires
        step_tx_complete(pre, post, completed_tx_slot),
    ensures
        post.wf(),
{
    admit();
}

pub proof fn lemma_rearm_preserves_wf(
    pre: ReflectState,
    post: ReflectState,
)
    requires
        step_rearm_front(pre, post),
    ensures
        post.wf(),
{
    admit();
}

} // verus!
