# A Pure Rust VFIO Driver for Intel E810 with a Verus Model of the Reflect Path

## Abstract

This project studies a simple but important question:
can we build a userspace NIC driver in Rust that is close to the hardware,
useful for real experiments, and structured well enough to support
formal reasoning?

The code in this repository answers that question in a partial but promising way.
It implements a pure Rust userspace driver for the Intel E810 NIC family.
The driver uses `vfio-pci` for device access, allocates DMA-visible memory,
initializes the control plane through the admin queue, and exposes four
runtime modes:
`rx-listen`,
`rx-reflect`,
`tx-send`,
and `tx-bench`.

The project also includes a Verus model of the `rx-reflect` hot path.
The model captures buffer ownership, MAC rewriting, transmit enqueue,
completion, and rearming.
The current Verus files check successfully,
but some proof steps are still admitted,
so the verification story is not complete yet.

The main result is therefore not a finished verified network stack.
It is a working Rust VFIO driver,
plus a clean and testable model of the most interesting fast path,
plus a concrete path toward stronger proofs.
That is enough to make the code useful today and worth continuing.

## 1. Introduction

High-performance networking often pushes software toward the lowest levels
of the machine.
Applications that need high packet rates or low latency frequently bypass
the normal kernel networking stack and interact with NIC hardware from
userspace.
Frameworks such as VFIO and DPDK made this style of programming practical,
but they also exposed developers to DMA, MMIO, queue programming,
device firmware protocols, and careful ownership rules for packet buffers
[1, 2].

This style of programming matters because the cost of mistakes is high.
A bug in a userspace driver can corrupt DMA-visible memory,
misprogram hardware queues,
or quietly drop or misroute traffic.
The performance goals are also unforgiving.
The fast path has to move packets with very little overhead,
which usually means explicit polling,
descriptor ring management,
doorbell writes,
and careful memory layout.
The result is code that is powerful,
but easy to get wrong and hard to audit.

Most existing high-performance userspace networking code is still written
in C or C-like styles.
That is understandable.
The code must manipulate raw pointers,
hardware descriptors,
and memory-mapped registers.
Still, this is exactly the kind of systems code where stronger language
support for ownership and memory safety is attractive.
Rust does not make unsafe hardware code disappear,
but it can reduce the size of the truly dangerous surface
and make the rest of the system easier to maintain.

This project takes that view seriously.
The goal is not just to translate a driver into Rust syntax.
The goal is to use Rust to draw a sharper boundary between
the small part of the code that must be unsafe
and the larger part that should stay in safe, explicit abstractions.
On top of that,
the project asks a second question:
can we connect a real driver to a formal model,
at least for one central fast path?

That second question is where Verus becomes useful.
Verus is a verification tool for Rust-style code
that can prove functional properties beyond ordinary type safety [4].
It is a good fit for this project because the interesting properties are
not about syntax or simple memory safety alone.
They are about packet ownership,
queue discipline,
and the relationship between receive completion,
MAC rewriting,
transmit completion,
and buffer rearming.

The specific target in this repository is the Intel E810.
The code uses VFIO for secure userspace device access [1],
and it follows the same broad poll-mode style used by DPDK PMDs [2].
At the same time,
the project is closer in spirit to educational drivers like ixy,
which argue that userspace drivers should be readable enough that
researchers can actually understand and modify them [3].
This repository is not as small as ixy,
because the E810 control plane is much richer,
but the same idea is present:
the code should expose the hardware protocol clearly rather than hide it
behind a large framework.

My approach is therefore:
build a pure Rust VFIO driver for a real NIC,
keep the module boundaries simple,
match a known C implementation where helpful,
and add a Verus model for the most interesting fast path,
namely `rx-reflect`.
The reflect path is a good proof target because it combines receive,
packet mutation,
zero-copy transmit,
completion handling,
and delayed rearming in one loop.

In an ideal version of this project,
the contributions would be:

1. A complete pure Rust userspace driver for Intel E810 that covers the
full bring-up sequence,
the control plane,
and several useful data-plane modes.
2. A clean isolation of unsafe code so that raw syscalls,
MMIO,
DMA,
and descriptor pointer arithmetic are confined to a small number of modules.
3. A faithful Verus model of the reflect path with a real refinement argument
that links the executable loop to the model state.
4. Machine-checked invariants showing that the reflect path preserves
buffer ownership,
packet shape,
and queue discipline.
5. A performance and usability story strong enough to argue that Rust is
practical for this class of driver,
not just theoretically attractive.
6. Reproducible documentation that lets another person build the code,
run the demo,
and verify the model without guessing missing steps.

