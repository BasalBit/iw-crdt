//! The `snapshot` target: `iw_crdt_fuzz::targets::snapshot` (its documentation says what it does).

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| iw_crdt_fuzz::targets::snapshot::run(data));
