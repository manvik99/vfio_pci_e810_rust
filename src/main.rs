//! CLI entry point for the pure-Rust E810 userspace driver.
//!
//! Argument parsing matches the C driver's `main()` exactly: manual `argv`
//! iteration with the same flag names, value ranges, and error messages.
//!
//! When compiled with `--features c-init`, the C driver performs setup and
//! this binary delegates to the FFI handoff path instead.

#[cfg(not(feature = "c-init"))]
fn main() {
    env_logger::Builder::from_env(env_logger::Env::default().default_filter_or("info"))
        .format_timestamp(None)
        .init();

    let args: Vec<String> = std::env::args().collect();
    let prog = &args[0];

    if args.len() < 2 {
        print_usage(prog);
        std::process::exit(1);
    }

    let bdf = args[1].clone();

    // Default values matching C
    let mut mode = Mode::None;
    let mut rx_listen_timeout_s: i32 = 30;
    let mut rx_reflect_timeout_s: i32 = 30;
    let mut tx_send_dst_mac = [0u8; 6];
    let mut tx_send_count: i32 = 1;
    let mut tx_send_interval_ms: i32 = 100;
    let mut tx_send_payload = "vfio-pci-e810-rust-userspace-tx".to_string();
    let mut tx_bench_dst_mac = [0u8; 6];
    let mut tx_bench_seconds: i32 = 0;
    let mut tx_bench_payload_len: i32 = 0;
    let mut txq_count: u16 = 1;
    let mut tx_desc_count: u16 = vfio_pci_e810_rust::descriptor::ICE_TX_DESC_COUNT;
    let mut use_hugepages = false;
    let mut hugepage_dir = "/mnt/huge".to_string();
    let mut pin_cpus = false;
    let mut dump_topo = false;
    let mut qparent_override: Option<u32> = None;

    if args.len() >= 3 {
        let mut i = 2;
        let mut mode_set = false;

        while i < args.len() {
            match args[i].as_str() {
                "--rx-listen" => {
                    if mode_set {
                        eprintln!(
                            "only one mode allowed (--rx-listen/--rx-reflect/--tx-send/--tx-bench)"
                        );
                        std::process::exit(1);
                    }
                    mode_set = true;
                    mode = Mode::RxListen;
                    i += 1;
                    if i < args.len() && !args[i].starts_with("--") {
                        match parse_int_range(&args[i], 1, 3600) {
                            Some(v) => rx_listen_timeout_s = v,
                            None => {
                                eprintln!(
                                    "invalid --rx-listen timeout '{}' (expected 1..3600 seconds)",
                                    args[i]
                                );
                                std::process::exit(1);
                            }
                        }
                        i += 1;
                    }
                }
                "--rx-reflect" => {
                    if mode_set {
                        eprintln!(
                            "only one mode allowed (--rx-listen/--rx-reflect/--tx-send/--tx-bench)"
                        );
                        std::process::exit(1);
                    }
                    mode_set = true;
                    mode = Mode::RxReflect;
                    i += 1;
                    if i < args.len() && !args[i].starts_with("--") {
                        match parse_int_range(&args[i], 1, 3600) {
                            Some(v) => rx_reflect_timeout_s = v,
                            None => {
                                eprintln!(
                                    "invalid --rx-reflect timeout '{}' (expected 1..3600 seconds)",
                                    args[i]
                                );
                                std::process::exit(1);
                            }
                        }
                        i += 1;
                    }
                }
                "--tx-send" => {
                    if mode_set {
                        eprintln!(
                            "only one mode allowed (--rx-listen/--rx-reflect/--tx-send/--tx-bench)"
                        );
                        std::process::exit(1);
                    }
                    mode_set = true;
                    mode = Mode::TxSend;
                    i += 1;
                    if i >= args.len() {
                        eprintln!("--tx-send requires <dst-mac>");
                        std::process::exit(1);
                    }
                    match parse_mac_addr(&args[i]) {
                        Some(mac) => tx_send_dst_mac = mac,
                        None => {
                            eprintln!("invalid dst MAC '{}' (expected aa:bb:cc:dd:ee:ff)", args[i]);
                            std::process::exit(1);
                        }
                    }
                    i += 1;
                    if i < args.len() && !args[i].starts_with("--") {
                        match parse_int_range(&args[i], 1, 1_000_000) {
                            Some(v) => tx_send_count = v,
                            None => {
                                eprintln!(
                                    "invalid --tx-send count '{}' (expected 1..1000000)",
                                    args[i]
                                );
                                std::process::exit(1);
                            }
                        }
                        i += 1;
                    }
                    if i < args.len() && !args[i].starts_with("--") {
                        match parse_int_range(&args[i], 0, 60_000) {
                            Some(v) => tx_send_interval_ms = v,
                            None => {
                                eprintln!(
                                    "invalid --tx-send interval '{}' ms (expected 0..60000)",
                                    args[i]
                                );
                                std::process::exit(1);
                            }
                        }
                        i += 1;
                    }
                    if i < args.len() && !args[i].starts_with("--") {
                        tx_send_payload = args[i].clone();
                        i += 1;
                    }
                }
                "--tx-bench" => {
                    if mode_set {
                        eprintln!(
                            "only one mode allowed (--rx-listen/--rx-reflect/--tx-send/--tx-bench)"
                        );
                        std::process::exit(1);
                    }
                    mode_set = true;
                    mode = Mode::TxBench;
                    if i + 3 >= args.len() {
                        eprintln!("--tx-bench requires <seconds> <dst-mac> <payload-len>");
                        std::process::exit(1);
                    }
                    match parse_int_range(&args[i + 1], 1, 3600) {
                        Some(v) => tx_bench_seconds = v,
                        None => {
                            eprintln!(
                                "invalid --tx-bench seconds '{}' (expected 1..3600)",
                                args[i + 1]
                            );
                            std::process::exit(1);
                        }
                    }
                    match parse_mac_addr(&args[i + 2]) {
                        Some(mac) => tx_bench_dst_mac = mac,
                        None => {
                            eprintln!(
                                "invalid dst MAC '{}' (expected aa:bb:cc:dd:ee:ff)",
                                args[i + 2]
                            );
                            std::process::exit(1);
                        }
                    }
                    let max_payload =
                        vfio_pci_e810_rust::descriptor::ICE_TX_PKT_BUF_SIZE as i32 - 14;
                    match parse_int_range(&args[i + 3], 0, max_payload) {
                        Some(v) => tx_bench_payload_len = v,
                        None => {
                            eprintln!(
                                "invalid --tx-bench payload-len '{}' (expected 0..{})",
                                args[i + 3],
                                max_payload
                            );
                            std::process::exit(1);
                        }
                    }
                    i += 4;
                }
                "--hugepages" => {
                    use_hugepages = true;
                    i += 1;
                }
                "--hugepage-dir" => {
                    if i + 1 >= args.len() {
                        eprintln!("--hugepage-dir requires <dir>");
                        std::process::exit(1);
                    }
                    hugepage_dir = args[i + 1].clone();
                    i += 2;
                }
                "--tx-queues" => {
                    if i + 1 >= args.len() {
                        eprintln!("--tx-queues requires <n>");
                        std::process::exit(1);
                    }
                    match parse_int_range(&args[i + 1], 1, 1024) {
                        Some(v) => txq_count = v as u16,
                        None => {
                            eprintln!("invalid --tx-queues '{}' (expected 1..1024)", args[i + 1]);
                            std::process::exit(1);
                        }
                    }
                    i += 2;
                }
                "--tx-desc-count" => {
                    if i + 1 >= args.len() {
                        eprintln!("--tx-desc-count requires <n>");
                        std::process::exit(1);
                    }
                    match parse_int_range(&args[i + 1], 32, 8192) {
                        Some(v) => tx_desc_count = v as u16,
                        None => {
                            eprintln!(
                                "invalid --tx-desc-count '{}' (expected 32..8192)",
                                args[i + 1]
                            );
                            std::process::exit(1);
                        }
                    }
                    i += 2;
                }
                "--pin-cpus" => {
                    pin_cpus = true;
                    i += 1;
                }
                "--dump-topo" => {
                    dump_topo = true;
                    i += 1;
                }
                "--qparent-teid" => {
                    if i + 1 >= args.len() {
                        eprintln!("--qparent-teid requires <hex>");
                        std::process::exit(1);
                    }
                    match parse_u32_hex(&args[i + 1]) {
                        Some(v) => qparent_override = Some(v),
                        None => {
                            eprintln!("invalid --qparent-teid '{}'", args[i + 1]);
                            std::process::exit(1);
                        }
                    }
                    i += 2;
                }
                other => {
                    eprintln!("unknown option: {}", other);
                    std::process::exit(1);
                }
            }
        }

        if !mode_set {
            eprintln!("one mode is required (--rx-listen/--rx-reflect/--tx-send/--tx-bench)");
            std::process::exit(1);
        }
    }

    let config = vfio_pci_e810_rust::driver::DriverConfig {
        bdf,
        txq_count,
        tx_desc_count,
        use_hugepages,
        hugepage_dir,
        dump_topo,
        qparent_override,
        pin_cpus,
    };

    let mut driver = match vfio_pci_e810_rust::driver::IceDriver::init(config) {
        Ok(d) => d,
        Err(e) => {
            eprintln!("[vfio_pci_e810_rust] initialization failed: {}", e);
            std::process::exit(1);
        }
    };

    let result = match mode {
        Mode::RxListen => {
            log::info!("[vfio_pci_e810_rust] running rx listen path");
            driver.run_rx_listen((rx_listen_timeout_s * 1000) as u32)
        }
        Mode::RxReflect => {
            log::info!("[vfio_pci_e810_rust] running rx reflect path");
            driver.run_rx_reflect((rx_reflect_timeout_s * 1000) as u32)
        }
        Mode::TxSend => {
            log::info!("[vfio_pci_e810_rust] running tx send path");
            driver.run_tx_send(
                &tx_send_dst_mac,
                tx_send_count as u32,
                tx_send_interval_ms as u32,
                &tx_send_payload,
            )
        }
        Mode::TxBench => {
            log::info!("[vfio_pci_e810_rust] running tx bench path");
            driver.run_tx_bench(
                &tx_bench_dst_mac,
                tx_bench_seconds as u32,
                tx_bench_payload_len as usize,
            )
        }
        Mode::None => {
            eprintln!("no mode specified");
            std::process::exit(1);
        }
    };

    if let Err(e) = result {
        eprintln!("[vfio_pci_e810_rust] error: {}", e);
        std::process::exit(1);
    }
}

