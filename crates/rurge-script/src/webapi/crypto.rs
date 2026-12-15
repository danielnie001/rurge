//! The `crypto` calls a script may make (phase 5 M4 design 8.4, M4-D31), all
//! on `ring`: random bytes, the four digests, HMAC and AES-GCM.

use std::fmt;

use ring::aead;
use ring::digest;
use ring::hmac;
use ring::rand::{SecureRandom, SystemRandom};

use super::WebApiError;

/// The most bytes one `crypto.getRandomValues` call may fill: the quota the
/// WebCrypto specification states (design 8.4).
pub const RANDOM_MAX_BYTES: usize = 65536;

/// `crypto.getRandomValues`: fill `buf` from the system random source, or a
/// `QuotaExceededError` when it asks for more than `RANDOM_MAX_BYTES`.
pub fn get_random_values(buf: &mut [u8]) -> Result<(), WebApiError> {
    if buf.len() > RANDOM_MAX_BYTES {
        return Err(WebApiError::QuotaExceeded);
    }
    SystemRandom::new()
        .fill(buf)
        .map_err(|_| WebApiError::Operation("the system random source failed".to_string()))
}

/// The digests `crypto.subtle.digest` and HMAC take (design 8.4).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum HashAlgorithm {
    Sha1,
    Sha256,
    Sha384,
    Sha512,
}

impl HashAlgorithm {
    /// The algorithm a script named, case-insensitively, or a
    /// `NotSupportedError` for any other name.
    pub fn parse(name: &str) -> Result<Self, WebApiError> {
        match name.to_ascii_uppercase().as_str() {
            "SHA-1" => Ok(HashAlgorithm::Sha1),
            "SHA-256" => Ok(HashAlgorithm::Sha256),
            "SHA-384" => Ok(HashAlgorithm::Sha384),
            "SHA-512" => Ok(HashAlgorithm::Sha512),
            _ => Err(WebApiError::NotSupported(
                "unsupported hash algorithm".to_string(),
            )),
        }
    }

    /// The `ring` digest algorithm behind it.
    fn ring(self) -> &'static digest::Algorithm {
        match self {
            HashAlgorithm::Sha1 => &digest::SHA1_FOR_LEGACY_USE_ONLY,
            HashAlgorithm::Sha256 => &digest::SHA256,
            HashAlgorithm::Sha384 => &digest::SHA384,
            HashAlgorithm::Sha512 => &digest::SHA512,
        }
    }

    /// The `ring` HMAC algorithm behind it.
    fn hmac(self) -> hmac::Algorithm {
        match self {
            HashAlgorithm::Sha1 => hmac::HMAC_SHA1_FOR_LEGACY_USE_ONLY,
            HashAlgorithm::Sha256 => hmac::HMAC_SHA256,
            HashAlgorithm::Sha384 => hmac::HMAC_SHA384,
            HashAlgorithm::Sha512 => hmac::HMAC_SHA512,
        }
    }
}

/// `crypto.subtle.digest`: the digest of `data`.
pub fn digest(alg: HashAlgorithm, data: &[u8]) -> Vec<u8> {
    digest::digest(alg.ring(), data).as_ref().to_vec()
}

/// An HMAC key (design 8.4). `Debug` prints the algorithm only: the key may be
/// a credential.
pub struct HmacKey {
    inner: hmac::Key,
    alg: HashAlgorithm,
}

impl HmacKey {
    /// Import `raw` bytes as a key for `alg`.
    pub fn import_raw(alg: HashAlgorithm, raw: &[u8]) -> Self {
        HmacKey {
            inner: hmac::Key::new(alg.hmac(), raw),
            alg,
        }
    }

    /// The algorithm this key signs with.
    pub fn algorithm(&self) -> HashAlgorithm {
        self.alg
    }

    /// The signature over `data`.
    pub fn sign(&self, data: &[u8]) -> Vec<u8> {
        hmac::sign(&self.inner, data).as_ref().to_vec()
    }

