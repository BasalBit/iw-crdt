//! The workloads, each generic over the library. Everything a workload times is between an
//! `Instant::now()` and the `Rec` call that takes it; everything it checks is checked after.

use std::time::Instant;

use crate::alloc;
use crate::engines::{Engine, Patch};
use crate::report::Rec;
use crate::scripts::{self, Step};
use crate::traces::{Concurrent, Sequential};

/// Panics with a short account of where two texts differ.
pub fn same_text(lib: &str, what: &str, got: &str, want: &str) {
    if got == want {
        return;
    }
    let at = got
        .bytes()
        .zip(want.bytes())
        .position(|(a, b)| a != b)
        .unwrap_or(got.len().min(want.len()));
    let near = |s: &str| {
        let a = at.saturating_sub(20);
        let b = (at + 20).min(s.len());
        format!("{:?}", &s[a.min(s.len())..b])
    };
    panic!(
        "{lib}: {what}: the text differs at byte {at} (length {} against {}): {} where {} was expected",
        got.len(),
        want.len(),
        near(got),
        near(want)
    );
}

fn held_since(before: usize) -> usize {
    alloc::held().saturating_sub(before)
}

/// A sequential trace: applied a transaction per edit and all at once; its snapshot, its load;
/// all its updates exported and imported into a new replica.
pub fn sequential<E: Engine>(t: &Sequential, r: &mut Rec) {
    let m0 = alloc::held();
    let s = Instant::now();
    let mut d = E::new(1);
    for txn in &t.txns {
        d.edit(txn);
    }
    r.ms("apply, a transaction per edit", s);
    r.bytes("memory held after the edits", held_since(m0));
    same_text(E::NAME, "after the edits", &d.text(), &t.end);

    let s = Instant::now();
    let mut b = E::new(2);
    b.edit_all(&t.txns);
    r.ms("apply, all in one transaction", s);
    same_text(
        E::NAME,
        "after the edits in one transaction",
        &b.text(),
        &t.end,
    );
    drop(b);

    snapshot_and_updates(&d, &t.end, r);
}

fn snapshot_and_updates<E: Engine>(d: &E, end: &str, r: &mut Rec) {
    let s = Instant::now();
    let snap = d.snapshot();
    r.ms("snapshot: encode", s);
    r.bytes("snapshot: size", snap.len());
    if let Some((name, other)) = d.snapshot_other() {
        r.bytes(
            &format!("snapshot: size in Yrs's {name} encoding"),
            other.len(),
        );
    }

    let m1 = alloc::held();
    let s = Instant::now();
    let l = E::load(3, &snap);
    let text = l.text();
    r.ms("snapshot: load, to the text", s);
    same_text(E::NAME, "after a load", &text, end);
    drop(text);
    r.bytes("memory held after a load", held_since(m1));
    drop(l);

    let s = Instant::now();
    let all = d.export_all();
    r.ms("updates: export all", s);
    r.bytes("updates: size", all.len());
    let s = Instant::now();
    let mut n = E::new(4);
    n.import(&all);
    let text = n.text();
    r.ms("updates: import into a new replica, to the text", s);
    same_text(E::NAME, "after an import of all updates", &text, end);
}

/// A concurrent trace: each agent a replica that makes its edits and gets the others' as the
/// trace's parents say (each edit's update as the library makes it for sending); then a new
/// replica that takes every update in the trace's order.
pub fn concurrent<E: Engine>(
    t: &Concurrent,
    plan: &(Vec<Vec<usize>>, Vec<Vec<usize>>),
    r: &mut Rec,
) {
    let (before, last) = plan;
    let s = Instant::now();
    let mut reps: Vec<E> = (0..t.agents).map(|a| E::new(a as u64 + 1)).collect();
    let mut ups: Vec<Vec<u8>> = vec![Vec::new(); t.txns.len()];
    for (i, txn) in t.txns.iter().enumerate() {
        let a = txn.agent;
        for &j in &before[i] {
            if !ups[j].is_empty() {
                reps[a].import(&ups[j]);
            }
        }
        if !txn.patches.is_empty() {
            ups[i] = reps[a].edit_update(&txn.patches);
        }
    }
    r.ms(
        "replay: each agent's edits, the others' updates as the trace says",
        s,
    );
    r.bytes(
        "updates sent, together",
        ups.iter().map(|u| u.len()).sum::<usize>(),
    );
    for (a, rep) in reps.iter_mut().enumerate() {
        for &j in &last[a] {
            if !ups[j].is_empty() {
                rep.import(&ups[j]);
            }
        }
        same_text(
            E::NAME,
            &format!("agent {a} at the end"),
            &rep.text(),
            &t.end,
        );
    }
    drop(reps);

    let m0 = alloc::held();
    let s = Instant::now();
    let mut m = E::new(100);
    for u in &ups {
        if !u.is_empty() {
            m.import(u);
        }
    }
    let text = m.text();
    r.ms("merge: a new replica takes every update, one by one", s);
    same_text(E::NAME, "a new replica after every update", &text, &t.end);
    drop(text);
    r.bytes("memory held after the merge", held_since(m0));
    snapshot_and_updates(&m, &t.end, r);
}

