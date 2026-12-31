#![no_main]
//! What someone new sends in order to join.

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use tetherless_crypto::{Mls, Newcomer};
use tetherless_fuzz::{Community, damage};

static REAL: LazyLock<(Mls<()>, Vec<Vec<u8>>)> =
    LazyLock::new(|| (Mls::new(()).unwrap(), Community::new().packages));

fuzz_target!(init: LazyLock::force(&REAL), |data: &[u8]| {
    let (mls, real) = &*REAL;
    let _ = Newcomer::parse(mls, &damage(data, real));
});
