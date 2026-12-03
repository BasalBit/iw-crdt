//! What was measured, and how it is printed (Markdown) and written (JSON).

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::time::Instant;

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Kind {
    /// Milliseconds.
    Ms,
    /// Microseconds.
    Us,
    Bytes,
    Count,
}

impl Kind {
    pub fn parse(s: &str) -> Kind {
        match s {
            "ms" => Kind::Ms,
            "us" => Kind::Us,
            "bytes" => Kind::Bytes,
            "count" => Kind::Count,
            other => panic!("no unit {other}"),
        }
    }

    pub fn name(self) -> &'static str {
        match self {
            Kind::Ms => "ms",
            Kind::Us => "us",
            Kind::Bytes => "bytes",
            Kind::Count => "count",
        }
    }
}

pub struct Row {
    pub workload: String,
    pub case: String,
    pub metric: String,
    pub kind: Kind,
    pub lib: String,
    pub values: Vec<f64>,
}

pub struct Failure {
    pub workload: String,
    pub case: String,
    pub lib: String,
    pub run: usize,
    pub message: String,
}

pub const LIBS: [&str; 3] = ["iw-crdt", "Yrs", "Loro"];

#[derive(Default)]
pub struct Rec {
    pub rows: Vec<Row>,
    pub failures: Vec<Failure>,
    /// The library and the workload being measured now.
    pub lib: String,
    pub workload: String,
    pub case: String,
}

impl Rec {
    pub fn at(&mut self, workload: &str, case: &str, lib: &str) {
        self.workload = workload.into();
        self.case = case.into();
        self.lib = lib.into();
    }

    pub fn add(&mut self, metric: &str, kind: Kind, v: f64) {
        let (w, c, l) = (&self.workload, &self.case, &self.lib);
        if let Some(r) = self
            .rows
            .iter_mut()
            .find(|r| &r.workload == w && &r.case == c && r.metric == metric && &r.lib == l)
        {
            r.values.push(v);
        } else {
            self.rows.push(Row {
                workload: w.clone(),
                case: c.clone(),
                metric: metric.into(),
                kind,
                lib: l.clone(),
                values: vec![v],
            });
        }
    }

    /// Milliseconds since `start`.
    pub fn ms(&mut self, metric: &str, start: Instant) {
        self.add(metric, Kind::Ms, start.elapsed().as_secs_f64() * 1e3);
    }

    pub fn bytes(&mut self, metric: &str, n: usize) {
        self.add(metric, Kind::Bytes, n as f64);
    }

    pub fn count(&mut self, metric: &str, n: usize) {
        self.add(metric, Kind::Count, n as f64);
    }

    /// The 50th and 99th percentiles of per-operation times, in microseconds.
    pub fn percentiles(&mut self, metric: &str, mut us: Vec<f64>) {
        us.sort_by(|a, b| a.partial_cmp(b).unwrap());
        let at = |p: f64| us[((us.len() - 1) as f64 * p).round() as usize];
        let (p50, p99) = (at(0.5), at(0.99));
        self.add(&format!("{metric}, p50"), Kind::Us, p50);
        self.add(&format!("{metric}, p99"), Kind::Us, p99);
    }
}

pub fn median(v: &[f64]) -> f64 {
    let mut s = v.to_vec();
    s.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = s.len();
    if n % 2 == 1 {
        s[n / 2]
    } else {
        (s[n / 2 - 1] + s[n / 2]) / 2.0
    }
}

fn min(v: &[f64]) -> f64 {
    v.iter().cloned().fold(f64::INFINITY, f64::min)
}

fn max(v: &[f64]) -> f64 {
    v.iter().cloned().fold(f64::NEG_INFINITY, f64::max)
}

fn num(kind: Kind, x: f64) -> String {
    match kind {
        Kind::Ms => {
            if x >= 1000.0 {
                format!("{:.2} s", x / 1000.0)
            } else if x >= 100.0 {
                format!("{x:.0} ms")
            } else if x >= 10.0 {
                format!("{x:.1} ms")
            } else {
                format!("{x:.2} ms")
            }
        }
        Kind::Us => {
            if x >= 1000.0 {
                format!("{:.1} ms", x / 1000.0)
            } else if x >= 10.0 {
                format!("{x:.0} µs")
            } else {
                format!("{x:.1} µs")
            }
        }
        Kind::Bytes => {
            if x >= 1e6 {
                format!("{:.2} MB", x / 1e6)
            } else if x >= 1e3 {
                format!("{:.1} KB", x / 1e3)
            } else {
                format!("{x:.0} B")
            }
        }
        Kind::Count => format!("{x:.0}"),
    }
}

