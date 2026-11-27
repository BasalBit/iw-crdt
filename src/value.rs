//! What fields, map entries and marks hold; how positions are counted; the
//! expand rules of marks.

use std::collections::BTreeMap;
use std::hash::{Hash, Hasher};
use std::sync::Arc;

/// What a field, a map entry or a mark holds. Flat on purpose: nested data is
/// the user's to serialise (a JSON string), which keeps the decoder free of
/// recursion. For marks, `Null` is "no mark": setting `Null` clears the key.
///
/// Equality compares floats by their bits (`NaN == NaN`, `0.0 != -0.0`):
/// what "the value changed" means for a register.
#[derive(Clone, Debug)]
pub enum Value {
    /// Nothing (a cleared field or mark).
    Null,
    /// A flag.
    Bool(bool),
    /// An integer.
    Int(i64),
    /// A float.
    Float(f64),
    /// A string.
    Str(Arc<str>),
    /// Bytes.
    Bytes(Arc<[u8]>),
}

impl Value {
    /// Whether it is `Null`.
    pub fn is_null(&self) -> bool {
        matches!(self, Value::Null)
    }

    /// The string, if it is one.
    pub fn as_str(&self) -> Option<&str> {
        match self {
            Value::Str(s) => Some(s),
            _ => None,
        }
    }
}

impl PartialEq for Value {
    fn eq(&self, other: &Value) -> bool {
        match (self, other) {
            (Value::Null, Value::Null) => true,
            (Value::Bool(a), Value::Bool(b)) => a == b,
            (Value::Int(a), Value::Int(b)) => a == b,
            (Value::Float(a), Value::Float(b)) => a.to_bits() == b.to_bits(),
            (Value::Str(a), Value::Str(b)) => a == b,
            (Value::Bytes(a), Value::Bytes(b)) => a == b,
            _ => false,
        }
    }
}

impl Eq for Value {}

impl Hash for Value {
    fn hash<H: Hasher>(&self, h: &mut H) {
        match self {
            Value::Null => h.write_u8(0),
            Value::Bool(b) => {
                h.write_u8(1);
                b.hash(h)
            }
            Value::Int(i) => {
                h.write_u8(2);
                i.hash(h)
            }
            Value::Float(f) => {
                h.write_u8(3);
                f.to_bits().hash(h)
            }
            Value::Str(s) => {
                h.write_u8(4);
                s.hash(h)
            }
            Value::Bytes(b) => {
                h.write_u8(5);
                b.hash(h)
            }
        }
    }
}

impl From<&str> for Value {
    fn from(s: &str) -> Value {
        Value::Str(s.into())
    }
}

impl From<String> for Value {
    fn from(s: String) -> Value {
        Value::Str(s.into())
    }
}

impl From<bool> for Value {
    fn from(b: bool) -> Value {
        Value::Bool(b)
    }
}

impl From<i64> for Value {
    fn from(i: i64) -> Value {
        Value::Int(i)
    }
}

impl From<f64> for Value {
    fn from(f: f64) -> Value {
        Value::Float(f)
    }
}

/// How positions are counted. An embedded object is one unit in each.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default)]
pub enum Unit {
    /// UTF-8 bytes (Rust strings).
    #[default]
    Utf8,
    /// UTF-16 code units (JavaScript strings).
    Utf16,
    /// Unicode scalar values (`char`s).
    Char,
}

/// What a mark does with **text** someone who did not see it typed at its
/// edges (Peritext's expand rules). What is inserted strictly inside, text and
/// embedded objects alike, takes it under every rule: between two elements the
/// mark covers, the deleted ones between the first and the last its writer
/// saw counted. A mark never grows over an embedded object at its edge (a block
/// somebody added after a bold one), so nor over the text after it. What
/// someone who saw the mark inserted carries the marks its writer gave it.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Hash)]
pub enum Expand {
    /// Never grows: only text typed strictly inside (between two characters it
    /// covers) takes it. A link, a comment.
    None,
    /// Grows over text typed at its start.
    Before,
    /// Grows over text typed at its end, never at its start. Bold, italic.
    After,
    /// Grows at both ends.
    Both,
}

