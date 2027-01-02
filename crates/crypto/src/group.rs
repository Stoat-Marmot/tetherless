//! The community's MLS group. Every commit is checked against its signed header before use.

use std::{collections::BTreeSet, time::Duration};

use openmls::{
    framing::errors::{MessageDecryptionError, SecretTreeError},
    group::{
        JoinBuilder, LeafNodeLifetimePolicy, MergeCommitError, MlsGroup, MlsGroupCreateConfig,
        MlsGroupJoinConfig, PURE_CIPHERTEXT_WIRE_FORMAT_POLICY, PastEpochDeletion,
        PastEpochDeletionPolicy, ProcessMessageError, ProcessedWelcome, StageCommitError,
        ValidationError, WelcomeError,
    },
    prelude::{
        BasicCredential, Ciphersuite, CredentialWithKey, GroupId, KeyPackage, KeyPackageIn, Member,
        MlsMessageBodyIn, MlsMessageIn, ProcessedMessageContent, Proposal, ProtocolMessage,
        ProtocolVersion, Sender, SenderRatchetConfiguration,
        tls_codec::{Deserialize as _, Serialize as _},
    },
};
use openmls_libcrux_crypto::CryptoProvider;
use openmls_traits::{
    OpenMlsProvider,
    storage::{CURRENT_VERSION, StorageProvider},
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tetherless_core::{Change, Header, HeaderId, MemberId, Roster};

use crate::{Error, Identity};

const SUITE: Ciphersuite = Ciphersuite::MLS_128_MLKEM768X25519_CHACHA20POLY1305_SHA384_MLDSA44;
const PAYLOAD_DOMAIN: &[u8] = b"tetherless/payload/0\0";
const PACKAGE_DOMAIN: &[u8] = b"tetherless/key-package/0\0";
const GROUP_DOMAIN: &[u8] = b"tetherless/group/0\0";
/// How long an epoch's keys are kept after the next one replaces it, so late messages can still
/// be read.
pub const KEEP_EPOCHS: Duration = Duration::from_secs(7 * 24 * 60 * 60);
/// Most missed messages from one person that `decrypt` skips to read a newer one. Each costs a
/// little work, even if the message turns out to be fake.
const MAX_SKIP: u32 = 2_000;
/// The same for `decrypt_far`.
const MAX_FAR_SKIP: u32 = 100_000;
/// Message lengths are rounded up to a multiple of this.
const PADDING: usize = 256;
/// Largest encoded payload accepted from the network.
pub const MAX_PAYLOAD: usize = 4 * 1024 * 1024;

/// Largest joining key accepted from the network. Ours are about 9 KB. They end up in a payload, and
/// nobody accepts one of those that is too large.
pub const MAX_KEY_PACKAGE: usize = 16 * 1024;
/// OpenMLS would refuse joining keys after 84 days, by the PC's own clock. It checks everyone's again
/// whenever someone joins, so one old entry would then keep everyone out. Ours need no end date: an
/// invite is used while both are connected, and a `Rejoin` names the step it is for.
const NEVER_EXPIRE: LeafNodeLifetimePolicy = LeafNodeLifetimePolicy::Skip;

/// Cryptography plus wherever this device keeps its MLS state.
pub struct Mls<S> {
    crypto: CryptoProvider,
    storage: S,
}

impl<S> Mls<S> {
    pub fn new(storage: S) -> Result<Self, Error> {
        let crypto = CryptoProvider::new().map_err(|_| Error::Crypto)?;
        Ok(Self { crypto, storage })
    }
}

impl<S: StorageProvider<CURRENT_VERSION>> OpenMlsProvider for Mls<S> {
    type CryptoProvider = CryptoProvider;
    type RandProvider = CryptoProvider;
    type StorageProvider = S;

    fn storage(&self) -> &S {
        &self.storage
    }

    fn crypto(&self) -> &CryptoProvider {
        &self.crypto
    }

    fn rand(&self) -> &CryptoProvider {
        &self.crypto
    }
}

/// The encrypted half of a membership change. Its hash goes in the signed header.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Payload {
    commit: Vec<u8>,
    welcome: Option<Vec<u8>>,
}

