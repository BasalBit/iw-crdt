//! The `import_batch` target: `iw_crdt_fuzz::targets::import_batch` (its documentation says what it does).

#![no_main]

libfuzzer_sys::fuzz_target!(|data: &[u8]| iw_crdt_fuzz::targets::import_batch::run(data));