/// Keystrokes typed at the end of a large document by one replica, each sent and taken by
/// another, one by one.
fn keystrokes<E: Engine>(snap: &[u8], end: &str, n: usize, r: &mut Rec) {
    let mut a = E::load(10, snap);
    let mut b = E::load(11, snap);
    let keys = scripts::keystrokes(n);
    let (mut local, mut remote) = (Vec::with_capacity(n), Vec::with_capacity(n));
    for k in &keys {
        let at = b.len();
        let p: Patch = (at, 0, k.clone());
        let s = Instant::now();
        let u = b.edit_update(std::slice::from_ref(&p));
        local.push(s.elapsed().as_secs_f64() * 1e6);
        let s = Instant::now();
        a.import(&u);
        remote.push(s.elapsed().as_secs_f64() * 1e6);
    }
    r.percentiles("a keystroke at the end and its update", local);
    r.percentiles("another's keystroke taken", remote);
    let want = format!("{end}{}", keys.concat());
    same_text(E::NAME, "typing replica", &b.text(), &want);
    same_text(E::NAME, "receiving replica", &a.text(), &want);
}

/// Keystrokes at the end of a trace's document, with its whole history.
pub fn keystrokes_after_trace<E: Engine>(t: &Sequential, n: usize, r: &mut Rec) {
    let mut d = E::new(1);
    for txn in &t.txns {
        d.edit(txn);
    }
    let snap = d.snapshot();
    drop(d);
    keystrokes::<E>(&snap, &t.end, n, r);
}

/// The book: typed a word a transaction, its snapshot and load, the memory it holds, keystrokes
/// at its end.
pub fn book<E: Engine>(words: &[String], keys: usize, r: &mut Rec) {
    let end: String = words.concat();
    let m0 = alloc::held();
    let s = Instant::now();
    let mut d = E::new(1);
    for w in words {
        let at = d.len();
        d.edit(&[(at, 0, w.clone())]);
    }
    r.ms("type it, a word a transaction", s);
    r.bytes("memory held by the replica that typed it", held_since(m0));
    same_text(E::NAME, "the book", &d.text(), &end);
    let s = Instant::now();
    let snap = d.snapshot();
    r.ms("snapshot: encode", s);
    r.bytes("snapshot: size", snap.len());
    drop(d);
    let m1 = alloc::held();
    let s = Instant::now();
    let l = E::load(3, &snap);
    let text = l.text();
    r.ms("snapshot: load, to the text", s);
    same_text(E::NAME, "the book loaded", &text, &end);
    drop(text);
    r.bytes("memory held after a load", held_since(m1));
    drop(l);
    keystrokes::<E>(&snap, &end, keys, r);
}

/// Typing with marks, then a read of the formatted text, on the replica that wrote it, on one
/// that took its updates and on one loaded from its snapshot.
pub fn rich<E: Engine>(script: &scripts::Rich, r: &mut Rec) {
    let s = Instant::now();
    let mut d = E::new(1);
    for step in &script.steps {
        match step {
            Step::Edit(p) => d.edit(std::slice::from_ref(p)),
            Step::Mark(range, key, v) => d.mark(range.clone(), key, v.as_ref()),
        }
    }
    r.ms(
        &format!(
            "type {} keystrokes and set {} marks, a transaction each",
            script.keystrokes, script.marks
        ),
        s,
    );
    let s = Instant::now();
    let spans = d.spans();
    r.ms("read the formatted text", s);
    r.count("runs of one formatting", spans.len());
    if spans != script.spans {
        let at = spans
            .iter()
            .zip(&script.spans)
            .position(|(a, b)| a != b)
            .unwrap_or(spans.len().min(script.spans.len()));
        panic!(
            "{}: the formatted text differs at run {at} of {} (expected {}): {:?} where {:?} was expected",
            E::NAME,
            spans.len(),
            script.spans.len(),
            spans.get(at),
            script.spans.get(at)
        );
    }
    let snap = d.snapshot();
    r.bytes("snapshot: size", snap.len());
    let s = Instant::now();
    let l = E::load(2, &snap);
    let sp = l.spans();
    r.ms("snapshot: load, to the formatted text", s);
    assert!(sp == script.spans, "{}: loaded formatting differs", E::NAME);
    let all = d.export_all();
    r.bytes("updates: size", all.len());
    let s = Instant::now();
    let mut n = E::new(3);
    n.import(&all);
    let sp = n.spans();
    r.ms(
        "updates: import into a new replica, to the formatted text",
        s,
    );
    assert!(
        sp == script.spans,
        "{}: imported formatting differs",
        E::NAME
    );
}

