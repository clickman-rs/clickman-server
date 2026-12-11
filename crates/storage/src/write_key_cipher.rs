use crate::{Error, Result};
use ring::{
    aead, hmac,
    rand::{SecureRandom, SystemRandom},
};
use uuid::Uuid;

pub(super) struct Cipher(aead::LessSafeKey);

fn invalid() -> Error {
    Error::Invalid("could not authenticate the stored write key".into())
}

impl Cipher {
    pub fn new(secret: &[u8]) -> Result<Self> {
        Self::with_context(secret, b"clickman/write-keys/aes-256-gcm/v1")
    }
    pub fn with_context(secret: &[u8], context: &[u8]) -> Result<Self> {
        if secret.len() < 32 {
            return Err(Error::Invalid(
                "write key encryption requires at least 32 secret bytes".into(),
            ));
        }
        let key = hmac::sign(&hmac::Key::new(hmac::HMAC_SHA256, secret), context);
        Ok(Self(aead::LessSafeKey::new(
            aead::UnboundKey::new(&aead::AES_256_GCM, key.as_ref()).map_err(|_| invalid())?,
        )))
    }

    fn aad(project: Uuid, id: Uuid) -> aead::Aad<[u8; 32]> {
        let mut identity = [0; 32];
        identity[..16].copy_from_slice(project.as_bytes());
        identity[16..].copy_from_slice(id.as_bytes());
        aead::Aad::from(identity)
    }

    pub fn seal(&self, project: Uuid, id: Uuid, token: &str) -> Result<Vec<u8>> {
        let mut nonce = [0; aead::NONCE_LEN];
        SystemRandom::new()
            .fill(&mut nonce)
            .map_err(|_| Error::Invalid("write key randomness unavailable".into()))?;
        let mut body = token.as_bytes().to_vec();
        self.0
            .seal_in_place_append_tag(
                aead::Nonce::assume_unique_for_key(nonce),
                Self::aad(project, id),
                &mut body,
            )
            .map_err(|_| invalid())?;
        let mut envelope = vec![1];
        envelope.extend_from_slice(&nonce);
        envelope.extend_from_slice(&body);
        Ok(envelope)
    }

    pub fn open(&self, project: Uuid, id: Uuid, envelope: &[u8]) -> Result<String> {
        let (version, ciphertext) = envelope.split_first().ok_or_else(invalid)?;
        if *version != 1 {
            return Err(invalid());
        }
        let (nonce, ciphertext) = ciphertext
            .split_at_checked(aead::NONCE_LEN)
            .ok_or_else(invalid)?;
        let nonce = aead::Nonce::try_assume_unique_for_key(nonce).map_err(|_| invalid())?;
        let mut body = ciphertext.to_vec();
        let token = self
            .0
            .open_in_place(nonce, Self::aad(project, id), &mut body)
            .map_err(|_| invalid())?;
        String::from_utf8(token.to_vec()).map_err(|_| invalid())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_copy_is_bound_to_its_key_project_and_encryption_secret() {
        let cipher = Cipher::new(&[1; 32]).unwrap();
        let id = Uuid::new_v4();
        let project = Uuid::new_v4();
        let sealed = cipher.seal(project, id, "token").unwrap();
        assert_eq!(cipher.open(project, id, &sealed).unwrap(), "token");
        assert!(cipher.open(id, project, &sealed).is_err());
        assert!(
            Cipher::new(&[2; 32])
                .unwrap()
                .open(project, id, &sealed)
                .is_err()
        );
        let mut corrupt = sealed;
        *corrupt.last_mut().unwrap() ^= 1;
        assert!(cipher.open(project, id, &corrupt).is_err());
    }
}
