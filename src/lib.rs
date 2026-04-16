//! # vfio_pci_e810_rust — Pure Rust userspace driver for the Intel E810 100Gb NIC
//!
//! This crate provides a complete userspace driver for the Intel E810 (Ice Lake) NIC
//! family using `vfio-pci` for hardware access.  It is a faithful Rust translation of
//! the companion C implementation (`../main.c`) and supports the same four operational
//! modes: `rx-listen`, `rx-reflect`, `tx-send`, and `tx-bench`.
//!
//! ## Architecture
//!
//! The driver is split into three layers:
//!
//! 1. **VFIO + DMA setup** — Opens the VFIO container/group/device, maps BAR0, and
//!    allocates DMA-visible memory for Admin Queues, Rx/Tx descriptor rings, and
//!    packet buffers.  Implemented in [`vfio`] and [`dma`].
//!
//! 2. **Control plane (Admin Queue)** — Queries firmware version, reads the port MAC,
//!    discovers the default VSI and scheduler topology, creates Tx queues, and
//!    installs/removes switch rules.  Implemented in [`admin_queue`] and
//!    [`aq_commands`].
//!
//! 3. **Data plane (Rx/Tx rings)** — Programs Rx queue context via BAR0 MMIO, polls
//!    Rx descriptors, builds Tx descriptors, and rings doorbells.  Implemented in
//!    [`rx`] and [`tx`].
//!
//! ## Deliverable 1 — C-to-Rust FFI handoff
//!
//! When compiled with `--features c-init`, the C code performs the slow-path setup
//! (VFIO, DMA, Admin Queue initialization) and hands the resulting state to Rust
//! through the [`ffi::IceHandoffState`] `#[repr(C)]` struct.  Rust then runs the
//! fast path (Rx/Tx) entirely in Rust.
//!
//! ## Deliverable 2 — Pure Rust
//!
//! The default build (no features) implements the entire driver in Rust, including
//! the VFIO `ioctl` sequence, DMA mapping, Admin Queue protocol, and data path.
//!
//! ## Safety philosophy
//!
//! All `unsafe` blocks are concentrated in a handful of modules ([`mmio`], [`dma`],
//! [`vfio`], [`ffi`]) that wrap raw MMIO, DMA, and syscall operations in safe
//! abstractions.  The rest of the driver operates through safe Rust.

pub mod admin_queue;
pub mod aq_commands;
pub mod context;
pub mod descriptor;
pub mod dma;
pub mod driver;
pub mod error;
pub mod ffi;
pub mod mmio;
pub mod registers;
pub mod rx;
pub mod tx;
pub mod vfio;