/// The median, and the range over the runs where it is not one value.
pub fn cell(r: &Row) -> String {
    let m = median(&r.values);
    let (lo, hi) = (min(&r.values), max(&r.values));
    let a = num(r.kind, m);
    if r.values.len() < 2 || num(r.kind, lo) == num(r.kind, hi) {
        a
    } else {
        let (l, h) = (num(r.kind, lo), num(r.kind, hi));
        // "12.1 ms (11.8–12.6)": the unit once.
        let strip = |s: &str| {
            s.rsplit_once(' ')
                .map(|x| x.0.to_string())
                .unwrap_or(s.into())
        };
        let unit = |s: &str| {
            s.rsplit_once(' ')
                .map(|x| x.1.to_string())
                .unwrap_or_default()
        };
        if unit(&l) == unit(&h) {
            format!("{a} ({}–{})", strip(&l), strip(&h))
        } else {
            format!("{a} ({l}–{h})")
        }
    }
}

impl Rec {
    fn row(&self, w: &str, c: &str, m: &str, lib: &str) -> Option<&Row> {
        self.rows
            .iter()
            .find(|r| r.workload == w && r.case == c && r.metric == m && r.lib == lib)
    }

    fn failed(&self, w: &str, c: &str, lib: &str) -> bool {
        self.failures
            .iter()
            .any(|f| f.workload == w && f.case == c && f.lib == lib)
    }

    /// Every table: one per workload and case, a row per measure, a column per library.
    pub fn markdown(&self) -> String {
        let mut out = String::new();
        let mut seen: Vec<(String, String)> = Vec::new();
        for r in &self.rows {
            let k = (r.workload.clone(), r.case.clone());
            if !seen.contains(&k) {
                seen.push(k);
            }
        }
        let mut last_w = String::new();
        for (w, c) in seen {
            if w != last_w {
                let _ = writeln!(out, "\n### {w}\n");
                last_w = w.clone();
            }
            if !c.is_empty() {
                let _ = writeln!(out, "**{c}**\n");
            }
            let _ = writeln!(out, "| | {} |", LIBS.join(" | "));
            let _ = writeln!(out, "|---|{}", "---:|".repeat(LIBS.len()));
            let mut metrics: Vec<&str> = Vec::new();
            for r in self.rows.iter().filter(|r| r.workload == w && r.case == c) {
                if !metrics.contains(&r.metric.as_str()) {
                    metrics.push(&r.metric);
                }
            }
            for m in metrics {
                let cells: Vec<String> = LIBS
                    .iter()
                    .map(|l| match self.row(&w, &c, m, l) {
                        Some(r) => cell(r),
                        None if self.failed(&w, &c, l) => "failed".into(),
                        None => "–".into(),
                    })
                    .collect();
                let _ = writeln!(out, "| {m} | {} |", cells.join(" | "));
            }
            out.push('\n');
        }
        if !self.failures.is_empty() {
            let _ = writeln!(out, "\n### Failures\n");
            for f in &self.failures {
                let _ = writeln!(
                    out,
                    "- {} / {} / {} (run {}): {}",
                    f.workload, f.case, f.lib, f.run, f.message
                );
            }
        }
        out
    }

    /// The key numbers: the measures named, a row each.
    pub fn key_table(&self, keys: &[(&str, &str, &str, &str)]) -> String {
        let mut out = String::new();
        let _ = writeln!(out, "| | {} |", LIBS.join(" | "));
        let _ = writeln!(out, "|---|{}", "---:|".repeat(LIBS.len()));
        for (label, w, c, m) in keys {
            let cells: Vec<String> = LIBS
                .iter()
                .map(|l| match self.row(w, c, m, l) {
                    Some(r) => num(r.kind, median(&r.values)),
                    None if self.failed(w, c, l) => "failed".into(),
                    None => "–".into(),
                })
                .collect();
            let _ = writeln!(out, "| {label} | {} |", cells.join(" | "));
        }
        out
    }

    pub fn json(&self, meta: serde_json::Value) -> serde_json::Value {
        let rows: Vec<serde_json::Value> = self
            .rows
            .iter()
            .map(|r| {
                serde_json::json!({
                    "workload": r.workload, "case": r.case, "metric": r.metric,
                    "unit": r.kind.name(), "library": r.lib, "values": r.values,
                    "median": median(&r.values), "min": min(&r.values), "max": max(&r.values),
                })
            })
            .collect();
        let failures: Vec<serde_json::Value> = self
            .failures
            .iter()
            .map(|f| {
                serde_json::json!({"workload": f.workload, "case": f.case, "library": f.lib,
                    "run": f.run, "message": f.message})
            })
            .collect();
        let mut m = BTreeMap::new();
        m.insert("meta", meta);
        m.insert("results", serde_json::Value::Array(rows));
        m.insert("failures", serde_json::Value::Array(failures));
        serde_json::to_value(m).unwrap()
    }
}
