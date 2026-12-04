//! iw-crdt, Yrs and Loro on the same workloads: the standard editing traces, keystrokes from
//! another replica, a book, rich text, two replicas apart, undo and redo. README.md beside this
//! file says what each number is and how it was measured.
//!
//! ```bash
//! cargo run --release --manifest-path compare/Cargo.toml            # everything, five runs
//! cargo run --release --manifest-path compare/Cargo.toml -- --runs 7 --only traces,book
//! ```

mod alloc;
mod engines;
mod report;
mod scripts;
mod traces;
mod workloads;

use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::process::Command;

use engines::Engine;
use engines::iw::Iw;
use engines::lo::Lo;
use engines::y::Y;
use report::Rec;

#[global_allocator]
static ALLOC: alloc::Counting = alloc::Counting;

struct Sizes {
    book_paragraphs: usize,
    keystrokes: usize,
    rich_words: usize,
    apart_paragraphs: usize,
    apart_edits: usize,
    undo_words: usize,
}

const FULL: Sizes = Sizes {
    book_paragraphs: 10_000,
    keystrokes: 5_000,
    rich_words: 20_000,
    apart_paragraphs: 1_000,
    apart_edits: 5_000,
    undo_words: 2_000,
};

const QUICK: Sizes = Sizes {
    book_paragraphs: 500,
    keystrokes: 500,
    rich_words: 2_000,
    apart_paragraphs: 200,
    apart_edits: 500,
    undo_words: 200,
};

const WORKLOADS: [&str; 7] = [
    "traces",
    "concurrent",
    "keystrokes",
    "book",
    "rich",
    "apart",
    "undo",
];

fn message(e: &(dyn std::any::Any + Send)) -> String {
    if let Some(s) = e.downcast_ref::<String>() {
        s.clone()
    } else if let Some(s) = e.downcast_ref::<&str>() {
        s.to_string()
    } else {
        "a panic".into()
    }
}

/// One measurement: a workload and its case, run for one library in a process of its own, so
/// that no library runs on a heap another workload or library left behind.
struct Task {
    workload: &'static str,
    case: String,
    id: String,
}

fn tasks(on: impl Fn(&str) -> bool, sz: &Sizes) -> Vec<Task> {
    let mut out = Vec::new();
    let mut add = |workload, case: String, id: String| out.push(Task { workload, case, id });
    if on("traces") {
        for t in traces::SEQUENTIAL {
            add("Editing traces", t.0.into(), format!("traces:{}", t.0));
        }
    }
    if on("concurrent") {
        for t in traces::CONCURRENT {
            add(
                "Concurrent editing traces",
                t.0.into(),
                format!("concurrent:{}", t.0),
            );
        }
    }
    if on("keystrokes") {
        add(
            "Keystrokes from another replica",
            "at the end of automerge-paper's document, with its whole history".into(),
            "keystrokes".into(),
        );
    }
    if on("book") {
        add(
            "A book",
            format!("{} paragraphs", sz.book_paragraphs),
            "book".into(),
        );
    }
    if on("rich") {
        add("Rich text", String::new(), "rich".into());
    }
    if on("apart") {
        add("Two replicas apart", String::new(), "apart".into());
    }
    if on("undo") {
        add("Undo and redo", String::new(), "undo".into());
    }
    out
}

/// In the child: makes what the task takes (nothing of it timed), then runs its workload with `E`.
fn run_task<E: Engine>(id: &str, sz: &Sizes, r: &mut Rec) {
    match id.split_once(':') {
        Some(("traces", name)) => workloads::sequential::<E>(&traces::sequential(name), r),
        Some(("concurrent", name)) => {
            let c = traces::concurrent(name);
            let p = traces::plan(&c);
            workloads::concurrent::<E>(&c, &p, r)
        }
        _ => match id {
            "keystrokes" => {
                let t = traces::sequential("automerge-paper");
                workloads::keystrokes_after_trace::<E>(&t, sz.keystrokes, r)
            }
            "book" => workloads::book::<E>(&scripts::book(sz.book_paragraphs), sz.keystrokes, r),
            "rich" => workloads::rich::<E>(&scripts::rich(sz.rich_words), r),
            "apart" => {
                workloads::apart::<E>(&scripts::apart(sz.apart_paragraphs, sz.apart_edits), r)
            }
            "undo" => workloads::undo::<E>(sz.undo_words, r),
            other => panic!("no task {other}"),
        },
    }
}

