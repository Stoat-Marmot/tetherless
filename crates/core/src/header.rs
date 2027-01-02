//! Signed records of membership changes.

use std::fmt;

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::channel::{Channel, ChannelId};

/// Largest encoded header accepted from the network, including key and signature. The three bytes
/// are for the length in front, which profiles from before it was there get when they are upgraded.
pub const MAX_ENCODED: usize = 64 * 1024 + 3;
/// The same for a step that only a newer version of the app understands. It may need more room.
pub const MAX_LATER: usize = 1024 * 1024;
/// Most changes allowed in one header.
pub const MAX_CHANGES: usize = 256;

/// The newest kind of header we understand. A new kind of change needs a new version, and a header
/// uses the lowest one that has all of its changes.
///
/// Every version starts with the version, parent and author, and ends with the commit. Apps that do
/// not know the version rely on that. See `Later`.
const VERSION: u8 = 4;
const MEMBER_DOMAIN: &[u8] = b"tetherless/member-id/0\0";
const HEADER_DOMAIN: &[u8] = b"tetherless/header/0\0";
const REQUEST_DOMAIN: &[u8] = b"tetherless/rejoin/1\0";
const MOVE_DOMAIN: &[u8] = b"tetherless/move/0\0";
const LEAVE_DOMAIN: &[u8] = b"tetherless/leave/0\0";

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
    /// How a member was added back until 2026-12-31. It does not show that they asked, so an admin
    /// could lock anyone out with it. Only groups where it already happened may still have it.
    Readd(MemberId),
    /// Admins in rank order, highest first. The owner is not listed.
    SetAdmins(Vec<MemberId>),
    /// Bots never join the MLS group.
    AddBot(MemberId),
    RemoveBot(MemberId),
    /// Replaces a member's broken group state. Membership and rank stay the same. Needs version 1.
    AddBack(Request),
    /// Makes a channel, or replaces what is known about it: its name, or that it was deleted. Needs
    /// version 2.
    SetChannel(Channel),
    /// Its messages stay on each device for a while, so `SetChannel` can bring it back. Needs version 2.
    DeleteChannel(ChannelId),
    /// Takes out someone who asked for it. If another version let them in again at the same time, they
    /// changed their mind, and that counts. A `Remove` beats both. Needs version 3.
    Depart(Leave),
    /// Lets someone in although these steps on losing versions removed them, so that the removals are not
    /// made again. Goes with an `Add`. One that its author has not heard of still counts. Needs version 3.
    Forgive(MemberId, Vec<HeaderId>),
    /// Like `AddBack`, for a profile that was moved to another PC or restored from a backup. Every
    /// other copy of it then stops. If the copy stays as it is, nobody gets new keys. Needs version 4.
    Move(Request, Moved),
}

impl Change {
    /// Whom this is about, if it is about their place in the group or their profile.
    pub fn member(&self) -> Option<MemberId> {
        match self {
            Self::Add(id) => Some(*id),
            Self::Move(request, _) => Some(request.member()),
            _ => self.taken_out().or_else(|| self.added_back()),
        }
    }

    /// Who is out of the group after this, whether they asked for it or not.
    pub fn taken_out(&self) -> Option<MemberId> {
        match self {
            Self::Remove(id) => Some(*id),
            Self::Depart(leave) => Some(leave.member()),
            _ => None,
        }
    }

    /// Who gets fresh group keys without joining or leaving.
    pub fn added_back(&self) -> Option<MemberId> {
        match self {
            Self::Readd(id) => Some(*id),
            Self::AddBack(request) => Some(request.member()),
            Self::Move(request, moved) if !moved.stays => Some(request.member()),
            _ => None,
        }
    }

    /// Who gets fresh group keys, new or not.
    pub fn added(&self) -> Option<MemberId> {
        match self {
            Self::Add(id) => Some(*id),
            _ => self.added_back(),
        }
    }

    /// What the member signed to get fresh group keys, and which copy of their profile it is for, if
    /// that changes.
    pub fn request(&self) -> Option<(&Request, Option<Moved>)> {
        match self {
            Self::AddBack(request) => Some((request, None)),
            Self::Move(request, moved) => Some((request, Some(*moved))),
            _ => None,
        }
    }

    /// The keys that whoever is added back asked with.
    pub fn asked_with(&self) -> Option<[u8; 32]> {
        self.added_back()?;
        Some(self.request()?.0.keys)
    }

    /// Which channel this changes.
    pub fn channel(&self) -> Option<ChannelId> {
        match self {
            Self::SetChannel(channel) => Some(channel.id),
            Self::DeleteChannel(id) => Some(*id),
            _ => None,
        }
    }