// FFI path: when compiled with --features c-init, delegate to C
#[cfg(feature = "c-init")]
fn main() {
    use std::ffi::CString;
    use std::os::raw::c_char;

    extern "C" {
        fn c_driver_main(argc: i32, argv: *mut *mut c_char) -> i32;
    }

    let args: Vec<String> = std::env::args().collect();

    let mut c_args = Vec::with_capacity(args.len());
    for arg in args {
        match CString::new(arg) {
            Ok(s) => c_args.push(s),
            Err(_) => {
                eprintln!("argument contains NUL byte");
                std::process::exit(2);
            }
        }
    }

    let mut argv: Vec<*mut c_char> = c_args
        .iter_mut()
        .map(|s| s.as_ptr() as *mut c_char)
        .collect();

    let rc = unsafe { c_driver_main(argv.len() as i32, argv.as_mut_ptr()) };
    std::process::exit(rc);
}

// =========================================================================
// Mode enum
// =========================================================================

#[derive(PartialEq)]
enum Mode {
    None,
    RxListen,
    RxReflect,
    TxSend,
    TxBench,
}

// =========================================================================
// Parsing helpers (match C parse_int_range, parse_mac_addr, parse_u32_hex)
// =========================================================================

fn parse_int_range(s: &str, min_v: i32, max_v: i32) -> Option<i32> {
    let v: i32 = s.parse().ok()?;
    if v < min_v || v > max_v {
        return None;
    }
    Some(v)
}