impl Expand {
    pub(crate) fn code(self) -> u8 {
        match self {
            Expand::None => 0,
            Expand::Before => 1,
            Expand::After => 2,
            Expand::Both => 3,
        }
    }

    pub(crate) fn from_code(c: u8) -> Option<Expand> {
        Some(match c {
            0 => Expand::None,
            1 => Expand::Before,
            2 => Expand::After,
            3 => Expand::Both,
            _ => return None,
        })
    }
}

/// How a mark reaches what someone who did not see it inserted in its range.
/// Written into each mark operation.
#[derive(Clone, Copy, PartialEq, Eq, Debug, Default, Hash)]
pub enum Reach {
    /// Peritext's: whatever was inserted strictly inside takes it, beside an
    /// element deleted for its writer too (the deleted elements between the
    /// first and the last it saw are in its range, and are marked when an undo
    /// brings them back), and embedded objects take and carry it as characters
    /// do.
    #[default]
    Inside,
    /// Only through the text its writer saw: the characters visible to it. What
    /// stands beside a deleted element of the range does not take it, an embedded
    /// object inserted concurrently neither, and a mark set over an embedded
    /// object does not reach through it what is inserted beside it.
    Seen,
}

/// The expand rule of every mark key: an exact key, else the longest
/// matching prefix, else the default; and how marks reach concurrent insertions.
/// Kept by each replica, never in the document: all of it is written into each
/// mark operation when it is made, so replicas configured differently still
/// converge (they only make different operations). Configure the same rules on
/// every replica.
#[derive(Clone, Debug)]
pub struct MarkRules {
    default: Expand,
    exact: BTreeMap<String, Expand>,
    prefixes: Vec<(String, Expand)>,
    reach: Reach,
    stops: String,
}

impl MarkRules {
    /// Rules that give `default` to every key.
    pub fn new(default: Expand) -> MarkRules {
        MarkRules {
            default,
            exact: BTreeMap::new(),
            prefixes: Vec::new(),
            reach: Reach::Inside,
            stops: String::new(),
        }
    }

    /// How every mark reaches concurrent insertions ([`Reach::Inside`] by
    /// default).
    pub fn with_reach(mut self, reach: Reach) -> MarkRules {
        self.reach = reach;
        self
    }

    /// Marks stop at `c` (a line break, for an editor whose lines are formatted
    /// by themselves): a mark set over a `c` covers it and does not reach through
    /// it what someone who did not see the mark inserts beside it.
    pub fn with_stop(mut self, c: char) -> MarkRules {
        if !self.stops.contains(c) {
            self.stops.push(c);
        }
        self
    }

    pub(crate) fn reach(&self) -> Reach {
        self.reach
    }

    pub(crate) fn stops(&self) -> &str {
        &self.stops
    }

    /// The rule of one key.
    pub fn with_key(mut self, key: &str, expand: Expand) -> MarkRules {
        self.exact.insert(key.to_string(), expand);
        self
    }

    /// The rule of every key that starts with `prefix` (the longest matching
    /// prefix wins).
    pub fn with_prefix(mut self, prefix: &str, expand: Expand) -> MarkRules {
        self.prefixes.push((prefix.to_string(), expand));
        self
    }

    /// The rule of `key`.
    pub fn expand_of(&self, key: &str) -> Expand {
        if let Some(e) = self.exact.get(key) {
            return *e;
        }
        self.prefixes
            .iter()
            .filter(|(p, _)| key.starts_with(p.as_str()))
            .max_by_key(|(p, _)| p.len())
            .map(|(_, e)| *e)
            .unwrap_or(self.default)
    }
}

impl Default for MarkRules {
    fn default() -> MarkRules {
        MarkRules::new(Expand::After)
    }
}