    fn version(&self) -> u8 {
        match self {
            Self::Move(..) => 4,
            Self::Depart(_) | Self::Forgive(..) => 3,
            Self::SetChannel(_) | Self::DeleteChannel(_) => 2,
            Self::AddBack(_) => 1,
            _ => 0,
        }
    }
}

/// Which copy of a profile counts.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Moved {
    /// One more than that of the copy before it. The first one never moved, and has 0.
    pub number: u64,
    /// Random, so that two copies made from one backup can be told apart. Says nothing about the PC.
    pub copy: [u8; 16],
    /// The copy that counted already goes on, with the keys it has. That uses up the number, so that
    /// what another copy asked for before does not work any more.
    pub stays: bool,
}

/// A member's signed wish to be added back with these joining keys. Everyone checks it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Request {
    /// The latest step they knew. It stops counting once they are added after that.
    pub tip: HeaderId,
    /// The hash of the joining keys.
    pub keys: [u8; 32],
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

impl Request {
    /// Who it claims to be from. Proven only by `is_authentic`.
    pub fn member(&self) -> MemberId {
        MemberId::from_public_key(&self.public_key)
    }

    /// The bytes the member signs. A request to move never counts as one to only be added back, or
    /// nobody would be told of the move.
    pub fn signing_bytes(tip: HeaderId, keys: &[u8; 32], moved: Option<Moved>) -> Vec<u8> {
        match moved {
            None => [REQUEST_DOMAIN, &tip.0, keys].concat(),
            Some(Moved {
                number,
                copy,
                stays,
            }) => {
                let number = number.to_le_bytes();
                [MOVE_DOMAIN, &tip.0, keys, &number, &copy, &[stays.into()]].concat()
            }
        }
    }

    pub fn is_authentic(&self, moved: Option<Moved>, check: &impl SignatureCheck) -> bool {
        let message = Self::signing_bytes(self.tip, &self.keys, moved);
        check.verify(&self.public_key, &message, &self.signature)
    }
}

/// A member's signed wish to be taken out of the group. Nobody can take themselves out, since MLS does
/// not let them make the new keys. Everyone checks it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Leave {
    pub community: HeaderId,
    /// The latest step they knew. Nobody acts on this before they have that step, or what the person
    /// did last as an admin could be lost.
    pub tip: HeaderId,
    /// The steps that let them in or added them back. Once there is another, they came back after this,
    /// so it does not count any more.
    pub added: Vec<HeaderId>,
    /// The keys they had asked to be added back with before they left. Those requests are void.
    pub requests: Vec<[u8; 32]>,
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

impl Leave {
    /// Most steps, and most requests, that one may list. The largest then fits in a step several times.
    pub const MAX_LISTED: usize = 32;

    /// Who it claims to be from. Proven only by `is_authentic`.
    pub fn member(&self) -> MemberId {
        MemberId::from_public_key(&self.public_key)
    }

    /// The bytes the member signs.
    pub fn signing_bytes(&self) -> Vec<u8> {
        let signed = (&self.community, &self.tip, &self.added, &self.requests);
        let signed = postcard::to_allocvec(&signed).expect("leaves always encode");
        [LEAVE_DOMAIN, &signed].concat()
    }

    pub fn is_authentic(&self, check: &impl SignatureCheck) -> bool {
        self.added.len() <= 2 * Self::MAX_LISTED
            && self.requests.len() <= Self::MAX_LISTED
            && check.verify(&self.public_key, &self.signing_bytes(), &self.signature)
    }

    /// Whether they left after this step let them in, or after they asked for it.
    pub fn is_after(&self, step: HeaderId, keys: Option<[u8; 32]>) -> bool {
        self.added.contains(&step) || keys.is_some_and(|keys| self.requests.contains(&keys))
    }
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
            version: 0,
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
            version: lowest_version(&changes),
            parent: Some(parent),
            author,
            changes,
            commit,
        }
    }

    /// Whether an app from before this version of the header keeps it without understanding it. Such
    /// an app may pass it on in good faith, even if it is wrong.
    pub(crate) fn may_be_kept_unread(&self) -> bool {
        self.version > 0
    }

    pub(crate) fn supported(&self) -> bool {
        self.version == lowest_version(&self.changes) && self.changes.len() <= MAX_CHANGES
    }

    /// For tests: the same, as if a newer version of the app had written it.
    #[doc(hidden)]
    pub fn newer(self) -> Self {
        Self {
            version: VERSION + 1,
            ..self
        }
    }

    /// Whether it gives this member fresh group keys.
    pub fn adds(&self, id: MemberId) -> bool {
        self.changes.iter().any(|c| c.added() == Some(id))
    }

    /// Whether it does, and then the keys that they asked with, if they had to ask.
    pub fn lets_in(&self, id: MemberId) -> Option<Option<[u8; 32]>> {
        let change = self.changes.iter().find(|c| c.added() == Some(id))?;
        Some(change.asked_with())
    }

    fn encode(&self) -> Vec<u8> {
        postcard::to_allocvec(self).expect("a header always encodes")
    }

    /// The bytes an author signs.
    pub fn signing_bytes(&self) -> Vec<u8> {
        signed_bytes(&self.encode())
    }

    /// Leaves the signature out, so re-signing cannot change the ID.
    pub fn id(&self) -> HeaderId {
        header_id(&self.encode())
    }
}