/// The child's part: one task for one library; what it measured, or why it failed, as one line
/// of JSON on standard output.
fn child(id: &str, lib: &str, sz: &Sizes) {
    let mut r = Rec::default();
    r.at("", "", lib);
    let done = catch_unwind(AssertUnwindSafe(|| match lib {
        "iw-crdt" => run_task::<Iw>(id, sz, &mut r),
        "Yrs" => run_task::<Y>(id, sz, &mut r),
        "Loro" => run_task::<Lo>(id, sz, &mut r),
        other => panic!("no library {other}"),
    }));
    let rows: Vec<serde_json::Value> = r
        .rows
        .iter()
        .map(|row| {
            serde_json::json!({"metric": row.metric, "unit": row.kind.name(), "value": row.values[0]})
        })
        .collect();
    let failure = done.err().map(|e| message(&*e));
    println!("{}", serde_json::json!({"rows": rows, "failure": failure}));
}

/// The parent's part: runs a task for a library in a child and takes in what it measured.
fn measure(task: &Task, lib: &str, run: usize, quick: bool, r: &mut Rec) {
    r.at(task.workload, &task.case, lib);
    let mut cmd = Command::new(std::env::current_exe().unwrap());
    cmd.args(["--child", &task.id, lib]);
    if quick {
        cmd.arg("--quick");
    }
    let failed = |r: &mut Rec, m: String| {
        eprintln!(
            "FAILED {} / {} / {lib} (run {run}): {m}",
            task.workload, task.case
        );
        r.failures.push(report::Failure {
            workload: task.workload.into(),
            case: task.case.clone(),
            lib: lib.into(),
            run,
            message: m,
        });
    };
    let out = match cmd.stderr(std::process::Stdio::inherit()).output() {
        Ok(o) => o,
        Err(e) => return failed(r, format!("could not start the child: {e}")),
    };
    let text = String::from_utf8_lossy(&out.stdout);
    let Some(v) = text
        .lines()
        .last()
        .and_then(|l| serde_json::from_str::<serde_json::Value>(l).ok())
    else {
        return failed(
            r,
            format!("the child ended without a result ({})", out.status),
        );
    };
    for row in v["rows"].as_array().unwrap() {
        let kind = report::Kind::parse(row["unit"].as_str().unwrap());
        r.add(
            row["metric"].as_str().unwrap(),
            kind,
            row["value"].as_f64().unwrap(),
        );
    }
    if let Some(m) = v["failure"].as_str() {
        failed(r, m.to_string());
    }
}

fn sh(cmd: &str, args: &[&str]) -> String {
    Command::new(cmd)
        .args(args)
        .output()
        .ok()
        .filter(|o| o.status.success())
        .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
        .unwrap_or_default()
}

fn machine() -> serde_json::Value {
    let cpu = {
        let s = sh("sysctl", &["-n", "machdep.cpu.brand_string"]);
        if s.is_empty() {
            std::fs::read_to_string("/proc/cpuinfo")
                .ok()
                .and_then(|c| {
                    c.lines()
                        .find(|l| l.starts_with("model name"))
                        .map(|l| l.split(':').nth(1).unwrap_or("").trim().to_string())
                })
                .unwrap_or_default()
        } else {
            s
        }
    };
    let mem = sh("sysctl", &["-n", "hw.memsize"])
        .parse::<u64>()
        .ok()
        .map(|b| format!("{} GB", b >> 30))
        .unwrap_or_default();
    let mac = sh("sw_vers", &["-productVersion"]);
    let os = if mac.is_empty() {
        sh("uname", &["-sr"])
    } else {
        format!("macOS {mac}")
    };
    let iw_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("..");
    let iw_dir = iw_dir.to_string_lossy();
    let commit = sh("git", &["-C", &iw_dir, "rev-parse", "--short=12", "HEAD"]);
    let dirty = !sh(
        "git",
        &[
            "-C",
            &iw_dir,
            "status",
            "--porcelain",
            "--",
            "src",
            "Cargo.toml",
        ],
    )
    .is_empty();
    serde_json::json!({
        "cpu": cpu,
        "cores": std::thread::available_parallelism().map(|n| n.get()).unwrap_or(0),
        "memory": mem,
        "os": os,
        "rustc": env!("CMP_RUSTC"),
        "libraries": env!("CMP_LIBS"),
        "iw_crdt_commit": if dirty { format!("{commit} with changes") } else { commit },
        "traces_commit": traces::COMMIT,
        "date": sh("date", &["-u", "+%Y-%m-%d %H:%M UTC"]),
        "profile": if cfg!(debug_assertions) { "debug" } else { "release" },
    })
}

