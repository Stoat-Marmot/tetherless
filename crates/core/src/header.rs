//! Signed records of membership changes.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Largest encoded header accepted from the network, including key and signature.
pub const MAX_ENCODED: usize = 64 * 1024;
/// Most changes allowed in one header.
pub const MAX_CHANGES: usize = 256;

const VERSION: u8 = 0;
const MEMBER_DOMAIN: &[u8] = b"tetherless/member-id/0\0";
const HEADER_DOMAIN: &[u8] = b"tetherless/header/0\0";

macro_rules! id_type {
    ($(#[$doc:meta])* $name:ident) => {
        $(#[$doc])*
        #[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize, Deserialize)]
        pub struct $name(pub [u8; 32]);

        impl fmt::Debug for $name {
            fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
                write!(f, concat!(stringify!($name), "("))?;
                self.0[..4].iter().try_for_each(|b| write!(f, "{b:02x}"))?;
                write!(f, ")")
            }
        }
    };
}

id_type!(
    /// The hash of a person's or bot's public identity key.
    MemberId
);
id_type!(
    /// The hash of a header. The first header's ID is the community ID.
    HeaderId
);

impl MemberId {
    pub fn from_public_key(key: &[u8]) -> Self {
        Self(
            Sha256::new_with_prefix(MEMBER_DOMAIN)
                .chain_update(key)
                .finalize()
                .into(),
        )
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub enum Change {
    Add(MemberId),
    Remove(MemberId),
    /// Replaces a member's broken group state. Membership and rank stay the same.
    Readd(MemberId),
    /// Admins in rank order, highest first. The owner is not listed.
    SetAdmins(Vec<MemberId>),
    /// Bots never join the MLS group.
    AddBot(MemberId),
    RemoveBot(MemberId),
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Header {
    version: u8,
    pub parent: Option<HeaderId>,
    pub author: MemberId,
    pub changes: Vec<Change>,
    /// Hash of the MLS commit that carries out the change. For the first header, of the new group.
    pub commit: [u8; 32],
}

impl Header {
    pub fn first(owner: MemberId, commit: [u8; 32]) -> Self {
        Self {
            version: VERSION,
            parent: None,
            author: owner,
            changes: Vec::new(),
            commit,
        }
    }

    pub fn child(
        parent: HeaderId,
        author: MemberId,
        changes: Vec<Change>,
        commit: [u8; 32],
    ) -> Self {
        Self {
            version: VERSION,
            parent: Some(parent),
            author,
            changes,
            commit,
        }
    }

    pub(crate) fn supported(&self) -> bool {
        self.version == VERSION && self.changes.len() <= MAX_CHANGES
    }

    /// The bytes an author signs.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let mut out = HEADER_DOMAIN.to_vec();
        out.extend(postcard::to_allocvec(self).expect("a header always encodes"));
        out
    }

    /// Leaves the signature out, so re-signing cannot change the ID.
    pub fn id(&self) -> HeaderId {
        HeaderId(Sha256::digest(self.signing_bytes()).into())
    }
}

/// Verifies identity signatures. Implemented by the crypto crate.
pub trait SignatureCheck {
    fn verify(&self, public_key: &[u8], message: &[u8], signature: &[u8]) -> bool;
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedHeader {
    pub header: Header,
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

impl SignedHeader {
    pub fn encode(&self) -> Vec<u8> {
        postcard::to_allocvec(self).expect("a header always encodes")
    }

    /// Parses untrusted bytes. Rejects oversized input, trailing data and non-canonical encodings.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        if bytes.len() > MAX_ENCODED {
            return None;
        }
        let (header, rest) = postcard::take_from_bytes::<Self>(bytes).ok()?;
        (rest.is_empty() && header.encode() == bytes).then_some(header)
    }

    pub(crate) fn is_authentic(&self, check: &impl SignatureCheck) -> bool {
        MemberId::from_public_key(&self.public_key) == self.header.author
            && check.verify(
                &self.public_key,
                &self.header.signing_bytes(),
                &self.signature,
            )
    }
}