/// Verifies identity signatures. Implemented by the crypto crate.
pub trait SignatureCheck {
    fn verify(&self, public_key: &[u8], message: &[u8], signature: &[u8]) -> bool;
}

/// How a signed header is saved and sent. The header is a block of bytes of its own, so an app that
/// cannot read it can still check who signed it.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Sealed {
    header: Vec<u8>,
    public_key: Vec<u8>,
    signature: Vec<u8>,
}

/// A signed header from the network or the database.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    Known(SignedHeader),
    Later(Later),
    /// Makes no sense, though we should understand it. An older app could not tell, so it may have
    /// kept this and passed it on in good faith.
    Wrong(Later),
}

impl Step {
    /// Parses untrusted bytes. Rejects oversized input, trailing data and non-canonical encodings.
    pub fn read(bytes: &[u8]) -> Option<Self> {
        Self::read_as(bytes, VERSION)
    }

    /// For tests: the same, for an app that understands headers up to this version.
    #[doc(hidden)]
    pub fn read_as(bytes: &[u8], newest: u8) -> Option<Self> {
        if bytes.len() > MAX_LATER {
            return None;
        }
        let (sealed, rest) = postcard::take_from_bytes::<Sealed>(bytes).ok()?;
        let again = postcard::to_allocvec(&sealed).expect("a header always encodes");
        if !rest.is_empty() || again != bytes {
            return None;
        }
        let version = *sealed.header.first()?;
        if version > newest {
            return Later::new(sealed).map(Self::Later);
        }
        let header = match postcard::take_from_bytes::<Header>(&sealed.header) {
            Ok((header, [])) if bytes.len() <= MAX_ENCODED && header.encode() == sealed.header => {
                header
            }
            _ if version > 0 => return Later::new(sealed).map(Self::Wrong),
            _ => return None,
        };
        Some(Self::Known(SignedHeader {
            header,
            public_key: sealed.public_key,
            signature: sealed.signature,
        }))
    }
}

/// A step that only a newer version of the app understands, or one that builds on such a step. We
/// know where it goes and who made it, but not what it changes.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Later {
    pub id: HeaderId,
    pub parent: Option<HeaderId>,
    pub author: MemberId,
    pub commit: [u8; 32],
    sealed: Sealed,
}

impl Later {
    fn new(sealed: Sealed) -> Option<Self> {
        type Start = (u8, Option<HeaderId>, MemberId);
        let ((_, parent, author), rest) =
            postcard::take_from_bytes::<Start>(&sealed.header).ok()?;
        Some(Self {
            id: header_id(&sealed.header),
            parent,
            author,
            commit: *rest.last_chunk()?,
            sealed,
        })
    }

    pub(crate) fn is_authentic(&self, check: &impl SignatureCheck) -> bool {
        let Sealed {
            header,
            public_key,
            signature,
        } = &self.sealed;
        MemberId::from_public_key(public_key) == self.author
            && check.verify(public_key, &signed_bytes(header), signature)
    }
}

impl From<SignedHeader> for Later {
    fn from(signed: SignedHeader) -> Self {
        Self {
            id: signed.header.id(),
            parent: signed.header.parent,
            author: signed.header.author,
            commit: signed.header.commit,
            sealed: signed.seal(),
        }
    }
}

fn lowest_version(changes: &[Change]) -> u8 {
    changes.iter().map(Change::version).max().unwrap_or(0)
}

fn signed_bytes(header: &[u8]) -> Vec<u8> {
    [HEADER_DOMAIN, header].concat()
}

fn header_id(header: &[u8]) -> HeaderId {
    HeaderId(Sha256::digest(signed_bytes(header)).into())
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SignedHeader {
    pub header: Header,
    pub public_key: Vec<u8>,
    pub signature: Vec<u8>,
}

impl SignedHeader {
    fn seal(self) -> Sealed {
        Sealed {
            header: self.header.encode(),
            public_key: self.public_key,
            signature: self.signature,
        }
    }

    pub fn encode(&self) -> Vec<u8> {
        postcard::to_allocvec(&self.clone().seal()).expect("a header always encodes")
    }

    /// Like `Step::read`, but only for what this version understands.
    pub fn decode(bytes: &[u8]) -> Option<Self> {
        match Step::read(bytes)? {
            Step::Known(signed) => Some(signed),
            Step::Later(_) | Step::Wrong(_) => None,
        }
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
