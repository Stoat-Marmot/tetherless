#![no_main]
//! The encrypted half of a step.

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use tetherless_crypto::Payload;
use tetherless_fuzz::{Community, damage};

static REAL: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let real = Community::new().payloads;
    for payload in &real {
        assert!(Payload::decode(payload).unwrap().parses());
    }
    real
});

fuzz_target!(init: LazyLock::force(&REAL), |data: &[u8]| {
    if let Ok(payload) = Payload::decode(&damage(data, &REAL)) {
        let _ = payload.parses();
        assert_eq!(Payload::decode(&payload.encode()).unwrap(), payload);
    }
});
