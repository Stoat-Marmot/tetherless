//! The random database key, and how it is locked on disk.
//!
//! Windows locks it to the user's account. A passphrase, if set, adds a second lock inside that.

use argon2::{Algorithm, Argon2, Params, Version};
use chacha20poly1305::{
    KeyInit, XChaCha20Poly1305,
    aead::{Aead, Payload},
};
use serde::{Deserialize, Serialize};
use zeroize::Zeroizing;

use crate::Error;

const DOMAIN: &[u8] = b"tetherless/database-key/0";
/// 64 MiB, 3 passes: the second recommended option in RFC 9106.
const MEMORY_KIB: u32 = 64 * 1024;
const PASSES: u32 = 3;
const LANES: u32 = 4;

pub struct DatabaseKey(Zeroizing<[u8; 32]>);

impl DatabaseKey {
    /// SQLCipher's raw key form, which skips its own password hashing.
    pub fn as_pragma(&self) -> Zeroizing<String> {
        let mut out = Zeroizing::new(String::with_capacity(67));
        out.push_str("x'");
        for b in self.0.iter() {
            for nibble in [b >> 4, b & 15] {
                out.push(char::from_digit(nibble.into(), 16).expect("a nibble is one hex digit"));
            }
        }
        out.push('\'');
        out
    }
}

#[derive(Serialize, Deserialize)]
enum Stored {
    Account(Vec<u8>),
    Passphrase {
        salt: [u8; 16],
        nonce: [u8; 24],
        sealed: Vec<u8>,
    },
}

fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut out = [0; N];
    getrandom::fill(&mut out).map_err(|_| Error::BadKey)?;
    Ok(out)
}

fn passphrase_cipher(passphrase: &str, salt: &[u8; 16]) -> Result<XChaCha20Poly1305, Error> {
    let params = Params::new(MEMORY_KIB, PASSES, LANES, Some(32)).map_err(|_| Error::BadKey)?;
    let mut key = Zeroizing::new([0; 32]);
    Argon2::new(Algorithm::Argon2id, Version::V0x13, params)
        .hash_password_into(passphrase.as_bytes(), salt, &mut *key)
        .map_err(|_| Error::BadKey)?;
    XChaCha20Poly1305::new_from_slice(&*key).map_err(|_| Error::BadKey)
}

pub fn create(passphrase: Option<&str>) -> Result<(DatabaseKey, Vec<u8>), Error> {
    let key = Zeroizing::new(random::<32>()?);
    let stored = match passphrase {
        None => Stored::Account(key.to_vec()),
        Some(p) => {
            let (salt, nonce) = (random()?, random()?);
            let sealed = passphrase_cipher(p, &salt)?
                .encrypt(
                    &nonce.into(),
                    Payload {
                        msg: &*key,
                        aad: DOMAIN,
                    },
                )
                .map_err(|_| Error::BadKey)?;
            Stored::Passphrase {
                salt,
                nonce,
                sealed,
            }
        }
    };
    let has_passphrase = passphrase.is_some();
    let plain = Zeroizing::new(postcard::to_allocvec(&stored).map_err(|_| Error::BadKey)?);
    let locked = account_lock(&plain, has_passphrase)?;
    Ok((DatabaseKey(key), locked))
}

pub fn unlock(file: &[u8], passphrase: Option<&str>) -> Result<DatabaseKey, Error> {
    let plain = Zeroizing::new(account_unlock(file)?);
    let key = match postcard::from_bytes(&plain).map_err(|_| Error::BadKey)? {
        Stored::Account(_) if passphrase.is_some() => return Err(Error::NoPassphrase),
        Stored::Account(key) => Zeroizing::new(key),
        Stored::Passphrase {
            salt,
            nonce,
            sealed,
        } => {
            let p = passphrase.ok_or(Error::PassphraseNeeded)?;
            passphrase_cipher(p, &salt)?
                .decrypt(
                    &nonce.into(),
                    Payload {
                        msg: &sealed,
                        aad: DOMAIN,
                    },
                )
                .map(Zeroizing::new)
                .map_err(|_| Error::Locked)?
        }
    };
    let key: [u8; 32] = key.as_slice().try_into().map_err(|_| Error::BadKey)?;
    Ok(DatabaseKey(Zeroizing::new(key)))
}

#[cfg(windows)]
fn account_lock(plain: &[u8], _has_passphrase: bool) -> Result<Vec<u8>, Error> {
    windows_dpapi::encrypt_data(plain, windows_dpapi::Scope::User, Some(DOMAIN))
        .map_err(|_| Error::BadKey)
}

#[cfg(windows)]
fn account_unlock(file: &[u8]) -> Result<Vec<u8>, Error> {
    windows_dpapi::decrypt_data(file, windows_dpapi::Scope::User, Some(DOMAIN))
        .map_err(|_| Error::Locked)
}

/// Other systems have no account lock yet, so a passphrase is required there.
#[cfg(not(windows))]
fn account_lock(plain: &[u8], has_passphrase: bool) -> Result<Vec<u8>, Error> {
    has_passphrase
        .then(|| plain.to_vec())
        .ok_or(Error::PassphraseNeeded)
}

#[cfg(not(windows))]
fn account_unlock(file: &[u8]) -> Result<Vec<u8>, Error> {
    Ok(file.to_vec())
}
