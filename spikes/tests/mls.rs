//! Spike 3: post-quantum MLS groups fork, pick one winner, and recover.

use openmls::{
    group::{JoinBuilder, ProcessedWelcome},
    prelude::{
        tls_codec::{Deserialize as _, Serialize as _},
        *,
    },
};
use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::Provider;

struct Member {
    provider: Provider,
    keys: SignatureKeyPair,
    credential: CredentialWithKey,
    suite: Ciphersuite,
}

impl Member {
    fn new(name: &str, suite: Ciphersuite) -> Self {
        let provider = Provider::default();
        let keys = SignatureKeyPair::new(suite.signature_algorithm()).unwrap();
        keys.store(provider.storage()).unwrap();
        let credential = CredentialWithKey {
            credential: BasicCredential::new(name.into()).into(),
            signature_key: keys.to_public_vec().into(),
        };
        Self {
            provider,
            keys,
            credential,
            suite,
        }
    }

    fn key_package(&self) -> KeyPackage {
        KeyPackage::builder()
            .build(
                self.suite,
                &self.provider,
                &self.keys,
                self.credential.clone(),
            )
            .unwrap()
            .key_package()
            .clone()
    }

    fn join(&self, config: &MlsGroupJoinConfig, welcome: Welcome) -> MlsGroup {
        let processed =
            ProcessedWelcome::new_from_welcome(&self.provider, config, welcome).unwrap();
        JoinBuilder::new(&self.provider, processed)
            .replace_old_group()
            .build()
            .unwrap()
            .into_group(&self.provider)
            .unwrap()
    }

    /// Commits additions and removals, and merges the result locally.
    fn commit(
        &self,
        group: &mut MlsGroup,
        add: Vec<KeyPackage>,
        remove: Vec<LeafNodeIndex>,
    ) -> (MlsMessageOut, Option<Welcome>) {
        let bundle = group
            .commit_builder()
            .propose_removals(remove)
            .propose_adds(add)
            .load_psks(self.provider.storage())
            .unwrap()
            .build(
                self.provider.rand(),
                self.provider.crypto(),
                &self.keys,
                |_| true,
            )
            .unwrap()
            .stage_commit(&self.provider)
            .unwrap();
        group.merge_pending_commit(&self.provider).unwrap();
        let (commit, welcome, _) = bundle.into_contents();
        (commit, welcome)
    }

    fn apply(&self, group: &mut MlsGroup, commit: MlsMessageOut) {
        let msg = over_the_wire(commit);
        match group
            .process_message(&self.provider, msg)
            .unwrap()
            .into_content()
        {
            ProcessedMessageContent::StagedCommitMessage(c) => {
                group.merge_staged_commit(&self.provider, *c).unwrap()
            }
            _ => panic!("expected a commit"),
        }
    }

    fn send(&self, group: &mut MlsGroup, text: &[u8]) -> MlsMessageOut {
        group
            .create_message(&self.provider, &self.keys, text)
            .unwrap()
    }

    fn read(&self, group: &mut MlsGroup, msg: MlsMessageOut) -> Option<Vec<u8>> {
        let msg = over_the_wire(msg);
        match group
            .process_message(&self.provider, msg)
            .ok()?
            .into_content()
        {
            ProcessedMessageContent::ApplicationMessage(m) => Some(m.into_bytes()),
            _ => None,
        }
    }
}

/// Serializes and re-parses a message, as a real peer would.
fn over_the_wire(msg: MlsMessageOut) -> ProtocolMessage {
    let bytes = msg.tls_serialize_detached().unwrap();
    MlsMessageIn::tls_deserialize_exact(bytes)
        .unwrap()
        .try_into_protocol_message()
        .unwrap()
}

/// Placeholder rule. The real one must resist a member grinding for a winning tag.
fn wins(a: &MlsGroup, b: &MlsGroup) -> bool {
    a.confirmation_tag().tls_serialize_detached().unwrap()
        < b.confirmation_tag().tls_serialize_detached().unwrap()
}