This report describes where the project stands relative to that wishlist.
The short version is:
the runtime driver is real and already useful,
the verification model exists and checks,
but the proof connection between model and implementation is still
work in progress.

## 2. Status

The current project status is good on the systems side
and partial on the verification side.

The pure Rust driver builds successfully with `cargo build --release`.
The code opens a VFIO device,
maps BAR0,
allocates and maps DMA memory,
initializes admin queues,
queries firmware and MAC information,
discovers queue topology,
and supports four runtime modes:
`rx-listen`,
`rx-reflect`,
`tx-send`,
and `tx-bench`.
It also supports hugepage-backed DMA for the transmit benchmark path.

The repository also contains a Verus model rooted at `verus/lib.rs`.
Running
`../verus/verus --crate-type=lib /users/manvik12/vfio_pci_e810_rust/verus/lib.rs`
currently reports:

```text
verification results:: 16 verified, 0 errors
```

That said,
the verification result should be interpreted carefully.
The model and refinement skeleton are in place,
but five preservation lemmas in `verus/reflect_machine.rs`
still use `admit()`.
So the current result is best described as
"the model structure checks and the proof scaffolding is set up,"
not "the real reflect loop is fully proved correct."

In short:
the driver is working code,
the model is real,
and the bridge between them is started but not finished.
That is the right expectation for the rest of the report.

## 3. Demo

The most motivating runtime demo is `rx-reflect`.
In this mode,
the driver receives Ethernet frames addressed to the local MAC,
rewrites the header in place,
and sends the frame back out.
This is a small but meaningful workload.
It exercises receive queue setup,
descriptor polling,
zero-copy transmit,
buffer ownership transfer,
doorbells,
and completion-driven rearming.

The demo setup is:
bind an E810 port to `vfio-pci`,
build the Rust binary,
and run reflect mode on a chosen PCI BDF.
The repository `README.md` lists the exact commands.
The core command is:

```bash
cd /users/manvik12/vfio_pci_e810_rust
sudo ./target/release/vfio_pci_e810_rust 0000:17:00.0 --rx-reflect 60
```

Here `0000:17:00.0` should be replaced with the BDF of the E810 device
used for the demo.
Traffic from another host or port is then sent to the NIC's MAC address.

The intended behavior is simple.
When a packet arrives,
the driver should:

1. Notice a completed Rx descriptor.
2. Read the packet length and validate the descriptor status bits.
3. Swap the Ethernet destination and source addresses in place so the
response goes back to the sender.
4. Enqueue the same DMA buffer on the Tx ring without copying the payload.
5. Wait to rearm the Rx descriptor until the Tx descriptor has completed.

The code prints periodic status during the run,
and a final summary at the end.
The exact numbers depend on the traffic source and the test machine,
but the output format implemented by the driver looks like this:

```text
[vfio_pci_e810_rust] rx-reflect on vsi=<vsi> lport=<lport> rxq=<rxq> txq=<txq> local-mac=<mac> timeout_ms=60000
STATUS t=2.0s: rx=<gbps> Gbps (<mpps> Mpps) tx=<gbps> Gbps (<mpps> Mpps) total_rx_pkts=<n> total_tx_pkts=<n>
[vfio_pci_e810_rust] rx-reflect done: seconds=<s> rx_pkts=<n> rx_bytes=<n> tx_pkts=<n> tx_bytes=<n> tx_ring_full=<n> rx_short=<n> rx_errors=<n> doorbells=<n> VSI<vsi> GORC_delta=<n> GOTC_delta=<n>
```

This demo is useful because it shows more than basic packet I/O.
It shows that the driver can keep track of buffer ownership correctly
across both rings.
An Rx buffer becomes software-owned after receive completion,
then hardware-owned by Tx after enqueue,
and only returns to the Rx ring after transmit completion.
That ownership story is exactly what the Verus model tries to capture.

There is also a smaller verification demo.
From the repository root,
the model can be checked with:

```bash
cd /users/manvik12/vfio_pci_e810_rust
../verus/verus --crate-type=lib /users/manvik12/vfio_pci_e810_rust/verus/lib.rs
```

The current output is:

```text
verification results:: 16 verified, 0 errors
```