/// The numbers the repository's README shows: a label, then the workload, case and measure.
/// An empty measure is the rich text's first one (named after its counts); "A book" takes the
/// case of the size measured.
const KEYS: [(&str, &str, &str, &str); 19] = [
    (
        "automerge-paper: 259,778 edits, a transaction each",
        "Editing traces",
        "automerge-paper",
        "apply, a transaction per edit",
    ),
    (
        "automerge-paper: the same edits in one transaction",
        "Editing traces",
        "automerge-paper",
        "apply, all in one transaction",
    ),
    (
        "automerge-paper: memory held after the edits",
        "Editing traces",
        "automerge-paper",
        "memory held after the edits",
    ),
    (
        "automerge-paper: snapshot size",
        "Editing traces",
        "automerge-paper",
        "snapshot: size",
    ),
    (
        "automerge-paper: load the snapshot, to the text",
        "Editing traces",
        "automerge-paper",
        "snapshot: load, to the text",
    ),
    (
        "automerge-paper: every update imported into a new replica",
        "Editing traces",
        "automerge-paper",
        "updates: import into a new replica, to the text",
    ),
    (
        "friendsforever (2 writers): each keystroke made and sent, the other's taken",
        "Concurrent editing traces",
        "friendsforever",
        "replay: each agent's edits, the others' updates as the trace says",
    ),
    (
        "friendsforever: a new replica takes those updates one by one",
        "Concurrent editing traces",
        "friendsforever",
        "merge: a new replica takes every update, one by one",
    ),
    (
        "friendsforever: the same history as one update, into a new replica",
        "Concurrent editing traces",
        "friendsforever",
        "updates: import into a new replica, to the text",
    ),
    (
        "friendsforever: the updates sent, their size together",
        "Concurrent editing traces",
        "friendsforever",
        "updates sent, together",
    ),
    (
        "Book of 660,000 words: load the snapshot, to the text",
        "A book",
        "",
        "snapshot: load, to the text",
    ),
    (
        "Book: memory held after a load",
        "A book",
        "",
        "memory held after a load",
    ),
    (
        "Book: a keystroke at its end and its update, p50",
        "A book",
        "",
        "a keystroke at the end and its update, p50",
    ),
    (
        "Book: another replica's keystroke taken, p99",
        "A book",
        "",
        "another's keystroke taken, p99",
    ),
    (
        "Rich text: 130,081 keystrokes and 8,744 marks, a transaction each",
        "Rich text",
        "",
        "",
    ),
    (
        "Rich text: read the formatted text",
        "Rich text",
        "",
        "read the formatted text",
    ),
    (
        "Two replicas, 5,000 offline edits each: one takes the other's",
        "Two replicas apart",
        "",
        "merge: A takes B's edits, to the text",
    ),
    (
        "Two replicas: the update of one's 5,000 edits, its size",
        "Two replicas apart",
        "",
        "A's edits: update size",
    ),
    (
        "Undo 2,000 steps of one's own among another's typing",
        "Undo and redo",
        "",
        "undo 2000 steps, one after another",
    ),
];

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    let mut runs = 5;
    let mut only: Vec<String> = WORKLOADS.iter().map(|s| s.to_string()).collect();
    let mut quick = false;
    let mut child_task: Option<(String, String)> = None;
    let mut i = 0;
    while i < args.len() {
        match args[i].as_str() {
            "--child" => {
                child_task = Some((args[i + 1].clone(), args[i + 2].clone()));
                i += 2;
            }
            "--runs" => {
                runs = args[i + 1].parse().expect("--runs <n>");
                i += 1;
            }
            "--only" => {
                only = args[i + 1].split(',').map(|s| s.to_string()).collect();
                for w in &only {
                    assert!(
                        WORKLOADS.contains(&w.as_str()),
                        "--only takes {WORKLOADS:?}"
                    );
                }
                i += 1;
            }
            "--quick" => quick = true,
            other => panic!("unknown argument {other} (--runs <n>, --only <workloads>, --quick)"),
        }
        i += 1;
    }
    if cfg!(debug_assertions) {
        eprintln!("note: a debug build; measure with --release");
    }
    let sz = if quick { &QUICK } else { &FULL };
    if let Some((id, lib)) = child_task {
        return child(&id, &lib, sz);
    }
    let on = |w: &str| only.iter().any(|o| o == w);

    // Only for the names of measures; each child makes what its task takes.
    let book = scripts::book(sz.book_paragraphs);
    let rich = scripts::rich(sz.rich_words);
    let book_case = format!("{} paragraphs", sz.book_paragraphs);
    eprintln!(
        "book: {} words, {} bytes; rich text: {} keystrokes, {} marks",
        book.len(),
        book.iter().map(|w| w.len()).sum::<usize>(),
        rich.keystrokes,
        rich.marks,
    );
    drop(book);

    let tasks = tasks(on, sz);
    let mut r = Rec::default();
    for run in 0..runs {
        eprintln!("run {} of {runs}", run + 1);
        for task in &tasks {
            // The order of the libraries turns with the run.
            for k in 0..3 {
                measure(task, report::LIBS[(run + k) % 3], run, quick, &mut r);
            }
        }
    }

    let meta = {
        let mut m = machine();
        m["runs"] = runs.into();
        m["quick"] = quick.into();
        m["workloads"] = only.clone().into();
        m
    };
    let rich_metric = format!(
        "type {} keystrokes and set {} marks, a transaction each",
        rich.keystrokes, rich.marks
    );
    let keys: Vec<(&str, &str, &str, &str)> = KEYS
        .iter()
        .map(|k| {
            if k.1 == "Rich text" && k.3.is_empty() {
                (k.0, k.1, k.2, rich_metric.as_str())
            } else if k.1 == "A book" {
                (k.0, k.1, book_case.as_str(), k.3)
            } else {
                *k
            }
        })
        .collect();
    let mut md = String::new();
    md.push_str(&format!(
        "{}, {} cores, {}, {}; {}; {}; iw-crdt at {}; traces at {}; {} runs ({}), medians with the lowest and highest run in brackets.\n\n",
        meta["cpu"].as_str().unwrap_or(""),
        meta["cores"],
        meta["memory"].as_str().unwrap_or(""),
        meta["os"].as_str().unwrap_or(""),
        meta["rustc"].as_str().unwrap_or(""),
        meta["libraries"].as_str().unwrap_or(""),
        meta["iw_crdt_commit"].as_str().unwrap_or(""),
        &traces::COMMIT[..12],
        runs,
        meta["date"].as_str().unwrap_or(""),
    ));
    md.push_str("### Key numbers\n\n");
    md.push_str(&r.key_table(&keys));
    md.push_str(&r.markdown());
    println!("{md}");

    let dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("results");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("results.md"), &md).unwrap();
    std::fs::write(
        dir.join("results.json"),
        serde_json::to_string_pretty(&r.json(meta)).unwrap(),
    )
    .unwrap();
    eprintln!("written: {}", dir.join("results.json").display());
    if !r.failures.is_empty() {
        eprintln!(
            "{} failures (listed at the end of the tables)",
            r.failures.len()
        );
        std::process::exit(1);
    }
}
