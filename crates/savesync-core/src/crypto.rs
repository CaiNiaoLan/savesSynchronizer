use crate::model::CryptoParams;
use crate::util::hmac_sha256;
use crate::{Error, Result};
use argon2::{Algorithm, Argon2, Params, Version};
use base64::{engine::general_purpose::STANDARD as B64, Engine as _};
use chacha20poly1305::aead::{Aead, KeyInit, Payload};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use rand::{rngs::OsRng, RngCore};
use sha2::{Digest, Sha256};

const VERSION: u8 = 1;
const NONCE_LEN: usize = 24;
const DEFAULT_M_COST: u32 = 64 * 1024;
const DEFAULT_T_COST: u32 = 3;
const DEFAULT_P_COST: u32 = 1;

/// Content blob codecs. The codec is authenticated as associated data.
const CODEC_NONE: u8 = 0;
const CODEC_ZSTD: u8 = 1;

#[derive(Clone)]
pub struct CryptoKey {
    key: [u8; 32],
}

impl std::fmt::Debug for CryptoKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("CryptoKey(<redacted>)")
    }
}

impl CryptoKey {
    pub fn new_params(passphrase: &str) -> Result<(CryptoParams, CryptoKey)> {
        let mut salt = [0u8; 16];
        OsRng.fill_bytes(&mut salt);
        let params = CryptoParams {
            version: 1,
            salt: B64.encode(salt),
            m_cost: DEFAULT_M_COST,
            t_cost: DEFAULT_T_COST,
            p_cost: DEFAULT_P_COST,
            key_check: String::new(),
        };
        let key = Self::derive(passphrase, &params)?;
        let params = CryptoParams {
            key_check: key.key_check(),
            ..params
        };
        Ok((params, key))
    }

    pub fn derive(passphrase: &str, params: &CryptoParams) -> Result<Self> {
        let salt = B64
            .decode(&params.salt)
            .map_err(|e| Error::crypto(format!("invalid salt: {e}")))?;
        let argon_params = Params::new(
            params.m_cost.max(8),
            params.t_cost.max(1),
            params.p_cost.max(1),
            Some(32),
        )
        .map_err(|e| Error::crypto(format!("invalid argon2 params: {e}")))?;
        let argon = Argon2::new(Algorithm::Argon2id, Version::V0x13, argon_params);
        let mut key = [0u8; 32];
        argon
            .hash_password_into(passphrase.as_bytes(), &salt, &mut key)
            .map_err(|e| Error::crypto(format!("key derivation failed: {e}")))?;
        Ok(Self { key })
    }

    pub fn key_check(&self) -> String {
        hex::encode(hmac_sha256(&self.key, b"savesync-key-check-v1"))
    }

    pub fn verify(&self, params: &CryptoParams) -> bool {
        self.key_check() == params.key_check
    }

    /// Stable, opaque game identifier used as a server-side key.
    pub fn game_id(&self, game_key: &str) -> String {
        let mut data = b"savesync-game:".to_vec();
        data.extend_from_slice(game_key.as_bytes());
        hex::encode(hmac_sha256(&self.key, &data))
    }

    pub fn encrypt_deterministic(
        &self,
        plaintext: &[u8],
        content_hash: &[u8; 32],
    ) -> Result<Vec<u8>> {
        let mut nonce_input = b"savesync-nonce:".to_vec();
        nonce_input.extend_from_slice(content_hash);
        let nonce_bytes = hmac_sha256(&self.key, &nonce_input);
        let nonce = &nonce_bytes[..NONCE_LEN];
        self.encrypt_with_nonce(plaintext, nonce, content_hash)
    }

    pub fn decrypt_deterministic(
        &self,
        ciphertext: &[u8],
        content_hash: &[u8; 32],
    ) -> Result<Vec<u8>> {
        self.decrypt_with_nonce(ciphertext, content_hash)
    }

    pub fn encrypt_random(&self, plaintext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        let mut nonce = [0u8; NONCE_LEN];
        OsRng.fill_bytes(&mut nonce);
        self.encrypt_with_nonce(plaintext, &nonce, aad)
    }

    pub fn decrypt_random(&self, ciphertext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        self.decrypt_with_nonce(ciphertext, aad)
    }