fn fork_and_recover(suite: Ciphersuite) {
    let [alice, bob, carol, dave] =
        ["alice", "bob", "carol", "dave"].map(|n| Member::new(n, suite));
    let config = MlsGroupCreateConfig::builder()
        .ciphersuite(suite)
        .use_ratchet_tree_extension(true)
        .build();
    let join = config.join_config();

    let mut a = MlsGroup::new(
        &alice.provider,
        &alice.keys,
        &config,
        alice.credential.clone(),
    )
    .unwrap();
    let (commit, welcome) = alice.commit(
        &mut a,
        vec![bob.key_package(), carol.key_package(), dave.key_package()],
        vec![],
    );
    println!(
        "{suite:?}: 3-member add commit {} bytes",
        commit.tls_serialize_detached().unwrap().len()
    );
    let welcome = welcome.unwrap();
    let mut b = bob.join(join, welcome.clone());
    let mut c = carol.join(join, welcome.clone());
    let mut d = dave.join(join, welcome);

    let hello = alice.send(&mut a, b"hello");
    println!(
        "{suite:?}: 5-byte message {} bytes",
        hello.tls_serialize_detached().unwrap().len()
    );
    assert_eq!(bob.read(&mut b, hello).unwrap(), b"hello");

    // Network split. Alice removes Dave while Bob commits an unrelated key update.
    let dave_leaf = d.own_leaf_index();
    let (alice_commit, _) = alice.commit(&mut a, vec![], vec![dave_leaf]);
    let (bob_commit, _) = bob.commit(&mut b, vec![], vec![]);
    carol.apply(&mut c, alice_commit);
    dave.apply(&mut d, bob_commit);
    assert_eq!(
        a.epoch(),
        b.epoch(),
        "both sides are on the same epoch number"
    );
    assert_ne!(
        a.confirmation_tag(),
        b.confirmation_tag(),
        "but have forked"
    );

    // The split heals. Whichever side wins, Dave must end up removed.
    if wins(&a, &b) {
        let partition = [a.own_leaf_index(), c.own_leaf_index()];
        let (commit, welcome) = readd(&alice, &mut a, &partition, vec![bob.key_package()]);
        carol.apply(&mut c, commit);
        b = bob.join(join, welcome);
    } else {
        let partition = [b.own_leaf_index(), dave_leaf];
        let (commit, welcome) = readd(
            &bob,
            &mut b,
            &partition,
            vec![alice.key_package(), carol.key_package()],
        );
        dave.apply(&mut d, commit);
        a = alice.join(join, welcome.clone());
        c = carol.join(join, welcome);
        // Alice's removal was on the losing side, so it is applied again.
        let (commit, _) = alice.commit(&mut a, vec![], vec![dave_leaf]);
        bob.apply(&mut b, commit.clone());
        carol.apply(&mut c, commit);
    }

    assert_eq!(a.confirmation_tag(), b.confirmation_tag());
    assert_eq!(a.confirmation_tag(), c.confirmation_tag());
    assert_eq!(a.members().count(), 3);

    let secret = alice.send(&mut a, b"after removal");
    assert_eq!(bob.read(&mut b, secret.clone()).unwrap(), b"after removal");
    assert_eq!(
        carol.read(&mut c, secret.clone()).unwrap(),
        b"after removal"
    );
    assert_eq!(
        dave.read(&mut d, secret),
        None,
        "removed member must not read"
    );
}

fn readd(
    m: &Member,
    group: &mut MlsGroup,
    partition: &[LeafNodeIndex],
    key_packages: Vec<KeyPackage>,
) -> (MlsMessageOut, Welcome) {
    let bundle = group
        .recover_fork_by_readding(partition)
        .unwrap()
        .provide_key_packages(key_packages)
        .load_psks(m.provider.storage())
        .unwrap()
        .build(m.provider.rand(), m.provider.crypto(), &m.keys, |_| true)
        .unwrap()
        .stage_commit(&m.provider)
        .unwrap();
    group.merge_pending_commit(&m.provider).unwrap();
    let (commit, welcome, _) = bundle.into_contents();
    (commit, welcome.unwrap())
}

// Tags are random, so repeat enough times to cover both winners.
#[test]
fn xwing_with_ed25519_signatures() {
    for _ in 0..12 {
        fork_and_recover(Ciphersuite::MLS_256_XWING_CHACHA20POLY1305_SHA256_Ed25519);
    }
}

#[test]
fn xwing_with_post_quantum_signatures() {
    for _ in 0..12 {
        fork_and_recover(Ciphersuite::MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44);
    }
}
