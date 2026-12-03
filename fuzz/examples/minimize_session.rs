//! The smallest plan of a `session` input that still fails with a given message: steps taken
//! out one at a time, then the edits of its transactions; the plan that is left is printed
//! (`cargo run --release --example minimize_session -- <file> "<part of the message>"`).
//! `cargo fuzz tmin` cuts bytes, which the plan of a session is not made of.

use iw_crdt_fuzz::plan::{Plan, Run, Step};

fn fails(p: &Plan, what: &str) -> bool {
    let r = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
        Run::plan(p, true);
    }));
    match r {
        Ok(()) => false,
        Err(e) => {
            let m = e
                .downcast_ref::<String>()
                .cloned()
                .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
                .unwrap_or_default();
            m.contains(what)
        }
    }
}

fn main() {
    let mut args = std::env::args().skip(1);
    let file = args.next().unwrap();
    let what = args.next().unwrap();
    let data = std::fs::read(file).unwrap();
    let u = arbitrary::Unstructured::new(&data);
    let (mut plan, _): (Plan, &[u8]) = arbitrary::Arbitrary::arbitrary_take_rest(u).unwrap();
    plan.steps.truncate(iw_crdt_fuzz::plan::MAX_STEPS);
    std::panic::set_hook(Box::new(|_| {}));
    assert!(fails(&plan, &what), "it does not fail");
    // Steps, one at a time from the end.
    let mut i = plan.steps.len();
    while i > 0 {
        i -= 1;
        let mut q = plan.clone();
        q.steps.remove(i);
        if fails(&q, &what) {
            plan = q;
        }
    }
    // Edits of transactions, and lists inside them.
    for k in 0..plan.steps.len() {
        if let Step::Txn { edits, .. } = &plan.steps[k] {
            let mut j = edits.len();
            while j > 0 {
                j -= 1;
                let mut q = plan.clone();
                if let Step::Txn { edits, .. } = &mut q.steps[k] {
                    edits.remove(j);
                }
                if fails(&q, &what) {
                    plan = q;
                }
            }
        }
    }
    let _ = std::panic::take_hook();
    println!("{:#?}", plan);
}
