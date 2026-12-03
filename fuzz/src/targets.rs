//! The bodies of the fuzz targets, one module each: `fuzz_targets/<name>.rs` hands libFuzzer's
//! input to `<name>::run`, and `examples/replay.rs` runs the same on files, without libFuzzer.

pub mod import_batch;
pub mod import_update;
pub mod mutated_session;
pub mod session;
pub mod small_decoders;
pub mod snapshot;

/// A target's body.
pub type Target = fn(&[u8]);

/// The targets by name.
pub const ALL: [(&str, Target); 6] = [
    ("import_update", import_update::run),
    ("import_batch", import_batch::run),
    ("snapshot", snapshot::run),
    ("small_decoders", small_decoders::run),
    ("session", session::run),
    ("mutated_session", mutated_session::run),
];
