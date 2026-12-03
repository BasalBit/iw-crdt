//! The editing traces of github.com/josephg/editing-traces (CC BY 4.0; README.md, "The traces"),
//! downloaded once at a fixed commit into a cache beside this package, checked by SHA-256.

use std::path::{Path, PathBuf};
use std::process::Command;

use sha2::{Digest, Sha256};

use crate::engines::Patch;

/// The commit of github.com/josephg/editing-traces the traces are taken from.
pub const COMMIT: &str = "762fa6c51605c88a05ebe5c4b9d4540caca30b97";

/// Name, path in the repository, SHA-256 of the gzipped file.
pub const SEQUENTIAL: [(&str, &str, &str); 6] = [
    (
        "automerge-paper",
        "sequential_traces/ascii_only/automerge-paper.json.gz",
        "42c0ff1720c0cad77077e190e36135c9cab9f7bbc266351c0a7fe4981c6a1546",
    ),
    (
        "seph-blog1",
        "sequential_traces/ascii_only/seph-blog1.json.gz",
        "3a9967515e1dce748103b623512629f7d25a9a8bd362e465b9520aec750c536f",
    ),
    (
        "rustcode",
        "sequential_traces/ascii_only/rustcode.json.gz",
        "8c437698b099d9dcb322165026e02761495a80fec04adf783afac61b08be5e85",
    ),
    (
        "sveltecomponent",
        "sequential_traces/ascii_only/sveltecomponent.json.gz",
        "0393353a1ff0281f4a2adad080b0843bffa7988f9a4869ed04faf0984f78a234",
    ),
    (
        "json-crdt-patch",
        "sequential_traces/ascii_only/json-crdt-patch.json.gz",
        "0f3f468b7cafc7448f03ac7cb42db813163729006b49e4da059cda29576b2baa",
    ),
    (
        "json-crdt-blog-post",
        "sequential_traces/ascii_only/json-crdt-blog-post.json.gz",
        "4a376baaa596a587cbee471599115a2ae517392e5d71679738823e33f889b071",
    ),
];

pub const CONCURRENT: [(&str, &str, &str); 2] = [
    (
        "friendsforever",
        "concurrent_traces/friendsforever.json.gz",
        "c80f9ee71bb2f063d58d1db8513d60145f0f7e209f6c72c8600b22eee73a2769",
    ),
    (
        "clownschool",
        "concurrent_traces/clownschool.json.gz",
        "b53866c8ab53233755a7b6ad60698a66cad041607e95c07056b036f464240b94",
    ),
];

pub struct Sequential {
    pub txns: Vec<Vec<Patch>>,
    pub end: String,
}

pub struct ConcurrentTxn {
    pub parents: Vec<usize>,
    pub agent: usize,
    pub patches: Vec<Patch>,
}

pub struct Concurrent {
    pub agents: usize,
    pub txns: Vec<ConcurrentTxn>,
    pub end: String,
}

fn cache_dir() -> PathBuf {
    match std::env::var_os("IW_COMPARE_CACHE") {
        Some(d) => PathBuf::from(d),
        None => Path::new(env!("CARGO_MANIFEST_DIR")).join(".cache"),
    }
    .join("editing-traces")
    .join(&COMMIT[..12])
}

fn sha256(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect()
}

/// The gzipped file, from the cache or downloaded with curl; its checksum checked either way.
fn fetch(path: &str, sum: &str) -> Vec<u8> {
    let dir = cache_dir();
    let file = dir.join(path.replace('/', "__"));
    if let Ok(b) = std::fs::read(&file) {
        if sha256(&b) == sum {
            return b;
        }
        eprintln!("{}: checksum differs, downloading again", file.display());
    }
    std::fs::create_dir_all(&dir).expect("cannot make the cache directory");
    let url = format!("https://raw.githubusercontent.com/josephg/editing-traces/{COMMIT}/{path}");
    eprintln!("downloading {url}");
    let part = file.with_extension("part");
    let ok = Command::new("curl")
        .args(["-fsSL", "--retry", "3", "-o"])
        .arg(&part)
        .arg(&url)
        .status()
        .map(|s| s.success())
        .unwrap_or(false);
    if !ok {
        panic!(
            "could not download {url} with curl: put the file at {} by hand",
            file.display()
        );
    }
    let b = std::fs::read(&part).unwrap();
    let got = sha256(&b);
    assert_eq!(got, sum, "{url}: SHA-256 {got}, expected {sum}");
    std::fs::rename(&part, &file).unwrap();
    b
}

fn json(path: &str, sum: &str) -> serde_json::Value {
    use std::io::Read;
    let gz = fetch(path, sum);
    let mut s = String::new();
    flate2::read::GzDecoder::new(&gz[..])
        .read_to_string(&mut s)
        .unwrap();
    serde_json::from_str(&s).unwrap()
}

fn patches(v: &serde_json::Value) -> Vec<Patch> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|p| {
            let p = p.as_array().unwrap();
            (
                p[0].as_u64().unwrap() as usize,
                p[1].as_u64().unwrap() as usize,
                p[2].as_str().unwrap().to_string(),
            )
        })
        .collect()
}

pub fn sequential(name: &str) -> Sequential {
    let (_, path, sum) = SEQUENTIAL.iter().find(|t| t.0 == name).unwrap();
    let v = json(path, sum);
    assert_eq!(v["startContent"].as_str(), Some(""));
    let end = v["endContent"].as_str().unwrap().to_string();
    assert!(end.is_ascii(), "the ascii_only traces are ASCII");
    let txns = v["txns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| patches(&t["patches"]))
        .collect();
    Sequential { txns, end }
}

pub fn concurrent(name: &str) -> Concurrent {
    let (_, path, sum) = CONCURRENT.iter().find(|t| t.0 == name).unwrap();
    let v = json(path, sum);
    let end = v["endContent"].as_str().unwrap().to_string();
    assert!(end.is_ascii());
    let agents = v["numAgents"].as_u64().unwrap() as usize;
    let txns = v["txns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| ConcurrentTxn {
            parents: t["parents"]
                .as_array()
                .unwrap()
                .iter()
                .map(|p| p.as_u64().unwrap() as usize)
                .collect(),
            agent: t["agent"].as_u64().unwrap() as usize,
            patches: patches(&t["patches"]),
        })
        .collect();
    Concurrent { agents, txns, end }
}

/// For each transaction of a concurrent trace, the earlier transactions its agent's replica must
/// import first, in the trace's order (which is causal), so that it holds exactly what the
/// transaction's parents name; and last, for each agent, what it still lacks of the whole trace.
pub fn plan(t: &Concurrent) -> (Vec<Vec<usize>>, Vec<Vec<usize>>) {
    let n = t.txns.len();
    let mut have = vec![vec![false; n]; t.agents];
    let mut before = Vec::with_capacity(n);
    let take = |have: &mut Vec<bool>, roots: &[usize]| {
        let mut got = Vec::new();
        let mut stack: Vec<usize> = roots.to_vec();
        while let Some(j) = stack.pop() {
            if have[j] {
                continue;
            }
            have[j] = true;
            got.push(j);
            stack.extend(t.txns[j].parents.iter().copied());
        }
        got.sort_unstable();
        got
    };
    for (i, txn) in t.txns.iter().enumerate() {
        let a = txn.agent;
        for &p in &txn.parents {
            assert!(p < i, "parents come first");
        }
        before.push(take(&mut have[a], &txn.parents));
        have[a][i] = true;
    }
    let all: Vec<usize> = (0..n).collect();
    let last = (0..t.agents).map(|a| take(&mut have[a], &all)).collect();
    (before, last)
}
