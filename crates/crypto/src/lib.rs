//! Identities, invites, contact verification and MLS groups.

pub mod group;
pub mod identity;
pub mod invite;

pub use group::{Group, KEEP_EPOCHS, MAX_PAYLOAD, Mls, Newcomer, Payload, key_package};
pub use identity::{
    Address, ConnectionProof, Identity, Name, Picture, Rejoin, Side, SignedAddress, SignedName,
    SignedPicture, Verifier, safety_number,
};
pub use invite::{Invite, InviteSecret};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the cryptography library failed")]
    Crypto,
    #[error("the signature or key is wrong")]
    BadSignature,
    #[error("this invite was made by a newer version of the app")]
    NewerInvite,
    #[error("this is not a valid invite")]
    BadInvite,
    #[error("the encrypted group failed")]
    Group,
    #[error("the group data is wrong or does not match its signed header")]
    BadGroupData,
    /// Only a fault in the app can cause this. Nobody else would accept the change.
    #[error(
        "the member list and the encryption do not say the same about who is in the group, so \
         nothing was changed"
    )]
    WrongMembers,
    #[error("this was encrypted with a key that had already been used")]
    KeyAlreadyUsed,
    /// Its author has sent more messages than `Group::decrypt` will skip.
    #[error("too many messages before this one are missing")]
    TooFarAhead,
    /// Says nothing about the item being read. It may work later.
    #[error("the encrypted group could not be read or saved")]
    Storage,
}
