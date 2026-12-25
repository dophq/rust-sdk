use aes_gcm::{
  Aes256Gcm, KeyInit, Nonce,
  aead::{Aead, Payload},
};
use hkdf::Hkdf;
use sha2::{Digest, Sha256};

// The stored copy uses the Node SDK's key derivation, cipher and record, so a
// copy one SDK wrote is a copy the others can read.
const SALT: &[u8] = b"dopbase-sdk-cache-v1";
const AAD: &[u8] = b"dopbase-sdk-record-v1";
const IV_BYTES: usize = 12;

/// One AES-256-GCM key per server and token.
pub(crate) struct CacheKeys {
  /// The store key: a hash, so it reveals neither the token nor the server.
  pub id: String,
  cipher: Aes256Gcm,
}

impl CacheKeys {
  pub fn derive(
    base: &str,
    token: &str,
  ) -> Self {
    let digest = Sha256::digest(format!("dopbase-sdk-cache-id\0{base}\0{token}"));
    let id = digest
      .iter()
      .take(16)
      .map(|byte| format!("{byte:02x}"))
      .collect();

    let mut key = [0; 32];
    Hkdf::<Sha256>::new(Some(SALT), token.as_bytes())
      .expand(base.as_bytes(), &mut key)
      .expect("32 bytes is within HKDF-SHA256's limit of 8160");
    Self {
      id,
      cipher: Aes256Gcm::new(&key.into()),
    }
  }

  /// The IV followed by the ciphertext. `None` when the system has no
  /// randomness to give, since a predictable IV would break the encryption.
  pub fn seal(
    &self,
    plaintext: &[u8],
  ) -> Option<Vec<u8>> {
    let mut iv = [0; IV_BYTES];
    getrandom::fill(&mut iv).ok()?;
    let payload = Payload {
      msg: plaintext,
      aad: AAD,
    };
    let ciphertext = self.cipher.encrypt(&Nonce::from(iv), payload).ok()?;
    Some([iv.as_slice(), &ciphertext].concat())
  }

  /// `None` if the blob was changed, or was sealed with another token or server.
  pub fn open(
    &self,
    blob: &[u8],
  ) -> Option<Vec<u8>> {
    let (iv, ciphertext) = blob.split_first_chunk::<IV_BYTES>()?;
    let payload = Payload {
      msg: ciphertext,
      aad: AAD,
    };
    self.cipher.decrypt(&Nonce::from(*iv), payload).ok()
  }
}