    /// Whether `sig` is `data`'s signature, compared in constant time.
    pub fn verify(&self, sig: &[u8], data: &[u8]) -> bool {
        hmac::verify(&self.inner, data, sig).is_ok()
    }
}

impl fmt::Debug for HmacKey {
    /// The algorithm only, never the key's bytes (phase 5 design 11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("HmacKey").field("alg", &self.alg).finish()
    }
}

/// An AES-GCM key (design 8.4). `Debug` prints the key's size only.
pub struct AesGcmKey {
    inner: aead::LessSafeKey,
    bits: u16,
}

impl AesGcmKey {
    /// Import a 16-byte key as AES-128-GCM or a 32-byte one as AES-256-GCM;
    /// 24 bytes (AES-192-GCM) is a `NotSupportedError` and any other length a
    /// `DataError` (design 8.4).
    pub fn import_raw(raw: &[u8]) -> Result<Self, WebApiError> {
        let bits = match raw.len() {
            16 => 128,
            32 => 256,
            24 => {
                return Err(WebApiError::NotSupported(
                    "AES-192-GCM is not supported".to_string(),
                ));
            }
            _ => {
                return Err(WebApiError::Data(
                    "AES-GCM key must be 16 or 32 bytes".to_string(),
                ));
            }
        };
        let algorithm = if bits == 128 {
            &aead::AES_128_GCM
        } else {
            &aead::AES_256_GCM
        };
        let unbound = aead::UnboundKey::new(algorithm, raw)
            .map_err(|_| WebApiError::Data("invalid AES-GCM key".to_string()))?;
        Ok(AesGcmKey {
            inner: aead::LessSafeKey::new(unbound),
            bits,
        })
    }

    /// 128 or 256.
    pub fn key_bits(&self) -> u16 {
        self.bits
    }

    /// The ciphertext with its authentication tag appended.
    pub fn encrypt(
        &self,
        iv: &[u8],
        aad: &[u8],
        plaintext: &[u8],
        tag_bits: Option<u32>,
    ) -> Result<Vec<u8>, WebApiError> {
        let nonce = nonce_of(iv)?;
        validate_tag_bits(tag_bits)?;
        let mut in_out = plaintext.to_vec();
        self.inner
            .seal_in_place_append_tag(nonce, aead::Aad::from(aad), &mut in_out)
            .map_err(|_| WebApiError::Operation("AES-GCM encryption failed".to_string()))?;
        Ok(in_out)
    }

    /// The plaintext of a ciphertext whose tag is still attached, or an
    /// `OperationError` when the tag does not match.
    pub fn decrypt(
        &self,
        iv: &[u8],
        aad: &[u8],
        ciphertext_and_tag: &[u8],
        tag_bits: Option<u32>,
    ) -> Result<Vec<u8>, WebApiError> {
        let nonce = nonce_of(iv)?;
        validate_tag_bits(tag_bits)?;
        let mut in_out = ciphertext_and_tag.to_vec();
        let plaintext = self
            .inner
            .open_in_place(nonce, aead::Aad::from(aad), &mut in_out)
            .map_err(|_| WebApiError::Operation("AES-GCM decryption failed".to_string()))?;
        Ok(plaintext.to_vec())
    }
}

/// The 96-bit nonce `ring::aead` takes; any other IV length is a
/// `NotSupportedError` (design 8.4).
fn nonce_of(iv: &[u8]) -> Result<aead::Nonce, WebApiError> {
    if iv.len() != aead::NONCE_LEN {
        return Err(WebApiError::NotSupported(
            "only 12-byte (96-bit) IV is supported".to_string(),
        ));
    }
    aead::Nonce::try_assume_unique_for_key(iv)
        .map_err(|_| WebApiError::NotSupported("only 12-byte (96-bit) IV is supported".to_string()))
}