impl Payload {
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_allocvec(self).expect("a payload always encodes")
    }

    pub fn decode(bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_PAYLOAD {
            return Err(Error::BadGroupData);
        }
        match postcard::take_from_bytes(bytes) {
            Ok((payload, [])) => Ok(payload),
            _ => Err(Error::BadGroupData),
        }
    }

    /// Lets the fuzz tests reach the MLS parsers. Everything after them needs the group's keys.
    #[doc(hidden)]
    pub fn parses(&self) -> bool {
        let welcome = self.welcome.as_ref();
        protocol_message(&self.commit).is_ok()
            && welcome.is_none_or(|w| MlsMessageIn::tls_deserialize_exact(w).is_ok())
    }

    pub fn hash(encoded: &[u8]) -> [u8; 32] {
        Sha256::new_with_prefix(PAYLOAD_DOMAIN)
            .chain_update(encoded)
            .finalize()
            .into()
    }
}

/// A key package whose signature and owner have been checked.
#[derive(Clone, Debug)]
pub struct Newcomer {
    pub id: MemberId,
    package: KeyPackage,
}

impl Newcomer {
    pub fn parse<S>(mls: &Mls<S>, bytes: &[u8]) -> Result<Self, Error> {
        if bytes.len() > MAX_KEY_PACKAGE {
            return Err(Error::BadGroupData);
        }
        let package = KeyPackageIn::tls_deserialize_exact(bytes)
            .map_err(|_| Error::BadGroupData)?
            .validate_with_lifetime_policy(&mls.crypto, ProtocolVersion::Mls10, NEVER_EXPIRE)
            .map_err(|_| Error::BadGroupData)?;
        if package.ciphersuite() != SUITE {
            return Err(Error::BadGroupData);
        }
        let (id, _) = named_keys(&package)?;
        Ok(Self { id, package })
    }

    /// Whether both hold the same public key. A group cannot have both, and one must be a copy.
    pub fn clashes_with(&self, other: &Self) -> bool {
        let keys = |n: &Self| {
            let leaf = n.package.leaf_node().encryption_key();
            [
                leaf.tls_serialize_detached(),
                n.package.hpke_init_key().tls_serialize_detached(),
            ]
            .map(|key| key.expect("a key always encodes"))
        };
        let ours = keys(self);
        keys(other).iter().any(|key| ours.contains(key))
    }
}

/// Keys this person needs to be added by someone else. The private half stays in storage.
pub fn key_package<S: StorageProvider<CURRENT_VERSION>>(
    mls: &Mls<S>,
    me: &Identity,
) -> Result<Vec<u8>, Error> {
    let bundle = KeyPackage::builder()
        .build(SUITE, mls, me.signer(), credential(me))
        // Everything it uses is our own, so only storage can fail.
        .map_err(|_| Error::Storage)?;
    bundle
        .key_package()
        .tls_serialize_detached()
        .map_err(|_| Error::Group)
}

fn credential(me: &Identity) -> CredentialWithKey {
    CredentialWithKey {
        credential: BasicCredential::new(me.id().0.to_vec()).into(),
        signature_key: me.public_key().into(),
    }
}

/// A leaf may only claim the member ID that its signature key hashes to.
fn owner(claimed: &[u8], key: &[u8]) -> Result<MemberId, Error> {
    let id = MemberId::from_public_key(key);
    if claimed == id.0 {
        Ok(id)
    } else {
        Err(Error::BadGroupData)
    }
}

fn unreadable<E>(error: &ProcessMessageError<E>) -> Error {
    match error {
        ProcessMessageError::ValidationError(ValidationError::UnableToDecrypt(
            MessageDecryptionError::SecretTreeError(e),
        )) if *e == SecretTreeError::SecretReuseError => Error::KeyAlreadyUsed,
        ProcessMessageError::ValidationError(ValidationError::UnableToDecrypt(
            MessageDecryptionError::SecretTreeError(e),
        )) if *e == SecretTreeError::TooDistantInTheFuture => Error::TooFarAhead,
        ProcessMessageError::StorageError(_) => Error::Storage,
        // OpenMLS says this when it could not read our keys. Bad data cannot cause it, since we
        // never send update proposals.
        ProcessMessageError::InvalidCommit(StageCommitError::MissingDecryptionKey) => {
            Error::Storage
        }
        _ => Error::BadGroupData,
    }
}

