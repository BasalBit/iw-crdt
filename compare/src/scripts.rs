//! The generated workloads, made before anything is timed and the same for the three libraries:
//! what is typed, formatted, deleted and undone, and the text (and marks) it must give.

use std::collections::BTreeMap;
use std::ops::Range;

use crate::engines::{MarkValue, Patch, Spans, normalize};

/// splitmix64.
pub struct Rng(u64);

impl Rng {
    pub fn new(seed: u64) -> Rng {
        Rng(seed)
    }
    pub fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        z ^ (z >> 31)
    }
    pub fn below(&mut self, n: usize) -> usize {
        (self.next() % n.max(1) as u64) as usize
    }
    pub fn word(&mut self) -> String {
        let n = 2 + self.below(8);
        (0..n)
            .map(|_| (b'a' + self.below(26) as u8) as char)
            .collect()
    }
}

// ---------------------------------------------------------------------------------------------
// The book

/// A book of `paragraphs` paragraphs of 30 to 102 words each (66 on average: 660,000 words for
/// 10,000 paragraphs), as the words typed one after another, each with the space or the line
/// break after it.
pub fn book(paragraphs: usize) -> Vec<String> {
    let mut rng = Rng::new(0x5eed_b00c);
    let mut out = Vec::new();
    for _ in 0..paragraphs {
        let n = 30 + rng.below(73);
        for i in 0..n {
            let mut w = rng.word();
            w.push(if i + 1 == n { '\n' } else { ' ' });
            out.push(w);
        }
    }
    out
}

/// What is typed at the end of a document, a keystroke at a time.
pub fn keystrokes(n: usize) -> Vec<String> {
    let mut rng = Rng::new(0x4b45_5953);
    let mut out = Vec::new();
    while out.len() < n {
        for c in rng.word().chars() {
            out.push(c.to_string());
        }
        out.push(" ".into());
    }
    out.truncate(n);
    out
}

// ---------------------------------------------------------------------------------------------
// Rich text

