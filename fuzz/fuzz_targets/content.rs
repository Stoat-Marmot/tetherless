#![no_main]
//! What is inside a message, once decrypted. Any member can put anything there.

use std::sync::LazyLock;

use libfuzzer_sys::fuzz_target;
use tetherless_client::engine::reencode_content;
use tetherless_fuzz::{damage, variant};

/// Text in a channel, with an answer to another message and two mentions.
fn said() -> impl serde::Serialize {
    let label = Some((
        [7u8; 16],
        1_800_000_000u64,
        Some(1_700_000_000u64),
        vec![[6u8; 32]; 2],
        "hello",
    ));
    (
        label,
        [5u8; 16],
        Some([6u8; 32]),
        vec![[7u8; 32]; 2],
        [4u8; 16],
    )
}

static REAL: LazyLock<Vec<Vec<u8>>> = LazyLock::new(|| {
    let real = vec![
        variant(
            0,
            &(
                [7u8; 16],
                1_800_000_000u64,
                Some(1_700_000_000u64),
                vec![[6u8; 32]; 2],
                "hello",
            ),
        ),
        variant(1, &([7u8; 32], "https://relay.example/", 1_800_000_000u64)),
        variant(2, &vec![[7u8; 32]; 3]),
        variant(
            3,
            &(
                [7u8; 16],
                1_800_000_000u64,
                None::<u64>,
                vec![[6u8; 32]; 2],
                "hello",
                vec![[7u8; 32]; 2],
            ),
        ),
        variant(
            4,
            &(
                vec![[7u8; 32]; 3],
                vec![(1u16, [8u8; 32])],
                vec![(2u16, [9u8; 32])],
            ),
        ),
        variant(5, &([7u8; 32], vec![[7u8; 32]; 2])),
        variant(6, &said()),
        variant(7, &(said(), vec![[7u8; 32]; 2])),
    ];
    // Each starts with the version of the format.
    let real: Vec<Vec<u8>> = real.into_iter().map(|c| [vec![1], c].concat()).collect();
    for content in &real {
        assert_eq!(reencode_content(content).as_ref(), Some(content));
    }
    real
});

fuzz_target!(|data: &[u8]| {
    if let Some(content) = reencode_content(&damage(data, &REAL)) {
        assert!(reencode_content(&content).is_some());
    }
});
