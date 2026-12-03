//! The `mutated_session` target: `iw_crdt_fuzz::targets::mutated_session` (its documentation says what it does).

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| iw_crdt_fuzz::targets::mutated_session::run(data));