pub enum Step {
    Edit(Patch),
    Mark(Range<usize>, &'static str, Option<MarkValue>),
}

pub struct Rich {
    pub steps: Vec<Step>,
    pub spans: Spans,
    pub keystrokes: usize,
    pub marks: usize,
}

/// One writer types `words` words a character at a time, mostly at the end and sometimes at the
/// start of an earlier word, deletes a word now and then, and formats as it goes: bold over a
/// word, italic over three, a link over a word, a comment over eight, bold taken off a word.
/// Every insertion is made where the character before it has no mark (a space or a line break
/// that nothing formats), so what it gets does not depend on how a library expands marks at
/// their edges; that is in the capability table instead.
pub fn rich(words: usize) -> Rich {
    let mut rng = Rng::new(0x7269_6368);
    let mut chars: Vec<u8> = Vec::new();
    let mut marks: Vec<BTreeMap<String, String>> = Vec::new();
    // The words, by their start and length (their separator follows).
    let mut ws: Vec<(usize, usize)> = Vec::new();
    let mut steps = Vec::new();
    let (mut keys, mut nmarks) = (0, 0);
    let plain_before =
        |marks: &Vec<BTreeMap<String, String>>, at: usize| at == 0 || marks[at - 1].is_empty();
    for w in 0..words {
        // Where it goes: at the end, or now and then before an earlier word whose separator before
        // it has no mark.
        let mut at = chars.len();
        let mut slot = ws.len();
        if w > 50 && rng.below(10) == 0 {
            let k = 1 + rng.below(ws.len() - 1);
            if plain_before(&marks, ws[k].0) {
                at = ws[k].0;
                slot = k;
            }
        }
        if !plain_before(&marks, at) {
            at = chars.len();
            slot = ws.len();
            assert!(plain_before(&marks, at));
        }
        let word = rng.word();
        let sep = if rng.below(12) == 0 { '\n' } else { ' ' };
        let mut typed = word.clone();
        typed.push(sep);
        for (i, c) in typed.bytes().enumerate() {
            steps.push(Step::Edit((at + i, 0, (c as char).to_string())));
            chars.insert(at + i, c);
            marks.insert(at + i, BTreeMap::new());
            keys += 1;
        }
        for s in ws.iter_mut().skip(slot) {
            s.0 += typed.len();
        }
        ws.insert(slot, (at, word.len()));
        let n = ws.len();
        let mut mark = |steps: &mut Vec<Step>,
                        marks: &mut Vec<BTreeMap<String, String>>,
                        r: Range<usize>,
                        key: &'static str,
                        v: Option<MarkValue>| {
            for m in &mut marks[r.clone()] {
                match &v {
                    None => {
                        m.remove(key);
                    }
                    Some(MarkValue::Bool(b)) => {
                        m.insert(key.into(), b.to_string());
                    }
                    Some(MarkValue::Str(s)) => {
                        m.insert(key.into(), s.clone());
                    }
                }
            }
            steps.push(Step::Mark(r, key, v));
            nmarks += 1;
        };
        let range = |k: usize, ws: &Vec<(usize, usize)>| ws[k].0..ws[k].0 + ws[k].1;
        let last = slot;
        if w % 7 == 3 {
            mark(
                &mut steps,
                &mut marks,
                range(last, &ws),
                "bold",
                Some(MarkValue::Bool(true)),
            );
        }
        if w % 11 == 5 && last >= 2 {
            let r = ws[last - 2].0..range(last, &ws).end;
            mark(
                &mut steps,
                &mut marks,
                r,
                "italic",
                Some(MarkValue::Bool(true)),
            );
        }
        if w % 23 == 9 {
            let url = MarkValue::Str(format!("https://example.com/{w}"));
            mark(&mut steps, &mut marks, range(last, &ws), "link", Some(url));
        }
        if w % 41 == 17 && last >= 7 {
            let r = ws[last - 7].0..range(last, &ws).end;
            mark(
                &mut steps,
                &mut marks,
                r,
                "comment",
                Some(MarkValue::Str(format!("c{w}"))),
            );
        }
        if w % 13 == 6 && n > 20 {
            let k = rng.below(n);
            mark(
                &mut steps,
                &mut marks,
                range(k, &ws),
                "bold",
                Some(MarkValue::Bool(true)),
            );
        }
        if w % 17 == 8 && n > 20 {
            let k = rng.below(n);
            mark(&mut steps, &mut marks, range(k, &ws), "bold", None);
        }
        // Now and then the last word goes again, with its separator, where that leaves the end
        // after a character without marks.
        if w % 31 == 30 {
            let (s, len) = *ws.last().unwrap();
            if plain_before(&marks, s) && s + len + 1 == chars.len() {
                steps.push(Step::Edit((s, len + 1, String::new())));
                chars.drain(s..);
                marks.drain(s..);
                ws.pop();
            }
        }
    }
    let spans = normalize(
        chars
            .iter()
            .zip(marks)
            .map(|(c, m)| ((*c as char).to_string(), m)),
    );
    Rich {
        steps,
        spans,
        keystrokes: keys,
        marks: nmarks,
    }
}

// ---------------------------------------------------------------------------------------------
// Two replicas apart

pub struct Apart {
    pub base: String,
    pub a: Vec<Patch>,
    pub b: Vec<Patch>,
    pub merged: String,
}

/// A document of `paragraphs` paragraphs; then `edits` edits by each of two replicas that do not
/// see each other's: A in the odd paragraphs, B in the even ones, each a word inserted or
/// deleted inside a paragraph (never at its edges), so that the merged text is the same in every
/// library and is known.
pub fn apart(paragraphs: usize, edits: usize) -> Apart {
    let mut rng = Rng::new(0x6170_6172);
    let base: Vec<Vec<String>> = (0..paragraphs)
        .map(|_| (0..20 + rng.below(40)).map(|_| rng.word()).collect())
        .collect();
    let text = |pars: &Vec<Vec<String>>| -> String {
        let mut s = String::new();
        for p in pars {
            s.push_str(&p.join(" "));
            s.push('\n');
        }
        s
    };
    let run = |odd: bool, rng: &mut Rng| -> (Vec<Patch>, Vec<Vec<String>>) {
        let mut pars = base.clone();
        let mut lens: Vec<usize> = pars.iter().map(|p| p.join(" ").len() + 1).collect();
        let mut out = Vec::new();
        for _ in 0..edits {
            let p = 2 * rng.below(paragraphs / 2) + odd as usize;
            let start: usize = lens[..p].iter().sum();
            let words = &mut pars[p];
            // Word k starts after k words and k spaces.
            let at = |words: &Vec<String>, k: usize| {
                words[..k].iter().map(|w| w.len() + 1).sum::<usize>()
            };
            if words.len() > 4 && rng.below(10) < 3 {
                let k = 1 + rng.below(words.len() - 2);
                let off = at(words, k);
                let len = words[k].len() + 1;
                out.push((start + off, len, String::new()));
                words.remove(k);
                lens[p] -= len;
            } else {
                let k = 1 + rng.below(words.len() - 1);
                let off = at(words, k);
                let w = rng.word();
                out.push((start + off, 0, format!("{w} ")));
                lens[p] += w.len() + 1;
                words.insert(k, w);
            }
        }
        (out, pars)
    };
    let (a, pa) = run(true, &mut rng);
    let (b, pb) = run(false, &mut rng);
    let merged: Vec<Vec<String>> = (0..paragraphs)
        .map(|i| {
            if i % 2 == 1 {
                pa[i].clone()
            } else {
                pb[i].clone()
            }
        })
        .collect();
    Apart {
        base: text(&base),
        a,
        b,
        merged: text(&merged),
    }
}

/// The words A and B type in turn in one paragraph, A's to be undone.
pub fn turns(n: usize) -> (Vec<String>, Vec<String>) {
    let mut rng = Rng::new(0x756e_646f);
    let mut a = Vec::new();
    let mut b = Vec::new();
    for _ in 0..n {
        a.push(format!("{} ", rng.word()));
        b.push(format!("{} ", rng.word().to_uppercase()));
    }
    (a, b)
}
