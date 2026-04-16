# `vfio_pci_e810_rust` Final Demo Reproduction

This README is the grading guide for the final project code in `/users/manvik12/vfio_pci_e810_rust`.
It lists the exact commands needed to build the driver, verify the Verus model, and reproduce the main runtime demos.

## Prerequisites

1. Use a Linux machine with an Intel E810 NIC available for VFIO testing.
2. Install a current Rust toolchain with `cargo` and `rustc`.
3. Make sure the Linux VFIO modules are available:
   - `vfio`
   - `vfio_iommu_type1`
   - `vfio-pci`
4. Bind the E810 device you want to test to `vfio-pci`.
5. Run the demo commands with privileges that can access `/dev/vfio/*`.
6. If you want hugepage-backed DMA, mount a hugetlbfs directory such as `/mnt/huge`.
7. For model checking, make sure Verus is available at `../verus/verus`.

## Step 1: Build the Rust driver

From the repository root:

```bash
cd /users/manvik12/vfio_pci_e810_rust
cargo build --release
```

The binary used in the demo is:

```text
/users/manvik12/vfio_pci_e810_rust/target/release/vfio_pci_e810_rust
```

You can also build with the helper script:

```bash
cd /users/manvik12/vfio_pci_e810_rust
./build.sh
```

## Step 2: Verify the Verus model

Run the model verification command from the repository root:

```bash
cd /users/manvik12/vfio_pci_e810_rust
../verus/verus --crate-type=lib /users/manvik12/vfio_pci_e810_rust/verus/lib.rs
```

This checks the Verus model modules rooted at `verus/lib.rs`.

## Step 3: Reproduce the runtime demo

Replace `0000:17:00.0` with the PCI BDF of your E810 device.
Replace `aa:bb:cc:dd:ee:ff` with a destination MAC address from your test setup.

### Option A: Receive-only demo

Listen for traffic for 60 seconds:

```bash
sudo ./target/release/vfio_pci_e810_rust 0000:17:00.0 --rx-listen 60
```

### Option B: Receive-and-reflect demo

Reflect received packets back out for 60 seconds:

```bash
sudo ./target/release/vfio_pci_e810_rust 0000:17:00.0 --rx-reflect 60
```

### Option C: Controlled transmit demo

Send 20 packets at 100 ms intervals with a visible payload:

```bash
sudo ./target/release/vfio_pci_e810_rust 0000:17:00.0 --tx-send aa:bb:cc:dd:ee:ff 20 100 hello
```

### Option D: Throughput benchmark demo

Run a 10-second transmit benchmark:

```bash
sudo ./target/release/vfio_pci_e810_rust 0000:17:00.0 --tx-bench 10 aa:bb:cc:dd:ee:ff 1000
```

If your final demo used hugepage-backed DMA, run:

```bash
sudo ./target/release/vfio_pci_e810_rust 0000:17:00.0 --tx-bench 10 aa:bb:cc:dd:ee:ff 1000 --hugepages --hugepage-dir /mnt/huge
```

The hugepage path creates hugetlbfs files with a `vfio_pci_e810_rust_hp_<pid>` prefix.

## Notes

- The default path in this repository is the pure Rust driver in `src/`.
- The optional `c-init` feature exists for a C-to-Rust handoff path, but this repository does not include the external C object/library required to link that mode by itself.
