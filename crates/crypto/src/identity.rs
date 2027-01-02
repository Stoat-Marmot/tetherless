//! ML-DSA-44 identity keys. The same key signs MLS messages, community headers and connections.
//! Each use signs a different prefix, so a signature for one can never pass as another.

use openmls_basic_credential::SignatureKeyPair;
use openmls_libcrux_crypto::CryptoProvider;
use openmls_traits::{crypto::OpenMlsCrypto, signatures::Signer, types::SignatureScheme};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha512};
use tetherless_core::{
    Header, HeaderId, Leave, MemberId, Moved, Request, SignatureCheck, SignedHeader,
};
use zeroize::Zeroizing;

use crate::{Error, group::package_hash};

const SCHEME: SignatureScheme = SignatureScheme::MLDSA44;
const CONNECTION_DOMAIN: &[u8] = b"tetherless/connection/0\0";
const ADDRESS_DOMAIN: &[u8] = b"tetherless/address/0\0";
const NAME_DOMAIN: &[u8] = b"tetherless/name/0\0";
const PICTURE_DOMAIN: &[u8] = b"tetherless/picture/0\0";
const SAFETY_DOMAIN: &[u8] = b"tetherless/safety-number/0\0";

/// A person's or bot's private identity. Never printed or logged.
pub struct Identity {
    keys: SignatureKeyPair,
    id: MemberId,
}

impl std::fmt::Debug for Identity {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("Identity")
            .field("id", &self.id)
            .finish_non_exhaustive()
    }
}

impl Identity {
    pub fn generate() -> Result<Self, Error> {
        let keys = SignatureKeyPair::new(SCHEME).map_err(|_| Error::Crypto)?;
        let id = MemberId::from_public_key(keys.public());
        Ok(Self { keys, id })
    }

    /// For the encrypted database only.
    pub fn to_secret_bytes(&self) -> Zeroizing<Vec<u8>> {
        Zeroizing::new(postcard::to_allocvec(&self.keys).expect("keys always encode"))
    }

    pub fn from_secret_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let keys: SignatureKeyPair = postcard::from_bytes(bytes).map_err(|_| Error::Crypto)?;
        let id = MemberId::from_public_key(keys.public());
        Ok(Self { keys, id })
    }

    pub(crate) fn signer(&self) -> &SignatureKeyPair {
        &self.keys
    }

    pub fn id(&self) -> MemberId {
        self.id
    }

    pub fn public_key(&self) -> &[u8] {
        self.keys.public()
    }

    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        self.keys.sign(message).map_err(|_| Error::Crypto)
    }

    pub fn sign_header(&self, header: Header) -> Result<SignedHeader, Error> {
        let signature = self.sign(&header.signing_bytes())?;
        Ok(SignedHeader {
            header,
            public_key: self.public_key().to_vec(),
            signature,
        })
    }

    /// Asks to be added back after ending up on a losing version of the group.
    pub fn sign_rejoin(&self, tip: HeaderId, key_package: Vec<u8>) -> Result<Rejoin, Error> {
        self.ask(tip, key_package, None)
    }

    /// The same, for a copy of the profile that is to take the place of every other.
    pub fn sign_move(
        &self,
        tip: HeaderId,
        key_package: Vec<u8>,
        moved: Moved,
    ) -> Result<Rejoin, Error> {
        self.ask(tip, key_package, Some(moved))
    }

    fn ask(
        &self,
        tip: HeaderId,
        key_package: Vec<u8>,
        moved: Option<Moved>,
    ) -> Result<Rejoin, Error> {
        let keys = package_hash(&key_package);
        let request = Request {
            tip,
            keys,
            public_key: self.public_key().to_vec(),
            signature: self.sign(&Request::signing_bytes(tip, &keys, moved))?,
        };
        Ok(Rejoin {
            request,
            key_package,
        })
    }

    /// Says where we can be reached, so that others can pass it on.
    pub fn sign_address(&self, address: Address) -> Result<SignedAddress, Error> {
        let signature = self.sign(&address.signing_bytes())?;
        Ok(SignedAddress {
            address,
            public_key: self.public_key().to_vec(),
            signature,
        })
    }

    /// Says what we want to be called, so that others can pass it on.
    pub fn sign_name(&self, name: Name) -> Result<SignedName, Error> {
        let signature = self.sign(&name.signing_bytes())?;
        Ok(SignedName {
            name,
            public_key: self.public_key().to_vec(),
            signature,
        })
    }

    /// Asks to be taken out of the group. `leave` says everything but who it is from.
    pub fn sign_leave(&self, leave: Leave) -> Result<Leave, Error> {
        Ok(Leave {
            public_key: self.public_key().to_vec(),
            signature: self.sign(&leave.signing_bytes())?,
            ..leave
        })
    }

    /// Says what picture we chose, so that others can pass it on.
    pub fn sign_picture(&self, picture: Picture) -> Result<SignedPicture, Error> {
        let signature = self.sign(&picture.signing_bytes())?;
        Ok(SignedPicture {
            picture,
            public_key: self.public_key().to_vec(),
            signature,
        })
    }

    /// Proves who is at this end of one particular connection.
    ///
    /// `channel` is a secret exported from that connection's TLS session, so the proof is useless
    /// on any other connection.
    pub fn prove_connection(
        &self,
        side: Side,
        channel: &[u8; 32],
    ) -> Result<ConnectionProof, Error> {
        let signature = self.sign(&connection_bytes(side, channel))?;
        Ok(ConnectionProof {
            public_key: self.public_key().to_vec(),
            signature,
        })
    }
}

/// Which end of a connection a proof speaks for. Stops a proof being reflected back at its sender.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Side {
    Dialler,
    Listener,
}