/// Two replicas of one document, each making thousands of edits without the other's, then each
/// taking the other's.
pub fn apart<E: Engine>(sc: &scripts::Apart, r: &mut Rec) {
    let mut a = E::new(1);
    a.edit(&[(0, 0, sc.base.clone())]);
    let mut b = E::load(2, &a.snapshot());
    let (va, vb) = (a.version(), b.version());
    let s = Instant::now();
    for p in &sc.a {
        a.edit(std::slice::from_ref(p));
    }
    r.ms(
        &format!("{} edits on replica A, a transaction each", sc.a.len()),
        s,
    );
    for p in &sc.b {
        b.edit(std::slice::from_ref(p));
    }
    let s = Instant::now();
    let ua = a.export_since(&va);
    r.ms("A's edits exported", s);
    let ub = b.export_since(&vb);
    r.bytes("A's edits: update size", ua.len());
    let s = Instant::now();
    a.import(&ub);
    let ta = a.text();
    r.ms("merge: A takes B's edits, to the text", s);
    let s = Instant::now();
    b.import(&ua);
    let tb = b.text();
    r.ms("merge: B takes A's edits, to the text", s);
    same_text(E::NAME, "A after the merge", &ta, &sc.merged);
    same_text(E::NAME, "B after the merge", &tb, &sc.merged);
}

/// A types words a keystroke at a time, B a word after each of A's, each seeing the other's
/// before going on; then A undoes every word of its own, one step a word, and redoes them.
pub fn undo<E: Engine>(n: usize, r: &mut Rec) {
    let (wa, wb) = scripts::turns(n);
    let mut a = E::new(1);
    a.start_undo(n + 10);
    let mut b = E::new(2);
    for (x, y) in wa.iter().zip(&wb) {
        a.begin_step();
        for c in x.chars() {
            let at = a.len();
            a.edit(&[(at, 0, c.to_string())]);
        }
        a.end_step();
        b.import(&a.export_since(&b.version()));
        for c in y.chars() {
            let at = b.len();
            b.edit(&[(at, 0, c.to_string())]);
        }
        a.import(&b.export_since(&a.version()));
    }
    let full: String = wa.iter().zip(&wb).map(|(x, y)| format!("{x}{y}")).collect();
    same_text(E::NAME, "before the undos", &a.text(), &full);
    let mut times = Vec::with_capacity(n);
    let s = Instant::now();
    for _ in 0..n {
        let t = Instant::now();
        let did = a.undo();
        times.push(t.elapsed().as_secs_f64() * 1e6);
        assert!(did, "{}: an undo did nothing", E::NAME);
    }
    r.ms(&format!("undo {n} steps, one after another"), s);
    r.percentiles("an undo", times);
    let only_b: String = wb.concat();
    same_text(E::NAME, "A after its undos", &a.text(), &only_b);
    b.import(&a.export_since(&b.version()));
    same_text(E::NAME, "B after A's undos", &b.text(), &only_b);
    let mut times = Vec::with_capacity(n);
    let s = Instant::now();
    for _ in 0..n {
        let t = Instant::now();
        let did = a.redo();
        times.push(t.elapsed().as_secs_f64() * 1e6);
        assert!(did, "{}: a redo did nothing", E::NAME);
    }
    r.ms(&format!("redo {n} steps, one after another"), s);
    r.percentiles("a redo", times);
    same_text(E::NAME, "A after its redos", &a.text(), &full);
    b.import(&a.export_since(&b.version()));
    same_text(E::NAME, "B after A's redos", &b.text(), &full);
}
