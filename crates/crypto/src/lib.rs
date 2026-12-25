//! Identities, invites and contact verification. MLS groups join this crate next.

pub mod identity;
pub mod invite;

pub use identity::{ConnectionProof, Identity, Side, Verifier, safety_number};
pub use invite::{Invite, InviteSecret};

#[derive(Clone, Copy, Debug, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    #[error("the cryptography library failed")]
    Crypto,
    #[error("the signature or key is wrong")]
    BadSignature,
    #[error("this is not a valid invite")]
    BadInvite,
}