    fn encrypt_with_nonce(&self, plaintext: &[u8], nonce: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        if nonce.len() != NONCE_LEN {
            return Err(Error::crypto("invalid nonce length"));
        }
        let cipher = XChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|_| Error::crypto("invalid key"))?;
        let sealed = cipher
            .encrypt(
                XNonce::from_slice(nonce),
                Payload {
                    msg: plaintext,
                    aad,
                },
            )
            .map_err(|_| Error::crypto("encryption failed"))?;
        let mut out = Vec::with_capacity(1 + NONCE_LEN + sealed.len());
        out.push(VERSION);
        out.extend_from_slice(nonce);
        out.extend_from_slice(&sealed);
        Ok(out)
    }

    fn decrypt_with_nonce(&self, ciphertext: &[u8], aad: &[u8]) -> Result<Vec<u8>> {
        if ciphertext.len() < 1 + NONCE_LEN + 16 {
            return Err(Error::crypto("ciphertext too short"));
        }
        if ciphertext[0] != VERSION {
            return Err(Error::crypto(format!(
                "unsupported ciphertext version {}",
                ciphertext[0]
            )));
        }
        let nonce = &ciphertext[1..1 + NONCE_LEN];
        let body = &ciphertext[1 + NONCE_LEN..];
        let cipher = XChaCha20Poly1305::new_from_slice(&self.key)
            .map_err(|_| Error::crypto("invalid key"))?;
        cipher
            .decrypt(XNonce::from_slice(nonce), Payload { msg: body, aad })
            .map_err(|_| Error::crypto("decryption failed (wrong key or corrupted data)"))
    }
}

pub fn zstd_compress(data: &[u8]) -> Result<Vec<u8>> {
    zstd::stream::encode_all(std::io::Cursor::new(data), 3)
        .map_err(|e| Error::crypto(format!("compression failed: {e}")))
}

pub fn zstd_decompress(data: &[u8]) -> Result<Vec<u8>> {
    zstd::stream::decode_all(std::io::Cursor::new(data))
        .map_err(|e| Error::crypto(format!("decompression failed: {e}")))
}

/// Stable, opaque content identity. It depends only on the plaintext hash and the
/// user's key, so identical files deduplicate across games, snapshots and devices.
pub fn content_blob_id(key: &CryptoKey, sha256_hex: &str) -> Result<String> {
    let hash =
        hex::decode(sha256_hex).map_err(|e| Error::crypto(format!("invalid content hash: {e}")))?;
    if hash.len() != 32 {
        return Err(Error::crypto("content hash must be 32 bytes"));
    }
    let mut data = b"savesync-content:".to_vec();
    data.extend_from_slice(&hash);
    Ok(hex::encode(hmac_sha256(&key.key, &data)))
}

/// Encrypt a content blob. `blob_id` is derived from the plaintext hash, not the
/// ciphertext, so compression differences across clients cannot defeat dedupe.
pub fn encode_content_blob(
    key: &CryptoKey,
    plaintext: &[u8],
    compress: bool,
) -> Result<(String, Vec<u8>, String)> {
    let hash = Sha256::digest(plaintext);
    let sha256 = hex::encode(hash);
    let codec = if compress { CODEC_ZSTD } else { CODEC_NONE };
    let payload = if compress {
        zstd_compress(plaintext)?
    } else {
        plaintext.to_vec()
    };
    let mut aad = hash.to_vec();
    aad.push(codec);

    let mut nonce_input = b"savesync-content-nonce:".to_vec();
    nonce_input.extend_from_slice(&hash);
    nonce_input.push(codec);
    let nonce_bytes = hmac_sha256(&key.key, &nonce_input);
    let nonce = &nonce_bytes[..NONCE_LEN];

    let cipher =
        XChaCha20Poly1305::new_from_slice(&key.key).map_err(|_| Error::crypto("invalid key"))?;
    let sealed = cipher
        .encrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: &payload,
                aad: &aad,
            },
        )
        .map_err(|_| Error::crypto("encryption failed"))?;

    let mut out = Vec::with_capacity(2 + NONCE_LEN + sealed.len());
    out.push(VERSION);
    out.push(codec);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&sealed);
    let blob_id = content_blob_id(key, &sha256)?;
    Ok((blob_id, out, sha256))
}