That result does not prove the whole driver,
but it does show that the project already has executable proof artifacts
in addition to systems code.

## 4. Implementation

The implementation is split into small modules with fairly direct roles.
The top-level structure is straightforward:
`main.rs` parses command-line arguments,
`driver.rs` owns the overall driver state and the run modes,
and the lower modules handle VFIO,
DMA,
queue setup,
and descriptor logic.

### 4.1 CLI and top-level driver flow

The CLI lives in `src/main.rs`.
It parses the PCI BDF first,
then selects one of four mutually exclusive modes:
`--rx-listen`,
`--rx-reflect`,
`--tx-send`,
or `--tx-bench`.
It also accepts configuration flags for hugepages,
queue count,
descriptor count,
CPU pinning,
and topology dumping.

After parsing,
`main.rs` builds a `DriverConfig`
and calls `IceDriver::init`.
The run mode then dispatches to
`run_rx_listen`,
`run_rx_reflect`,
`run_tx_send`,
or `run_tx_bench`.
This gives the driver a very simple control structure,
which is helpful both for debugging and for future verification work.

### 4.2 VFIO and BAR mapping

The pure Rust VFIO initialization code is in `src/vfio.rs`.
It follows the standard VFIO flow described in the Linux kernel documentation [1].
The code opens `/dev/vfio/vfio`,
checks the API version,
checks support for the type-1 IOMMU interface,
resolves the IOMMU group for the target PCI device,
opens the group file,
checks that the group is viable,
attaches it to the container,
enables the IOMMU,
gets a device file descriptor,
and finally maps BAR0.

One nice detail here is that the driver also enables PCI bus master
and memory space through config space before using the device.
That makes the pure Rust path self-contained.
The driver does not assume that a separate kernel driver already handled
this part of bring-up.

### 4.3 DMA allocation and layout

DMA handling is in `src/dma.rs`.
The driver allocates one large contiguous block of memory with `mmap`,
maps it into the VFIO IOMMU,
and then partitions it into subregions for:

- the admin transmit queue,
- the admin receive queue,
- transmit descriptor rings,
- transmit packet buffers,
- the receive descriptor ring,
- receive packet buffers.

The code follows a very simple IOVA model:
`iova = vaddr as u64`.
This keeps the design easy to reason about because there is no separate
IOVA allocator.
The cost is that the driver depends on this identity-style mapping choice,
but for this project that tradeoff is reasonable.

Hugepage support is also handled in this module.
When `--hugepages` is enabled,
the DMA block is backed by a file on a hugetlbfs mount.
This matters most for the `tx-bench` path,
where many descriptors and packet buffers are accessed repeatedly.

### 4.4 Control plane and admin queue

The control plane is split between `src/admin_queue.rs`
and `src/aq_commands.rs`.
This code initializes the E810 admin queue structures in DMA memory,
sends firmware commands,
reads the port MAC address,
discovers the default VSI and logical port,
looks up scheduler topology,
and creates transmit queues through the admin queue API.

This part of the project is important because a userspace driver for a
modern NIC is not just ring setup and packet polling.
The control plane is substantial.
The E810 requires a fair amount of device-specific negotiation before
the data path is ready.
That is one reason this repository is larger than a teaching driver like ixy [3].

### 4.5 Receive path

The receive path lives in `src/rx.rs`.
The key functions are:

- `setup_and_enable_rxq`,
- `poll_one_rx_desc`,
- `rearm_rx_desc`,
- `poll_one_rx_packet`.

`setup_and_enable_rxq` zeroes the ring,
preloads buffer IOVAs into descriptors,
programs the queue context registers,
selects the flex descriptor type,
enables the queue,
and writes the Rx tail.

`poll_one_rx_desc` scans for a completed descriptor by checking the DD bit.
It validates EOF and error bits,
extracts the received length,
and reports either a packet,
an empty ring,
or an error.
This function is small,
but it is a critical boundary:
all higher-level packet logic depends on it to interpret hardware state correctly.

### 4.6 Transmit path

The transmit path is in `src/tx.rs`.
Each Tx queue is represented by `TxqCtx`,
which stores descriptor pointers,
packet buffer pointers,
IOVAs,
the next-to-use and next-to-clean indices,
free space,
and report-status bookkeeping.

The core functions are:

- `init`,
- `update_free`,
- `try_enqueue`,
- `try_enqueue_zerocopy`,
- `ring_doorbell`,
- `wait_drain`.

