//! Encryption of saved sign-ins and publication progress. The key is the one the server always used,
//! so nobody has to sign in again.
use aes_gcm::{
    Aes256Gcm, Key, Nonce,
    aead::{Aead, AeadCore, KeyInit, OsRng, Payload},
};

pub const KEY_SETTING: &str = "STARTER_AUTH_ENCRYPTION_KEY";

#[derive(Clone)]
pub struct Sealer {
    key: [u8; 32],
    cipher: Aes256Gcm,
}
impl Sealer {
    pub fn new(key: [u8; 32]) -> Self {
        Self {
            key,
            cipher: Aes256Gcm::new(Key::<Aes256Gcm>::from_slice(&key)),
        }
    }
    pub fn from_env() -> Result<Self, String> {
        let key = std::env::var(KEY_SETTING)
            .ok()
            .and_then(|key| hex::decode(key).ok())
            .and_then(|key| key.try_into().ok())
            .ok_or_else(|| format!("{KEY_SETTING} must contain 64 hexadecimal characters"))?;
        Ok(Self::new(key))
    }
    /// For keyed hashes of one-use codes; they must stay the same as before.
    pub fn key(&self) -> &[u8; 32] {
        &self.key
    }
    /// `bound_to` names the record. A value copied to another record does not open there.
    pub fn seal(&self, bound_to: &[u8], clear: &[u8]) -> Result<Vec<u8>, String> {
        let nonce = Aes256Gcm::generate_nonce(&mut OsRng);
        let mut sealed = nonce.to_vec();
        sealed.extend(
            self.cipher
                .encrypt(
                    &nonce,
                    Payload {
                        msg: clear,
                        aad: bound_to,
                    },
                )
                .map_err(|_| "Encryption failed")?,
        );
        Ok(sealed)
    }
    pub fn open(&self, bound_to: &[u8], sealed: &[u8]) -> Result<Vec<u8>, String> {
        if sealed.len() < 28 {
            return Err("Invalid encrypted record".into());
        }
        self.cipher
            .decrypt(
                Nonce::from_slice(&sealed[..12]),
                Payload {
                    msg: &sealed[12..],
                    aad: bound_to,
                },
            )
            .map_err(|_| "The record does not match its encryption key or place".into())
    }
}
/// The binding of a sign-in record: its table and key.
pub fn auth_binding(table: &str, key: &str) -> Vec<u8> {
    serde_json::to_vec(&("starter-auth-v1", table, key)).expect("text encodes")
}
/// The binding of a publication record. Values from the former SQLite file open with it unchanged.
pub fn feature_binding(namespace: &str, kind: &str, id: &str) -> Vec<u8> {
    serde_json::to_vec(&("starter-feature-v1", namespace, kind, id)).expect("text encodes")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_record_opens_only_in_its_own_place_with_its_own_key() {
        let sealer = Sealer::new([7; 32]);
        let place = auth_binding("auth_sessions", "a");
        let sealed = sealer.seal(&place, "grüße 🌱".as_bytes()).unwrap();
        assert_eq!(sealer.open(&place, &sealed).unwrap(), "grüße 🌱".as_bytes());
        assert!(
            sealer
                .open(&auth_binding("auth_sessions", "b"), &sealed)
                .is_err()
        );
        assert!(
            sealer
                .open(&auth_binding("auth_states", "a"), &sealed)
                .is_err()
        );
        assert!(Sealer::new([8; 32]).open(&place, &sealed).is_err());
        assert!(sealer.open(&place, &sealed[..20]).is_err());
    }
}
