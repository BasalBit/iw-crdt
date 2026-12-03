//! Honest sessions with every check of the `session` target, without the fuzzer: a quick test
//! of the targets' own code (`cargo run --release --example sessions -- <first seed> <count>`).

use iw_crdt_fuzz::plan::{Plan, Run};

fn main() {
    let mut args = std::env::args().skip(1);
    let first: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(0);
    let n: u64 = args.next().and_then(|a| a.parse().ok()).unwrap_or(200);
    for seed in first..first + n {
        let steps = 20 + (seed as usize * 13) % 140;
        Run::plan(&Plan::random(seed, steps), true);
    }
    println!("{n} sessions from seed {first}: every check passed");
}
