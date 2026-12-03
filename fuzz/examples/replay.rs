//! Runs fuzz inputs through a target without libFuzzer, against the crate as it is now (a fix
//! checked while the fuzzer runs on an older build, a regression replayed):
//! `cargo run --release --example replay -- <target> <file or directory>...`. With
//! `IW_FUZZ_SLOWEST=<n>` it prints the `n` inputs that took longest, with their sizes.

use std::time::Instant;

use iw_crdt_fuzz::targets::ALL;

fn main() {
    let mut args = std::env::args().skip(1);
    let name = args.next().expect("a target");
    let run = ALL
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("no target {name}"))
        .1;
    let slowest: usize = std::env::var("IW_FUZZ_SLOWEST")
        .ok()
        .and_then(|v| v.parse().ok())
        .unwrap_or(0);
    let mut times: Vec<(f64, usize, String)> = Vec::new();
    let mut n = 0;
    for a in args {
        let p = std::path::Path::new(&a);
        let files: Vec<_> = if p.is_dir() {
            std::fs::read_dir(p)
                .unwrap()
                .map(|e| e.unwrap().path())
                .collect()
        } else {
            vec![p.to_path_buf()]
        };
        for f in files {
            let data = std::fs::read(&f).unwrap();
            if slowest == 0 {
                println!("{}", f.display());
            }
            let t = Instant::now();
            run(&data);
            if slowest > 0 {
                times.push((
                    t.elapsed().as_secs_f64(),
                    data.len(),
                    f.display().to_string(),
                ));
            }
            n += 1;
        }
    }
    times.sort_by(|a, b| b.0.total_cmp(&a.0));
    for (s, len, f) in times.iter().take(slowest) {
        println!("{:9.3} ms  {len:6} bytes  {f}", s * 1000.0);
    }
    println!("{n} inputs of {name} passed");
}