fn parse_mac_addr(s: &str) -> Option<[u8; 6]> {
    let parts: Vec<&str> = s.split(':').collect();
    if parts.len() != 6 {
        return None;
    }
    let mut mac = [0u8; 6];
    for (i, part) in parts.iter().enumerate() {
        mac[i] = u8::from_str_radix(part, 16).ok()?;
    }
    Some(mac)
}

fn parse_u32_hex(s: &str) -> Option<u32> {
    let s = s
        .strip_prefix("0x")
        .or_else(|| s.strip_prefix("0X"))
        .unwrap_or(s);
    u32::from_str_radix(s, 16).ok()
}

fn print_usage(prog: &str) {
    eprintln!("Usage: {} <BDF> [--rx-listen [seconds]|--rx-reflect [seconds]|--tx-send <dst-mac> [count] [interval-ms] [payload]|--tx-bench <seconds> <dst-mac> <payload-len>] [--tx-queues <n>] [--tx-desc-count <n>] [--pin-cpus] [--dump-topo] [--qparent-teid <hex>] [--hugepages [--hugepage-dir <dir>]]", prog);
    eprintln!("Example: {} 0000:17:00.0 --rx-listen", prog);
    eprintln!("Example: {} 0000:17:00.0 --rx-listen 60", prog);
    eprintln!("Example: {} 0000:17:00.0 --rx-reflect 60", prog);
    eprintln!("Example: {} 0000:17:00.0 --tx-send aa:bb:cc:dd:ee:ff", prog);
    eprintln!(
        "Example: {} 0000:17:00.0 --tx-send aa:bb:cc:dd:ee:ff 20 100 hello",
        prog
    );
    eprintln!(
        "Example: {} 0000:17:00.0 --tx-bench 10 aa:bb:cc:dd:ee:ff 46",
        prog
    );
    eprintln!(
        "Example: {} 0000:17:00.0 --tx-bench 15 aa:bb:cc:dd:ee:ff 1472 --hugepages --hugepage-dir /mnt/huge",
        prog
    );
}