`try_enqueue` writes packet data into a per-descriptor buffer
and builds a data descriptor.
`try_enqueue_zerocopy` skips the copy and points the descriptor directly
at an existing DMA buffer.
This zero-copy path is what makes `rx-reflect` especially interesting.
The reflect loop mutates the packet in the receive buffer and hands that
same buffer to Tx.

### 4.7 The reflect loop

The most interesting code is `IceDriver::run_rx_reflect`
in `src/driver.rs`.
This mode intentionally forces a single Tx queue.
That simplifies the ownership story and matches the current verification target.

The loop works roughly as follows.
First,
the driver gets an Rx queue,
assigns a Tx queue,
discovers VSI and topology,
sets up Rx,
adds a MAC rule so matching packets are delivered to the queue,
and creates the Tx queue through the admin queue.

Then the steady-state loop begins.
The driver polls one Rx descriptor at a time.
For each packet of length at least 14 bytes,
it reads the receive buffer directly from DMA memory.
It saves the original destination and source MAC addresses,
then rewrites the header so that:
the new destination becomes the old source,
and the new source becomes the NIC's local MAC.

The key design choice is that the packet payload is not copied to a new
transmit buffer.
Instead,
the driver calls `try_enqueue_zerocopy` with the IOVA of the same Rx buffer.
If that succeeds,
the corresponding Rx slot is placed into a `pending_rearm` queue.
The driver advances `rx_ntc`,
clears the descriptor-done bit,
and waits to rearm the Rx descriptor until Tx completion reaches the
corresponding slot.

This delayed rearm is the heart of the correctness argument.
Without it,
hardware could refill an Rx buffer that is still in use by the transmit path.
The code therefore treats the buffer as moving through three ownership states:
receive hardware,
driver software,
then transmit hardware,
and only later back to receive hardware.

The loop also handles backpressure.
If the Tx ring is full,
the code restores the original MAC addresses in the Rx buffer
and retries later.
If no packets arrive,
the code still tries to drain pending rearms so the ring does not starve.
This is one of the subtle points in the implementation,
and it is exactly the kind of detail that tends to break in low-level code
if ownership is not modeled carefully.

### 4.8 Transmit benchmark

`run_tx_bench` shows the other extreme.
Instead of a single reflect loop,
it creates one worker thread per Tx queue.
The benchmark pre-copies a packet template into each descriptor buffer,
shares access to BAR0 with the worker threads,
and lets each thread run a burst-style enqueue loop until a shared stop
flag is set.

This mode is not formally modeled in the current Verus files.
Its purpose is practical:
stress the transmit path,
exercise multi-queue operation,
and make it possible to compare behavior with and without hugepages
or CPU pinning.

### 4.9 Safety structure

The safety story is not "this code has no unsafe."
That would be unrealistic for a NIC driver.
The actual design is:
unsafe operations exist,
but they are concentrated.
Raw syscalls,
raw pointer arithmetic,
MMIO reads and writes,
descriptor layout,
and DMA memory access are handled in a small set of modules.
The rest of the code uses typed wrappers and ordinary Rust control flow.

This is one of the strongest practical results of the project.
Even before formal verification is complete,
the code is easier to inspect than an equivalent all-C implementation
because most of the driver logic does not need to be written in the same
unsafe style as the hardware boundary.

### 4.10 Verus model and refinement skeleton

The verification code is split into three files.

`verus/reflect_model.rs` defines the abstract state.
It includes:
buffer ownership,
packet contents,
the pending rearm queue,
ring indices,
the local MAC address,
and packet counters.

`verus/reflect_machine.rs` defines abstract transitions for:

- receive completion,
- MAC swap,
- transmit enqueue,
- transmit completion,
- rearm,
- idle.

These transitions are intentionally small.
They let the proof talk about one logical step at a time
instead of the full runtime loop at once.

`verus/reflect_refinement.rs` defines a lightweight execution view
and states the intended refinement shape.
The final proof target says that the real loop should preserve the model's
well-formedness and key ownership invariants.

The current model already captures the right high-level idea.
For example,
it distinguishes three ownership states:
`RxHw`,
`Driver`,
and `TxHw`.
It also states that pending rearm entries must point to Tx-owned buffers,
and that total transmitted packets should never exceed total received packets.

The important limitation is that some preservation lemmas in
`reflect_machine.rs` are still admitted.
So this is not yet a full proof.
It is better understood as a precise proof plan with executable checking
around it.
That is still valuable.
It keeps the invariants honest
and turns future proof work into a concrete programming task
rather than a vague idea.