fn cannot_join<E>(error: &WelcomeError<E>) -> Error {
    match error {
        WelcomeError::StorageError(_) => Error::Storage,
        _ => Error::BadGroupData,
    }
}

fn member_id(member: &Member) -> Result<MemberId, Error> {
    owner(
        member.credential.serialized_content(),
        &member.signature_key,
    )
}

fn create_config(skip: u32) -> MlsGroupCreateConfig {
    // Messages can be carried by different people, so they may arrive far out of order.
    let ratchets = SenderRatchetConfiguration::new(256, skip);
    MlsGroupCreateConfig::builder()
        .ciphersuite(SUITE)
        .wire_format_policy(PURE_CIPHERTEXT_WIRE_FORMAT_POLICY)
        .padding_size(PADDING)
        .set_past_epoch_deletion_policy(PastEpochDeletionPolicy::KeepAll)
        .sender_ratchet_configuration(ratchets)
        .use_ratchet_tree_extension(true)
        .build()
}

pub struct Group(MlsGroup);

impl Group {
    /// Starts a group with one member. Also returns the hash for the community's first header.
    pub fn create<S: StorageProvider<CURRENT_VERSION>>(
        mls: &Mls<S>,
        me: &Identity,
    ) -> Result<(Self, [u8; 32]), Error> {
        let group = MlsGroup::new(mls, me.signer(), &create_config(MAX_SKIP), credential(me))
            .map_err(|_| Error::Group)?;
        let hash = hash_group_id(group.group_id());
        Ok((Self(group), hash))
    }

    pub fn load<S: StorageProvider<CURRENT_VERSION>>(
        mls: &Mls<S>,
        id: &[u8],
    ) -> Result<Option<Self>, Error> {
        MlsGroup::load(&mls.storage, &GroupId::from_slice(id))
            .map(|g| g.map(Self))
            .map_err(|_| Error::Storage)
    }

    /// Identifies this group in storage.
    pub fn id(&self) -> &[u8] {
        self.0.group_id().as_slice()
    }

    pub fn members(&self) -> Result<BTreeSet<MemberId>, Error> {
        self.0.members().map(|m| member_id(&m)).collect()
    }

    /// Carries out changes that `parent`'s roster already allows, and moves to the new epoch. `members`
    /// is who the log says is left afterwards.
    ///
    /// After an error, reload the group from storage and discard the transaction.
    pub fn commit<S: StorageProvider<CURRENT_VERSION>>(
        &mut self,
        mls: &Mls<S>,
        me: &Identity,
        parent: HeaderId,
        changes: &[Change],
        newcomers: &[Newcomer],
        members: &BTreeSet<MemberId>,
    ) -> Result<Payload, Error> {
        let (adds, removes) = expected(changes);
        // Whoever is removed must have the keys, and whoever is added must not.
        let now = self.members()?;
        if !removes.is_subset(&now)
            || adds
                .iter()
                .any(|id| now.contains(id) && !removes.contains(id))
        {
            return Err(Error::WrongMembers);
        }
        let mut packages = Vec::new();
        for id in &adds {
            let found = newcomers
                .iter()
                .find(|n| n.id == *id)
                .ok_or(Error::BadGroupData)?;
            packages.push(found.package.clone());
        }
        let named = packages.iter().map(named_keys).collect::<Result<_, _>>()?;
        if !are_requested(changes, &named) {
            return Err(Error::BadGroupData);
        }
        let mut leaves = Vec::new();
        for member in self.0.members() {
            if removes.contains(&member_id(&member)?) {
                leaves.push(member.index);
            }
        }
        if leaves.len() != removes.len() {
            return Err(Error::BadGroupData);
        }

        let bundle = self
            .0
            .commit_builder()
            // Always renew our own keys, even when only adding people, so stolen ones stop working.
            .force_self_update(true)
            .with_aad(parent.0.to_vec())
            .propose_removals(leaves)
            .propose_adds(packages)
            .leaf_node_lifetime_policy(NEVER_EXPIRE)
            .load_psks(&mls.storage)
            .map_err(|_| Error::Group)?
            .build(&mls.crypto, &mls.crypto, me.signer(), |_| true)
            .map_err(|_| Error::Group)?
            .stage_commit(mls)
            .map_err(|_| Error::Group)?;
        let (commit, welcome, _) = bundle.into_messages();
        let bytes = |m: openmls::prelude::MlsMessageOut| {
            m.tls_serialize_detached().map_err(|_| Error::Group)
        };
        let payload = Payload {
            commit: bytes(commit)?,
            welcome: welcome.map(bytes).transpose()?,
        };
        // Nobody else would accept it, and we would be on a step of our own.
        if payload.encode().len() > MAX_PAYLOAD {
            return Err(Error::BadGroupData);
        }
        self.0.merge_pending_commit(mls).map_err(|_| Error::Group)?;
        if self.members()? != *members {
            return Err(Error::WrongMembers);
        }
        self.has_no_copied_keys()?;
        Ok(payload)
    }

