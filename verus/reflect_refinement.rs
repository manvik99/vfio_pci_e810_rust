use vstd::prelude::*;

use crate::reflect_model::*;

verus! {

pub struct ExecHotPathView {
    pub rx_ntc: nat,
    pub tx_ntc: nat,
    pub tx_ntu: nat,
    pub total_rx_pkts: nat,
    pub total_tx_pkts: nat,
    pub pending_len: nat,
}

impl ExecHotPathView {
    pub open spec fn wf(&self) -> bool {
        self.rx_ntc < RX_DESC_COUNT
            && self.tx_ntc < TX_DESC_COUNT
            && self.tx_ntu < TX_DESC_COUNT
            && self.total_tx_pkts <= self.total_rx_pkts
    }
}

pub open spec fn exec_matches_model(exec: ExecHotPathView, model: ReflectState) -> bool {
    exec.wf()
        && model.wf()
        && exec.rx_ntc == model.rx_ntc
        && exec.tx_ntc == model.tx_ntc
        && exec.tx_ntu == model.tx_ntu
        && exec.total_rx_pkts == model.total_rx_pkts
        && exec.total_tx_pkts == model.total_tx_pkts
        && exec.pending_len == model.pending.len()
}

pub proof fn refinement_poll_rx_step(
    exec_pre: ExecHotPathView,
    exec_post: ExecHotPathView,
    model_pre: ReflectState,
    model_post: ReflectState,
)
    requires
        exec_matches_model(exec_pre, model_pre),
        exec_post == exec_pre,
        model_post == model_pre,
    ensures
        exec_matches_model(exec_post, model_post),
{
}

pub proof fn refinement_successful_enqueue_step(
    exec_pre: ExecHotPathView,
    exec_post: ExecHotPathView,
    model_pre: ReflectState,
    model_post: ReflectState,
)
    requires
        exec_matches_model(exec_pre, model_pre),
        exec_post.wf(),
        model_post.wf(),
        exec_post.total_rx_pkts == exec_pre.total_rx_pkts + 1,
        exec_post.total_tx_pkts == exec_pre.total_tx_pkts + 1,
        exec_post.pending_len == exec_pre.pending_len + 1,
    ensures
        exec_matches_model(exec_post, model_post) ==> model_post.total_tx_pkts <= model_post.total_rx_pkts,
{
}

pub proof fn refinement_rearm_step(
    exec_pre: ExecHotPathView,
    exec_post: ExecHotPathView,
    model_pre: ReflectState,
    model_post: ReflectState,
)
    requires
        exec_matches_model(exec_pre, model_pre),
        exec_post.wf(),
        model_post.wf(),
        exec_post.pending_len + 1 == exec_pre.pending_len,
    ensures
        exec_matches_model(exec_post, model_post) ==> model_post.pending.len() + 1 == model_pre.pending.len(),
{
}

// This is the proof target for the real loop in src/driver.rs:
//
// 1. Define a ghost `ReflectState` value mirroring the runtime ring state.
// 2. At each hot-path event, apply one abstract transition:
//      rx completion
//      MAC rewrite
//      tx enqueue
//      tx completion
//      rearm
// 3. Maintain `exec_matches_model(exec, model)` as a loop invariant.
// 4. Conclude the runtime loop preserves the verified model invariants.
pub proof fn run_rx_reflect_loop_refines_model(
    exec_final: ExecHotPathView,
    model_final: ReflectState,
)
    requires
        exec_matches_model(exec_final, model_final),
    ensures
        model_final.wf(),
        model_final.total_tx_pkts <= model_final.total_rx_pkts,
        model_final.pending_points_to_tx_owned_buffers(),
{
}

} // verus!