## 5. Future Work

The next step is to finish the verification story.
This means replacing the current `admit()` calls with real proofs,
then connecting the runtime reflect loop to ghost state strongly enough
to justify the refinement theorem in `reflect_refinement.rs`.
This part is challenging,
but the model is already shaped around the real ownership discipline,
so it does not require a fresh redesign.

A second next step is evaluation.
The code has a useful benchmark mode,
but the report would be stronger with systematic measurements:
throughput,
CPU utilization,
latency under load,
and a comparison against the original C path or another userspace baseline.
This part is straightforward engineering work as long as the hardware setup
is stable.

A third step is feature coverage.
Right now the project focuses on a small set of demo-oriented modes.
If this were continued,
I would extend queue management,
improve error handling around device setup,
and decide whether the optional `c-init` path is worth keeping.
The feature flag exists,
but the external C object needed to link that path is not in this repository,
so the pure Rust path is the real deliverable.

A fourth step is proof-friendly refactoring.
The current runtime code is already fairly clean,
but some helper routines in the reflect loop could be split further so that
the proof structure mirrors the code structure more directly.
This is not a fundamental rewrite.
It is a cleanup pass aimed at making the implementation and model line up
one step at a time.

## 6. Discussion

If I came back to this project after a year,
the first thing I would want to remember is this:
the hard part was not writing a loop that sends packets.
The hard part was managing all the state that surrounds that loop.
The E810 control plane,
the queue allocation rules,
the MAC rule setup,
the ownership transfer between Rx and Tx,
and the cleanup path all matter.
The fast path only works because the surrounding state is correct.

The second thing I would want to remember is that Rust helped,
but only in a specific way.
Rust did not remove the need to understand the hardware.
I still had to reason about DMA-visible memory,
ring indices,
register programming,
and ordering.
What Rust did help with was structure.
It made it easier to separate the dangerous hardware boundary from the
ordinary control logic.
That made the code more readable,
and it likely removed some classes of bugs that would have been easier
to write in C.

The third lesson is that formal verification should start from a narrow target.
Trying to verify the whole driver at once would have been a mistake.
The reflect loop was a good choice because it is small enough to model,
but rich enough to matter.
It includes the main ownership transfer that makes the data path subtle.
That said,
the current proof still stops at a skeleton in a few places.
So the next time I return to this project,
I should not overclaim.
The right framing is:
the model is in place,
the properties are clear,
and the remaining proof work is focused,
but it is still work.

Another practical lesson is that reproducibility matters more than it seems.
For hardware projects,
small setup details are easy to lose:
how the device is bound to `vfio-pci`,
which command verifies the model,
which run mode is meant for the final demo,
and what output indicates success.
Writing the repository `README.md` as a demo reproduction guide was worth it.
If I picked this project up again later,
that document would save real time.

If I could start over,
I would define the abstract ownership model earlier,
before writing as much of the reflect loop.
The runtime implementation already suggests the state machine,
but having the model first would have made some design choices cleaner.
In particular,
I would have made the link between pending rearms and Tx completion explicit
from day one,
because that relationship is the main reason the zero-copy path is correct.

I would also spend more time collecting benchmark data as the code evolved.
The driver now has enough structure that performance evaluation is possible,
but integrating measurements earlier would have helped guide
small implementation choices and would make the current report stronger.

Overall,
I think the project reached a useful midpoint.
It is more than a prototype sketch,
because the pure Rust driver really does initialize hardware-facing state
and expose working runtime modes.
It is less than a finished verification result,
because the proof still has admitted steps.
That is a fair place to stop for now.
The core ideas worked,
and the next steps are concrete.

## References

[1] Linux Kernel Documentation.
"VFIO - Virtual Function I/O."
https://www.kernel.org/doc/html/latest/driver-api/vfio.html

[2] DPDK Documentation 26.03.
"Poll Mode Driver."
https://doc.dpdk.org/guides-26.03/prog_guide/ethdev/ethdev.html

[3] Paul Emmerich et al.
"User Space Network Drivers."
ANCS 2019.
https://www.net.in.tum.de/fileadmin/bibtex/publications/papers/ixy_paper_draft2.pdf

[4] Andrea Lattuada et al.
"Verus: Verifying Rust Programs using Linear Ghost Types."
OOPSLA 2023.
https://doi.org/10.1145/3586037