    /// Applies someone else's commit, only if it does exactly what its header says. `roster` is who
    /// is left afterwards.
    ///
    /// After an error, reload the group from storage and discard the transaction.
    pub fn apply<S: StorageProvider<CURRENT_VERSION>>(
        &mut self,
        mls: &Mls<S>,
        header: &Header,
        payload: &Payload,
        roster: &Roster,
    ) -> Result<(), Error> {
        let message = protocol_message(&payload.commit)?;
        let processed = self
            .0
            .process_message_with_lifetime_policy(mls, message, NEVER_EXPIRE)
            .map_err(|e| unreadable(&e))?;
        let parent = header.parent.ok_or(Error::BadGroupData)?;
        if processed.aad() != parent.0 || self.sender(processed.sender())? != header.author {
            return Err(Error::BadGroupData);
        }
        let ProcessedMessageContent::StagedCommitMessage(staged) = processed.into_content() else {
            return Err(Error::BadGroupData);
        };

        let (mut added, mut removed, mut keys) = (Vec::new(), Vec::new(), BTreeSet::new());
        for queued in staged.queued_proposals() {
            match queued.proposal() {
                Proposal::Add(add) => {
                    let named = named_keys(add.key_package())?;
                    added.push(named.0);
                    keys.insert(named);
                }
                Proposal::Remove(remove) => {
                    let gone = self
                        .0
                        .member_at(remove.removed())
                        .ok_or(Error::BadGroupData)?;
                    removed.push(member_id(&gone)?);
                }
                _ => return Err(Error::BadGroupData),
            }
        }
        let (adds, removes) = expected(&header.changes);
        let same = |found: Vec<MemberId>, wanted: BTreeSet<MemberId>| {
            found.len() == wanted.len() && found.into_iter().collect::<BTreeSet<_>>() == wanted
        };
        // The author's own keys are renewed in each commit, but their identity must not change.
        let path = staged.update_path_leaf_node().ok_or(Error::BadGroupData)?;
        let author = owner(
            path.credential().serialized_content(),
            path.signature_key().as_slice(),
        )?;
        let fits = same(added, adds) && same(removed, removes);
        if author != header.author || !fits || !are_requested(&header.changes, &keys) {
            return Err(Error::BadGroupData);
        }
        self.0
            .merge_staged_commit(mls, *staged)
            .map_err(|e| match e {
                MergeCommitError::StorageError(_) => Error::Storage,
                _ => Error::Group,
            })?;
        if self.members()? != *roster.members() {
            return Err(Error::BadGroupData);
        }
        self.has_no_copied_keys()
    }