/// Decrypt a content blob and verify the plaintext hash.
pub fn decode_content_blob(
    key: &CryptoKey,
    ciphertext: &[u8],
    expected_sha256: &str,
) -> Result<Vec<u8>> {
    let hash = hex::decode(expected_sha256)
        .map_err(|e| Error::crypto(format!("invalid content hash: {e}")))?;
    if hash.len() != 32 {
        return Err(Error::crypto("content hash must be 32 bytes"));
    }
    if ciphertext.len() < 2 + NONCE_LEN + 16 {
        return Err(Error::crypto("ciphertext too short"));
    }
    if ciphertext[0] != VERSION {
        return Err(Error::crypto(format!(
            "unsupported ciphertext version {}",
            ciphertext[0]
        )));
    }
    let codec = ciphertext[1];
    let nonce = &ciphertext[2..2 + NONCE_LEN];
    let body = &ciphertext[2 + NONCE_LEN..];
    let mut aad = hash.clone();
    aad.push(codec);
    let cipher =
        XChaCha20Poly1305::new_from_slice(&key.key).map_err(|_| Error::crypto("invalid key"))?;
    let payload = cipher
        .decrypt(
            XNonce::from_slice(nonce),
            Payload {
                msg: body,
                aad: &aad,
            },
        )
        .map_err(|_| Error::crypto("decryption failed (wrong key or corrupted data)"))?;
    let plaintext = match codec {
        CODEC_NONE => payload,
        CODEC_ZSTD => zstd_decompress(&payload)?,
        other => return Err(Error::crypto(format!("unsupported content codec {other}"))),
    };
    let actual = Sha256::digest(&plaintext);
    if actual.as_slice() != hash.as_slice() {
        return Err(Error::crypto("content hash mismatch after decryption"));
    }
    Ok(plaintext)
}

pub fn encode_manifest_blob(key: &CryptoKey, json: &[u8], game_id: &str) -> Result<Vec<u8>> {
    let mut aad = b"savesync-manifest-v1:".to_vec();
    aad.extend_from_slice(game_id.as_bytes());
    key.encrypt_random(json, &aad)
}

pub fn decode_manifest_blob(key: &CryptoKey, ciphertext: &[u8], game_id: &str) -> Result<Vec<u8>> {
    let mut aad = b"savesync-manifest-v1:".to_vec();
    aad.extend_from_slice(game_id.as_bytes());
    key.decrypt_random(ciphertext, &aad)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip_deterministic() {
        let (params, key) = CryptoKey::new_params("correct horse battery staple").unwrap();
        assert!(key.verify(&params));
        let plaintext = b"hello save data";
        let hash: [u8; 32] = Sha256::digest(plaintext).into();
        let a = key.encrypt_deterministic(plaintext, &hash).unwrap();
        let b = key.encrypt_deterministic(plaintext, &hash).unwrap();
        assert_eq!(a, b);
        assert_eq!(key.decrypt_deterministic(&a, &hash).unwrap(), plaintext);
    }

    #[test]
    fn content_blob_id_is_stable_across_codecs() {
        let (_, key) = CryptoKey::new_params("dedupe-pass").unwrap();
        let (id_plain, cipher_plain, sha_plain) =
            encode_content_blob(&key, b"same save bytes", false).unwrap();
        let (id_zstd, cipher_zstd, sha_zstd) =
            encode_content_blob(&key, b"same save bytes", true).unwrap();
        assert_eq!(id_plain, id_zstd);
        assert_eq!(sha_plain, sha_zstd);
        assert_eq!(
            decode_content_blob(&key, &cipher_plain, &sha_plain).unwrap(),
            b"same save bytes"
        );
        assert_eq!(
            decode_content_blob(&key, &cipher_zstd, &sha_zstd).unwrap(),
            b"same save bytes"
        );
        let (_, other) = CryptoKey::new_params("other-pass").unwrap();
        let (id_other, _, _) = encode_content_blob(&other, b"same save bytes", false).unwrap();
        assert_ne!(id_plain, id_other);
    }

    #[test]
    fn wrong_key_fails() {
        let (_, key) = CryptoKey::new_params("one").unwrap();
        let (_, other) = CryptoKey::new_params("two").unwrap();
        let hash: [u8; 32] = Sha256::digest(b"x").into();
        let cipher = key.encrypt_deterministic(b"x", &hash).unwrap();
        assert!(other.decrypt_deterministic(&cipher, &hash).is_err());
    }
}