/// The tag lengths the WebCrypto API accepts: only the full 128-bit tag is
/// supported here, the shorter ones are a `NotSupportedError` and a value that
/// is not a tag length at all an `OperationError` (design 8.4).
fn validate_tag_bits(tag_bits: Option<u32>) -> Result<(), WebApiError> {
    match tag_bits {
        None | Some(128) => Ok(()),
        Some(32 | 64 | 96 | 104 | 112 | 120) => Err(WebApiError::NotSupported(
            "only a 128-bit authentication tag is supported".to_string(),
        )),
        Some(_) => Err(WebApiError::Operation(
            "invalid AES-GCM tag length".to_string(),
        )),
    }
}

impl fmt::Debug for AesGcmKey {
    /// The key's size only, never its bytes (phase 5 design 11).
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("AesGcmKey")
            .field("bits", &self.bits)
            .finish()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Hex, so that the vectors below read as the RFC and NIST print them.
    fn hex(bytes: &[u8]) -> String {
        let mut out = String::with_capacity(bytes.len() * 2);
        for byte in bytes {
            out.push_str(&format!("{byte:02x}"));
        }
        out
    }

    #[test]
    fn get_random_values_fills_buffer_and_enforces_65536_quota() {
        assert_eq!(RANDOM_MAX_BYTES, 65536);
        let mut none: [u8; 0] = [];
        assert_eq!(get_random_values(&mut none), Ok(()));
        let mut first = [0u8; 32];
        assert_eq!(get_random_values(&mut first), Ok(()));
        assert!(first.iter().any(|byte| *byte != 0));
        let mut second = [0u8; 32];
        assert_eq!(get_random_values(&mut second), Ok(()));
        assert_ne!(first, second);
        let mut full = vec![0u8; RANDOM_MAX_BYTES];
        assert_eq!(get_random_values(&mut full), Ok(()));
        assert!(full.iter().any(|byte| *byte != 0));
        let mut over = vec![0u8; RANDOM_MAX_BYTES + 1];
        assert_eq!(
            get_random_values(&mut over),
            Err(WebApiError::QuotaExceeded)
        );
    }

