//! The `session` target: `iw_crdt_fuzz::targets::session` (its documentation says what it does).

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| iw_crdt_fuzz::targets::session::run(data));