fn connection_bytes(side: Side, channel: &[u8; 32]) -> Vec<u8> {
    let side = match side {
        Side::Dialler => 0u8,
        Side::Listener => 1,
    };
    [CONNECTION_DOMAIN, &[side], channel].concat()
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct ConnectionProof {
    public_key: Vec<u8>,
    signature: Vec<u8>,
}

/// A signed request for fresh group keys, with the joining keys. The request goes into the log.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Rejoin {
    pub request: Request,
    pub key_package: Vec<u8>,
}

impl Rejoin {
    /// Who the request claims to be from. Proven only by `Verifier::check_rejoin`.
    pub fn member(&self) -> MemberId {
        self.request.member()
    }
}

/// Where someone can be reached: always their relay-only endpoint, never an IP address.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Address {
    pub endpoint: [u8; 32],
    pub relay: String,
    /// When they said so. Only the latest one counts.
    pub since: u64,
    /// The step they were at. Someone who does not have that step may not know who was removed in it,
    /// so they are not to use this yet.
    pub step: HeaderId,
}

impl Address {
    fn signing_bytes(&self) -> Vec<u8> {
        let address = postcard::to_allocvec(self).expect("addresses always encode");
        [ADDRESS_DOMAIN, &address].concat()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedAddress {
    pub address: Address,
    public_key: Vec<u8>,
    signature: Vec<u8>,
}

impl SignedAddress {
    /// Whose it claims to be. Proven only by `Verifier::check_address`.
    pub fn member(&self) -> MemberId {
        MemberId::from_public_key(&self.public_key)
    }
}

/// What someone wants to be called in one community.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Name {
    /// So that nobody can bring a name from one community to another.
    pub community: HeaderId,
    pub text: String,
    /// When they chose it. Only the latest one counts.
    pub since: u64,
    /// The step they were at. As with an address, someone who does not have it may not know who is out
    /// of the group, and would pass it on to them.
    pub step: HeaderId,
}

impl Name {
    fn signing_bytes(&self) -> Vec<u8> {
        let name = postcard::to_allocvec(self).expect("names always encode");
        [NAME_DOMAIN, &name].concat()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedName {
    pub name: Name,
    public_key: Vec<u8>,
    signature: Vec<u8>,
}

impl SignedName {
    /// Whose it claims to be. Proven only by `Verifier::check_name`.
    pub fn member(&self) -> MemberId {
        MemberId::from_public_key(&self.public_key)
    }
}

/// The picture that someone chose for one community.
#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct Picture {
    /// The same as for a name.
    pub community: HeaderId,
    /// A small JPEG, or nothing if they took their picture away.
    pub image: Vec<u8>,
    /// When they chose it. Only the latest one counts.
    pub since: u64,
    /// The same as for a name.
    pub step: HeaderId,
}

impl Picture {
    fn signing_bytes(&self) -> Vec<u8> {
        let picture = postcard::to_allocvec(self).expect("pictures always encode");
        [PICTURE_DOMAIN, &picture].concat()
    }
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct SignedPicture {
    pub picture: Picture,
    public_key: Vec<u8>,
    signature: Vec<u8>,
}

impl SignedPicture {
    /// Whose it claims to be. Proven only by `Verifier::check_picture`.
    pub fn member(&self) -> MemberId {
        MemberId::from_public_key(&self.public_key)
    }
}

/// Checks ML-DSA-44 signatures.
pub struct Verifier(CryptoProvider);

impl Verifier {
    pub fn new() -> Result<Self, Error> {
        CryptoProvider::new().map(Self).map_err(|_| Error::Crypto)
    }

    pub fn check_rejoin(&self, r: &Rejoin, moved: Option<Moved>) -> bool {
        r.request.keys == package_hash(&r.key_package) && r.request.is_authentic(moved, self)
    }

    pub fn check_address(&self, a: &SignedAddress) -> bool {
        self.verify(&a.public_key, &a.address.signing_bytes(), &a.signature)
    }

    pub fn check_name(&self, n: &SignedName) -> bool {
        self.verify(&n.public_key, &n.name.signing_bytes(), &n.signature)
    }

    pub fn check_picture(&self, p: &SignedPicture) -> bool {
        self.verify(&p.public_key, &p.picture.signing_bytes(), &p.signature)
    }

    /// Returns who is at the other end. `side` is the end the proof should speak for.
    pub fn check_connection(
        &self,
        proof: &ConnectionProof,
        side: Side,
        channel: &[u8; 32],
    ) -> Result<MemberId, Error> {
        self.verify(
            &proof.public_key,
            &connection_bytes(side, channel),
            &proof.signature,
        )
        .then(|| MemberId::from_public_key(&proof.public_key))
        .ok_or(Error::BadSignature)
    }
}

impl SignatureCheck for Verifier {
    fn verify(&self, public_key: &[u8], message: &[u8], signature: &[u8]) -> bool {
        self.0
            .verify_signature(SCHEME, message, public_key, signature)
            .is_ok()
    }
}

/// Sixty digits two people compare to confirm nobody is between them. Both see the same number.
pub fn safety_number(a: MemberId, b: MemberId) -> String {
    let (low, high) = if a <= b { (a, b) } else { (b, a) };
    let hash = Sha512::new_with_prefix(SAFETY_DOMAIN)
        .chain_update(low.0)
        .chain_update(high.0)
        .finalize();
    let groups: Vec<String> = hash
        .as_chunks::<5>()
        .0
        .iter()
        .take(12)
        .map(|c| c.iter().fold(0u64, |n, b| n << 8 | u64::from(*b)) % 100_000)
        .map(|n| format!("{n:05}"))
        .collect();
    groups.join(" ")
}
