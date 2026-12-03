//! The `small_decoders` target: `iw_crdt_fuzz::targets::small_decoders` (its documentation says what it does).

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| iw_crdt_fuzz::targets::small_decoders::run(data));