    #[test]
    fn digest_matches_standard_rfc_vectors_for_sha1_256_384_512() {
        // RFC 3174 (SHA-1) and the NIST examples for the SHA-2 family.
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha1, b"")),
            "da39a3ee5e6b4b0d3255bfef95601890afd80709"
        );
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha1, b"abc")),
            "a9993e364706816aba3e25717850c26c9cd0d89d"
        );
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha256, b"")),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha256, b"abc")),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha384, b"")),
            "38b060a751ac96384cd9327eb1b1e36a21fdb71114be07434c0cc7bf63f6e1da274edebfe76f65fbd51ad2f14898b95b"
        );
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha384, b"abc")),
            "cb00753f45a35e8bb5a03d699ac65007272c32ab0eded1631a8b605a43ff5bed8086072ba1e7cc2358baeca134c825a7"
        );
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha512, b"")),
            "cf83e1357eefb8bdf1542850d66d8007d620e4050b5715dc83f4a921d36ce9ce47d0d13c5d85f2b0ff8318d2877eec2f63b931bd47417a81a538327af927da3e"
        );
        assert_eq!(
            hex(&digest(HashAlgorithm::Sha512, b"abc")),
            "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f"
        );
        assert_eq!(digest(HashAlgorithm::Sha1, b"").len(), 20);
        assert_eq!(digest(HashAlgorithm::Sha256, b"").len(), 32);
        assert_eq!(digest(HashAlgorithm::Sha384, b"").len(), 48);
        assert_eq!(digest(HashAlgorithm::Sha512, b"").len(), 64);

        assert_eq!(HashAlgorithm::parse("SHA-1"), Ok(HashAlgorithm::Sha1));
        assert_eq!(HashAlgorithm::parse("sha-256"), Ok(HashAlgorithm::Sha256));
        assert_eq!(HashAlgorithm::parse("Sha-384"), Ok(HashAlgorithm::Sha384));
        assert_eq!(HashAlgorithm::parse("SHA-512"), Ok(HashAlgorithm::Sha512));
        for name in ["MD5", "SHA256", "SHA-224", "", "sha-2"] {
            match HashAlgorithm::parse(name) {
                Err(WebApiError::NotSupported(message)) => {
                    assert_eq!(message, "unsupported hash algorithm", "{name:?}");
                }
                other => panic!("{name:?} was not rejected: {other:?}"),
            }
        }
    }

    #[test]
    fn hmac_sign_and_verify_detects_tampering() {
        let key = HmacKey::import_raw(HashAlgorithm::Sha256, b"Jefe");
        let data = b"what do ya want for nothing?";
        let signature = key.sign(data);
        assert_eq!(
            hex(&signature),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        assert_eq!(key.algorithm(), HashAlgorithm::Sha256);
        assert!(key.verify(&signature, data));
        let mut tampered = signature.clone();
        tampered[0] ^= 0x01;
        assert!(!key.verify(&tampered, data));
        assert!(!key.verify(&signature, b"another message"));
        assert!(!key.verify(&signature[..16], data));

        // RFC 2202 case 2 and the other two SHA-2 sizes of RFC 4231 case 2.
        assert_eq!(
            hex(&HmacKey::import_raw(HashAlgorithm::Sha1, b"Jefe").sign(data)),
            "effcdf6ae5eb2fa2d27416d5f184df9c259a7c79"
        );
        assert_eq!(
            hex(&HmacKey::import_raw(HashAlgorithm::Sha384, b"Jefe").sign(data)),
            "af45d2e376484031617f78d2b58a6b1b9c7ef464f5a01b47e42ec3736322445e8e2240ca5e69e2c78b3239ecfab21649"
        );
        assert_eq!(
            hex(&HmacKey::import_raw(HashAlgorithm::Sha512, b"Jefe").sign(data)),
            "164b7a7bfcf819e2e395fbe73b56e0a387bd64222e831fd610270cd7ea2505549758bf75c05a994a6d034f65f8f0e6fdcaeab1a34d4a6b4b636e070a38bce737"
        );

        // The key may be a credential, so `Debug` prints the algorithm only.
        let secret = HmacKey::import_raw(HashAlgorithm::Sha256, b"S3CR3T key bytes");
        let shown = format!("{secret:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(shown.contains("Sha256"), "{shown}");
    }

    #[test]
    fn aes_gcm_128_and_256_roundtrip_with_aad_and_rejects_bad_tag() {
        // NIST GCM test case 2: a zero key, a zero IV and 16 zero bytes.
        let key = AesGcmKey::import_raw(&[0u8; 16]).expect("AES-128 key");
        assert_eq!(key.key_bits(), 128);
        let sealed = key
            .encrypt(&[0u8; 12], b"", &[0u8; 16], None)
            .expect("encrypt");
        assert_eq!(
            hex(&sealed),
            "0388dace60b6a392f328c2b971b2fe78ab6e47d42cec13bdf53a67b21257bddf"
        );
        assert_eq!(
            key.decrypt(&[0u8; 12], b"", &sealed, None)
                .expect("decrypt"),
            vec![0u8; 16]
        );
        // NIST GCM test case 1: the tag of an empty message.
        assert_eq!(
            hex(&key
                .encrypt(&[0u8; 12], b"", b"", Some(128))
                .expect("encrypt")),
            "58e2fccefa7e3061367f1d57a4e7455a"
        );
        // NIST GCM test case 13: the same for a 256-bit key.
        let key256 = AesGcmKey::import_raw(&[0u8; 32]).expect("AES-256 key");
        assert_eq!(key256.key_bits(), 256);
        assert_eq!(
            hex(&key256.encrypt(&[0u8; 12], b"", b"", None).expect("encrypt")),
            "530f8afbc74536b9a963b4f1c4cb738b"
        );

        // A roundtrip with a key, an IV, an AAD and a body that are all real.
        let key = AesGcmKey::import_raw(b"S3CR3T0123456789").expect("AES-128 key");
        let iv = b"0123456789ab";
        let aad = b"phase5-m4a";
        let plaintext = b"the message a script keeps";
        let sealed = key.encrypt(iv, aad, plaintext, Some(128)).expect("encrypt");
        assert_eq!(sealed.len(), plaintext.len() + 16);
        assert_eq!(
            key.decrypt(iv, aad, &sealed, None).expect("decrypt"),
            plaintext.to_vec()
        );
        for (bad_iv, bad_aad) in [
            (iv.as_slice(), b"other aad".as_slice()),
            (b"0123456789ac".as_slice(), aad.as_slice()),
            (iv.as_slice(), b"".as_slice()),
        ] {
            assert_eq!(
                key.decrypt(bad_iv, bad_aad, &sealed, None),
                Err(WebApiError::Operation(
                    "AES-GCM decryption failed".to_string()
                ))
            );
        }
        let mut tampered = sealed.clone();
        tampered[0] ^= 0x01;
        assert_eq!(
            key.decrypt(iv, aad, &tampered, None),
            Err(WebApiError::Operation(
                "AES-GCM decryption failed".to_string()
            ))
        );
        assert_eq!(
            key.decrypt(iv, aad, &sealed[..sealed.len() - 1], None),
            Err(WebApiError::Operation(
                "AES-GCM decryption failed".to_string()
            ))
        );

        // The key's bytes never reach a `Debug`.
        let shown = format!("{key:?}");
        assert!(!shown.contains("S3CR3T"), "{shown}");
        assert!(shown.contains("128"), "{shown}");
    }

    #[test]
    fn aes_gcm_rejects_192_bit_key_bad_key_len_non_12_iv_and_unsupported_tag_bits() {
        match AesGcmKey::import_raw(&[0u8; 24]) {
            Err(WebApiError::NotSupported(message)) => {
                assert_eq!(message, "AES-192-GCM is not supported");
            }
            other => panic!("{other:?}"),
        }
        for length in [0usize, 1, 15, 17, 31, 33] {
            let raw = vec![0u8; length];
            match AesGcmKey::import_raw(&raw) {
                Err(WebApiError::Data(message)) => {
                    assert_eq!(message, "AES-GCM key must be 16 or 32 bytes");
                }
                other => panic!("{length}: {other:?}"),
            }
        }
        let key = AesGcmKey::import_raw(&[0u8; 16]).expect("AES-128 key");
        for iv_length in [0usize, 8, 11, 13, 16] {
            let iv = vec![0u8; iv_length];
            match key.encrypt(&iv, b"", b"x", None) {
                Err(WebApiError::NotSupported(message)) => {
                    assert_eq!(message, "only 12-byte (96-bit) IV is supported");
                }
                other => panic!("{iv_length}: {other:?}"),
            }
        }
        let sealed = key.encrypt(&[0u8; 12], b"", b"x", None).expect("encrypt");
        match key.decrypt(&[0u8; 16], b"", &sealed, None) {
            Err(WebApiError::NotSupported(message)) => {
                assert_eq!(message, "only 12-byte (96-bit) IV is supported");
            }
            other => panic!("{other:?}"),
        }
        for tag_bits in [32u32, 64, 96, 104, 112, 120] {
            match key.encrypt(&[0u8; 12], b"", b"x", Some(tag_bits)) {
                Err(WebApiError::NotSupported(message)) => {
                    assert_eq!(message, "only a 128-bit authentication tag is supported");
                }
                other => panic!("{tag_bits}: {other:?}"),
            }
        }
        for tag_bits in [0u32, 77, 127, 129] {
            match key.encrypt(&[0u8; 12], b"", b"x", Some(tag_bits)) {
                Err(WebApiError::Operation(message)) => {
                    assert_eq!(message, "invalid AES-GCM tag length");
                }
                other => panic!("{tag_bits}: {other:?}"),
            }
        }
        assert!(key.encrypt(&[0u8; 12], b"", b"x", Some(128)).is_ok());
        assert!(key.encrypt(&[0u8; 12], b"", b"x", None).is_ok());
    }
}
