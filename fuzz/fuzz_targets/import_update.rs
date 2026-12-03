//! The `import_update` target: `iw_crdt_fuzz::targets::import_update` (its documentation says what it does).

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| iw_crdt_fuzz::targets::import_update::run(data));
