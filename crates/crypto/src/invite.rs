//! Single-use invites, shared as text or a QR code.

use data_encoding::BASE64URL_NOPAD;
use openmls_libcrux_crypto::CryptoProvider;
use openmls_traits::random::OpenMlsRand;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use tetherless_core::{HeaderId, MemberId};

use crate::Error;

/// Comes before the version number and a colon.
const NAME: &str = "tetherless";
const PREFIX: &str = "tetherless0:";
const SECRET_DOMAIN: &[u8] = b"tetherless/invite/0\0";
const MAX_TEXT: usize = 1024;
const MAX_RELAY: usize = 256;

/// Whoever holds this can ask to join. Never printed or logged.
#[derive(Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct InviteSecret([u8; 32]);

impl std::fmt::Debug for InviteSecret {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("InviteSecret(hidden)")
    }
}

impl InviteSecret {
    pub fn generate() -> Result<Self, Error> {
        let rng = CryptoProvider::new().map_err(|_| Error::Crypto)?;
        rng.random_array().map(Self).map_err(|_| Error::Crypto)
    }

    /// What the inviter stores and compares, so stolen storage cannot be used to join.
    pub fn fingerprint(&self) -> [u8; 32] {
        Sha256::new_with_prefix(SECRET_DOMAIN)
            .chain_update(self.0)
            .finalize()
            .into()
    }
}

/// Everything a new person needs to reach the community and recognise the real inviter.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Invite {
    pub community: HeaderId,
    /// The new person refuses to continue unless this identity answers.
    pub inviter: MemberId,
    /// The inviter's relay-only endpoint. Never the direct one, which would reveal their IP.
    pub relay_only_endpoint: [u8; 32],
    pub relay_url: String,
    /// Seconds since 1970.
    pub expires: u64,
    pub secret: InviteSecret,
}

impl Invite {
    pub fn to_text(&self) -> String {
        let bytes = postcard::to_allocvec(self).expect("an invite always encodes");
        format!("{PREFIX}{}", BASE64URL_NOPAD.encode(&bytes))
    }

    /// Whether this text could hold an invite, which must not go where others can read it.
    pub fn may_be_in(text: &str) -> bool {
        text.match_indices(NAME)
            .any(|(at, _)| version(&text[at..]).is_some())
    }

    /// Parses untrusted text. The caller still checks `is_expired`.
    pub fn from_text(text: &str) -> Result<Self, Error> {
        let text = text.trim();
        if text.len() > MAX_TEXT {
            return Err(Error::BadInvite);
        }
        let Some(body) = text.strip_prefix(PREFIX) else {
            return Err(match version(text) {
                Some(_) => Error::NewerInvite,
                None => Error::BadInvite,
            });
        };
        let bytes = BASE64URL_NOPAD
            .decode(body.as_bytes())
            .map_err(|_| Error::BadInvite)?;
        let (invite, rest) =
            postcard::take_from_bytes::<Self>(&bytes).map_err(|_| Error::BadInvite)?;
        let sound = rest.is_empty()
            && invite.relay_url.len() <= MAX_RELAY
            && invite.relay_url.starts_with("https://");
        sound.then_some(invite).ok_or(Error::BadInvite)
    }

    pub fn is_expired(&self, now: u64) -> bool {
        now >= self.expires
    }
}

/// The digits after the name, if this starts like an invite of any version.
fn version(text: &str) -> Option<&str> {
    let (digits, _) = text.strip_prefix(NAME)?.split_once(':')?;
    let sound = !digits.is_empty() && digits.bytes().all(|b| b.is_ascii_digit());
    sound.then_some(digits)
}