    /// OpenMLS lets someone be added with a key copied from inside the key tree, but then nobody
    /// can join, because newcomers refuse a tree that has one key twice.
    fn has_no_copied_keys(&self) -> Result<(), Error> {
        let tree = self.0.export_ratchet_tree();
        let mut seen = BTreeSet::new();
        let mut size = 0;
        for leaf in tree.leaves() {
            let key = leaf.encryption_key().tls_serialize_detached();
            let key = key.map_err(|_| Error::Group)?;
            size = key.len();
            if !seen.insert(key) {
                return Err(Error::BadGroupData);
            }
        }
        for parent in tree.parents() {
            // OpenMLS does not hand out this key, but it comes first when written out.
            let mut key = parent.tls_serialize_detached().map_err(|_| Error::Group)?;
            key.truncate(size);
            if !seen.insert(key) {
                return Err(Error::BadGroupData);
            }
        }
        Ok(())
    }

    /// Joins from the welcome in a payload. `first` and `roster` come from the checked log.
    pub fn join<S: StorageProvider<CURRENT_VERSION>>(
        mls: &Mls<S>,
        payload: &Payload,
        first: &Header,
        roster: &Roster,
    ) -> Result<Self, Error> {
        let bytes = payload.welcome.as_ref().ok_or(Error::BadGroupData)?;
        let message =
            MlsMessageIn::tls_deserialize_exact(bytes).map_err(|_| Error::BadGroupData)?;
        let MlsMessageBodyIn::Welcome(welcome) = message.extract() else {
            return Err(Error::BadGroupData);
        };
        let create = create_config(MAX_SKIP);
        let config: &MlsGroupJoinConfig = create.join_config();
        let processed = ProcessedWelcome::new_from_welcome(mls, config, welcome)
            .map_err(|e| cannot_join(&e))?;
        let group = JoinBuilder::new(mls, processed)
            .replace_old_group()
            .skip_lifetime_validation()
            .build()
            .map_err(|e| cannot_join(&e))?
            .into_group(mls)
            .map_err(|e| cannot_join(&e))?;
        let group = Self(group);
        let expected_group = hash_group_id(group.0.group_id()) == first.commit;
        if !expected_group
            || group.0.ciphersuite() != SUITE
            || group.members()? != *roster.members()
        {
            return Err(Error::BadGroupData);
        }
        Ok(group)
    }

    pub fn encrypt<S: StorageProvider<CURRENT_VERSION>>(
        &mut self,
        mls: &Mls<S>,
        me: &Identity,
        step: HeaderId,
        text: &[u8],
    ) -> Result<Vec<u8>, Error> {
        self.0.set_aad(step.0.to_vec());
        self.0
            .create_message(mls, me.signer(), text)
            // OpenMLS hides storage failures here, and nothing else should fail.
            .map_err(|_| Error::Storage)?
            .tls_serialize_detached()
            .map_err(|_| Error::Group)
    }

    /// Like `decrypt`, but looks much further ahead. A fake message can make this take about a
    /// second, so do it rarely.
    pub fn decrypt_far<S: StorageProvider<CURRENT_VERSION>>(
        &mut self,
        mls: &Mls<S>,
        step: HeaderId,
        roster: &Roster,
        body: &[u8],
    ) -> Result<(MemberId, Vec<u8>), Error> {
        self.set_skip(mls, MAX_FAR_SKIP)?;
        let opened = self.decrypt(mls, step, roster, body)?;
        self.set_skip(mls, MAX_SKIP)?;
        Ok(opened)
    }

    fn set_skip<S: StorageProvider<CURRENT_VERSION>>(
        &mut self,
        mls: &Mls<S>,
        skip: u32,
    ) -> Result<(), Error> {
        self.0
            .set_configuration(&mls.storage, create_config(skip).join_config())
            .map_err(|_| Error::Storage)
    }

