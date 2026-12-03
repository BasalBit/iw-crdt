//! Runs fuzz inputs through a target without libFuzzer, against the crate as it is now (a fix
//! checked while the fuzzer runs on an older build, a regression replayed):
//! `cargo run --release --example replay -- <target> <file or directory>...`.

use iw_crdt_fuzz::targets::ALL;

fn main() {
    let mut args = std::env::args().skip(1);
    let name = args.next().expect("a target");
    let run = ALL
        .iter()
        .find(|(n, _)| *n == name)
        .unwrap_or_else(|| panic!("no target {name}"))
        .1;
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
            println!("{}", f.display());
            run(&data);
            n += 1;
        }
    }
    println!("{n} inputs of {name} passed");
}