    /// Returns the proven author and the text.
    ///
    /// After an error, reload the group from storage and discard the transaction.
    pub fn decrypt<S: StorageProvider<CURRENT_VERSION>>(
        &mut self,
        mls: &Mls<S>,
        step: HeaderId,
        roster: &Roster,
        body: &[u8],
    ) -> Result<(MemberId, Vec<u8>), Error> {
        let message = protocol_message(body)?;
        let processed = self
            .0
            .process_message(mls, message)
            .map_err(|e| unreadable(&e))?;
        // The credential comes from the epoch the message was sent in, so its author may have
        // left since. Leaves are checked on entry, so this ID was already tied to their key.
        let author: [u8; 32] = processed
            .credential()
            .serialized_content()
            .try_into()
            .map_err(|_| Error::BadGroupData)?;
        let author = MemberId(author);
        if processed.aad() != step.0 || !roster.members().contains(&author) {
            return Err(Error::BadGroupData);
        }
        match processed.into_content() {
            ProcessedMessageContent::ApplicationMessage(m) => Ok((author, m.into_bytes())),
            _ => Err(Error::BadGroupData),
        }
    }

    /// Deletes the keys of all but the latest `keep` past epochs. OpenMLS can also go by age, but
    /// it counts from when an epoch began, so in a quiet group it would delete them at once.
    pub fn keep_past_epochs<S: StorageProvider<CURRENT_VERSION>>(
        &mut self,
        mls: &Mls<S>,
        keep: usize,
    ) -> Result<(), Error> {
        // Every epoch has a timestamp, so this deletes only by number.
        let rule = PastEpochDeletion::delete_all_without_timestamps().max_past_epochs(keep);
        self.0
            .delete_past_epoch_secrets(mls, rule)
            .map_err(|_| Error::Storage)
    }

    fn sender(&self, sender: &Sender) -> Result<MemberId, Error> {
        let Sender::Member(leaf) = sender else {
            return Err(Error::BadGroupData);
        };
        member_id(&self.0.member_at(*leaf).ok_or(Error::BadGroupData)?)
    }
}

/// Whom joining keys are for, and their hash.
fn named_keys(package: &KeyPackage) -> Result<(MemberId, [u8; 32]), Error> {
    let leaf = package.leaf_node();
    let id = owner(
        leaf.credential().serialized_content(),
        leaf.signature_key().as_slice(),
    )?;
    let bytes = package.tls_serialize_detached().map_err(|_| Error::Group)?;
    Ok((id, package_hash(&bytes)))
}

pub(crate) fn package_hash(encoded: &[u8]) -> [u8; 32] {
    Sha256::new_with_prefix(PACKAGE_DOMAIN)
        .chain_update(encoded)
        .finalize()
        .into()
}

/// Whether everyone who is added back gets the joining keys that they asked with.
fn are_requested(changes: &[Change], keys: &BTreeSet<(MemberId, [u8; 32])>) -> bool {
    let asked = changes.iter().filter(|c| c.added_back().is_some());
    let mut asked = asked.filter_map(Change::request);
    asked.all(|(request, _)| keys.contains(&(request.member(), request.keys)))
}

/// Who a set of changes adds to and removes from the MLS group. Adding someone back does both.
fn expected(changes: &[Change]) -> (BTreeSet<MemberId>, BTreeSet<MemberId>) {
    let (mut adds, mut removes) = (BTreeSet::new(), BTreeSet::new());
    for change in changes {
        match change {
            Change::Add(id) => drop(adds.insert(*id)),
            Change::Remove(_) | Change::Depart(_) => removes.extend(change.taken_out()),
            Change::Readd(_) | Change::AddBack(_) | Change::Move(..) => {
                adds.extend(change.added_back());
                removes.extend(change.added_back());
            }
            Change::SetAdmins(_)
            | Change::AddBot(_)
            | Change::RemoveBot(_)
            | Change::SetChannel(_)
            | Change::DeleteChannel(_)
            | Change::Forgive(..) => {}
        }
    }
    (adds, removes)
}

fn hash_group_id(id: &GroupId) -> [u8; 32] {
    Sha256::new_with_prefix(GROUP_DOMAIN)
        .chain_update(id.as_slice())
        .finalize()
        .into()
}

fn protocol_message(bytes: &[u8]) -> Result<ProtocolMessage, Error> {
    MlsMessageIn::tls_deserialize_exact(bytes)
        .map_err(|_| Error::BadGroupData)?
        .try_into_protocol_message()
        .map_err(|_| Error::BadGroupData)
}
