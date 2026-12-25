// SPDX-License-Identifier: MIT
//! Ed25519 key generation, offline detached signing, and trust-root verification.

use std::env;
use std::fmt;
use std::fs;
use std::path::Path;

use ring::rand::SystemRandom;
use ring::signature::{ED25519, Ed25519KeyPair, KeyPair, UnparsedPublicKey};

use crate::error::UpdateError;

/// Default compiled-in 32-byte Ed25519 production trust public key (64 lowercase hex characters).
///
/// Release builds rotate this constant when cutting a new offline signing root; integration tests
/// and local sandboxes inject an ephemeral [`TrustRoot`] via [`TrustRoot::from_public_key_hex`] or
/// `--trust-public-key-hex`. Remote payloads can never override or downgrade this trust root.
pub const DEFAULT_TRUST_PUBLIC_KEY_HEX: &str =
    "0081c8905f5bac19d87987057c57325ee496e79a2334e484ef7a866319832881";

/// Environment variable read by `sign` and `build-release` when `--secret-key-file` is omitted.
pub const SIGNING_KEY_ENV_VAR: &str = "NODU_UPDATE_SIGNING_KEY_HEX";

const ED25519_PUBLIC_KEY_BYTES: usize = 32;
const ED25519_SIGNATURE_BYTES: usize = 64;
const DEFAULT_TRUST_PUBLIC_KEY_BYTES: [u8; ED25519_PUBLIC_KEY_BYTES] =
    decode_hex_32_const(DEFAULT_TRUST_PUBLIC_KEY_HEX);

const fn decode_hex_32_const(hex: &str) -> [u8; ED25519_PUBLIC_KEY_BYTES] {
    let raw = hex.as_bytes();
    assert!(
        raw.len() == ED25519_PUBLIC_KEY_BYTES * 2,
        "DEFAULT_TRUST_PUBLIC_KEY_HEX must be 64 hex chars"
    );
    let mut out = [0u8; ED25519_PUBLIC_KEY_BYTES];
    let mut idx = 0;
    while idx < ED25519_PUBLIC_KEY_BYTES {
        let Some(hi) = decode_nibble(raw[idx * 2]) else {
            panic!("invalid hex char in DEFAULT_TRUST_PUBLIC_KEY_HEX");
        };
        let Some(lo) = decode_nibble(raw[idx * 2 + 1]) else {
            panic!("invalid hex char in DEFAULT_TRUST_PUBLIC_KEY_HEX");
        };
        out[idx] = (hi << 4) | lo;
        idx += 1;
    }
    out
}

/// Freshly generated Ed25519 keypair encoded as lowercase hexadecimal strings.
#[derive(Clone, PartialEq, Eq)]
pub struct GeneratedKeyPair {
    /// 32-byte Ed25519 public key encoded as 64 lowercase hex characters.
    pub public_key_hex: String,
    /// PKCS#8 v1v2 Ed25519 secret key document encoded as lowercase hex characters.
    pub secret_pkcs8_hex: String,
}

impl fmt::Debug for GeneratedKeyPair {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("GeneratedKeyPair")
            .field("public_key_hex", &self.public_key_hex)
            .field("secret_pkcs8_hex", &"[REDACTED]")
            .finish()
    }
}

/// Generates a new random Ed25519 keypair suitable for offline release signing.
///
/// # Errors
///
/// Returns [`UpdateError::InvalidArgument`] if OS CSPRNG entropy is unavailable.
pub fn keygen() -> Result<GeneratedKeyPair, UpdateError> {
    let rng = SystemRandom::new();
    let pkcs8 = Ed25519KeyPair::generate_pkcs8(&rng).map_err(|_| UpdateError::InvalidArgument {
        message: "failed to generate Ed25519 PKCS#8 keypair from system RNG".to_owned(),
    })?;
    let key_pair =
        Ed25519KeyPair::from_pkcs8(pkcs8.as_ref()).map_err(|_| UpdateError::InvalidArgument {
            message: "generated PKCS#8 document failed self-parse".to_owned(),
        })?;
    Ok(GeneratedKeyPair {
        public_key_hex: encode_hex_lower(key_pair.public_key().as_ref()),
        secret_pkcs8_hex: encode_hex_lower(pkcs8.as_ref()),
    })
}

/// Offline Ed25519 signing key loaded from PKCS#8 hex material.
pub struct SigningKey {
    key_pair: Ed25519KeyPair,
    public_key_hex: String,
}

impl fmt::Debug for SigningKey {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.debug_struct("SigningKey")
            .field("public_key_hex", &self.public_key_hex)
            .field("key_pair", &"[REDACTED]")
            .finish()
    }
}

impl SigningKey {
    /// Parses a hex-encoded PKCS#8 Ed25519 secret key document (whitespace-trimmed).
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::InvalidArgument`] if the hex string or PKCS#8 structure is invalid.
    pub fn from_pkcs8_hex(secret_pkcs8_hex: &str) -> Result<Self, UpdateError> {
        let trimmed = secret_pkcs8_hex.trim();
        if trimmed.is_empty() {
            return Err(UpdateError::InvalidArgument {
                message: "Ed25519 secret key hex must not be empty".to_owned(),
            });
        }
        let pkcs8_bytes = decode_hex(trimmed).map_err(|reason| UpdateError::InvalidArgument {
            message: format!("invalid Ed25519 secret key hex: {reason}"),
        })?;
        let key_pair =
            Ed25519KeyPair::from_pkcs8(&pkcs8_bytes).map_err(|_| UpdateError::InvalidArgument {
                message: "invalid Ed25519 PKCS#8 key document".to_owned(),
            })?;
        let public_key_hex = encode_hex_lower(key_pair.public_key().as_ref());
        Ok(Self {
            key_pair,
            public_key_hex,
        })
    }

    /// Loads a hex-encoded PKCS#8 Ed25519 secret key from `path`.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::Io`], [`UpdateError::PermissionDenied`], or [`UpdateError::InvalidArgument`].
    pub fn from_file(path: &Path) -> Result<Self, UpdateError> {
        let raw = fs::read_to_string(path)
            .map_err(|err| UpdateError::from_io("reading signing key file", path, err))?;
        Self::from_pkcs8_hex(&raw)
    }

    /// Loads a signing key from `secret_key_file` if provided, otherwise falls back to [`SIGNING_KEY_ENV_VAR`].
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::InvalidArgument`] if neither source provides a valid key.
    pub fn from_file_or_env(secret_key_file: Option<&Path>) -> Result<Self, UpdateError> {
        if let Some(path) = secret_key_file {
            return Self::from_file(path);
        }
        match env::var(SIGNING_KEY_ENV_VAR) {
            Ok(val) if !val.trim().is_empty() => Self::from_pkcs8_hex(&val),
            _ => Err(UpdateError::InvalidArgument {
                message: format!(
                    "missing signing key: pass --secret-key-file <path> or set {SIGNING_KEY_ENV_VAR}"
                ),
            }),
        }
    }

    /// Returns the 64-character lowercase hex Ed25519 public key corresponding to this signing key.
    #[must_use]
    pub fn public_key_hex(&self) -> &str {
        &self.public_key_hex
    }

    /// Signs `payload` and returns the 64-byte detached Ed25519 signature as 128 lowercase hex characters.
    #[must_use]
    pub fn sign_detached_hex(&self, payload: &[u8]) -> String {
        let sig = self.key_pair.sign(payload);
        encode_hex_lower(sig.as_ref())
    }
}

/// Pinned 32-byte Ed25519 verification root used to authenticate remote indices and manifests.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct TrustRoot {
    public_key_bytes: [u8; ED25519_PUBLIC_KEY_BYTES],
}

impl Default for TrustRoot {
    fn default() -> Self {
        Self::production_default()
    }
}

impl TrustRoot {
    /// Returns the compiled-in production [`DEFAULT_TRUST_PUBLIC_KEY_HEX`] trust root.
    #[must_use]
    pub const fn production_default() -> Self {
        Self {
            public_key_bytes: DEFAULT_TRUST_PUBLIC_KEY_BYTES,
        }
    }

    /// Parses an explicit 32-byte Ed25519 public key from 64 hex characters (whitespace-trimmed).
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::InvalidArgument`] if `public_key_hex` is not 64 valid hex characters.
    pub fn from_public_key_hex(public_key_hex: &str) -> Result<Self, UpdateError> {
        let bytes = decode_hex_exact::<ED25519_PUBLIC_KEY_BYTES>(public_key_hex.trim()).map_err(
            |reason| UpdateError::InvalidArgument {
                message: format!("invalid Ed25519 trust public key hex: {reason}"),
            },
        )?;
        Ok(Self {
            public_key_bytes: bytes,
        })
    }

    /// Returns the 32-byte public key encoded as 64 lowercase hexadecimal characters.
    #[must_use]
    pub fn public_key_hex(&self) -> String {
        encode_hex_lower(&self.public_key_bytes)
    }

    /// Verifies a detached 128-hex-character Ed25519 signature over the raw `payload` bytes.
    ///
    /// Always run this check on raw downloaded bytes before parsing JSON metadata.
    ///
    /// # Errors
    ///
    /// Returns [`UpdateError::SignatureInvalid`] if `signature_hex` is malformed or cryptographic
    /// verification against this trust root fails.
    pub fn verify_detached_hex(
        &self,
        payload: &[u8],
        signature_hex: &str,
        context: &str,
    ) -> Result<(), UpdateError> {
        let sig_bytes =
            decode_hex_exact::<ED25519_SIGNATURE_BYTES>(signature_hex.trim()).map_err(|_| {
                UpdateError::SignatureInvalid {
                    context: context.to_owned(),
                }
            })?;
        let verifier = UnparsedPublicKey::new(&ED25519, self.public_key_bytes);
        verifier
            .verify(payload, &sig_bytes)
            .map_err(|_| UpdateError::SignatureInvalid {
                context: context.to_owned(),
            })
    }
}

/// Encodes `bytes` as lowercase hexadecimal text.
#[must_use]
pub(crate) fn encode_hex_lower(bytes: &[u8]) -> String {
    const HEX: &[u8; 16] = b"0123456789abcdef";
    let mut out = String::with_capacity(bytes.len() * 2);
    for &b in bytes {
        out.push(char::from(HEX[usize::from(b >> 4)]));
        out.push(char::from(HEX[usize::from(b & 0x0f)]));
    }
    out
}

/// Decodes an even-length hexadecimal string into bytes.
pub(crate) fn decode_hex(hex: &str) -> Result<Vec<u8>, String> {
    if !hex.len().is_multiple_of(2) {
        return Err(format!("odd hex length {}", hex.len()));
    }
    let mut out = Vec::with_capacity(hex.len() / 2);
    let raw = hex.as_bytes();
    let mut idx = 0;
    while idx < raw.len() {
        let hi = decode_nibble(raw[idx])
            .ok_or_else(|| format!("invalid hex character at offset {idx}"))?;
        let lo = decode_nibble(raw[idx + 1])
            .ok_or_else(|| format!("invalid hex character at offset {}", idx + 1))?;
        out.push((hi << 4) | lo);
        idx += 2;
    }
    Ok(out)
}

/// Decodes a fixed-size hexadecimal string into `[u8; N]`.
pub(crate) fn decode_hex_exact<const N: usize>(hex: &str) -> Result<[u8; N], String> {
    if hex.len() != N * 2 {
        return Err(format!("expected {} hex chars, got {}", N * 2, hex.len()));
    }
    let vec = decode_hex(hex)?;
    vec.try_into()
        .map_err(|_| "unexpected decoded byte length".to_owned())
}

const fn decode_nibble(byte: u8) -> Option<u8> {
    match byte {
        b'0'..=b'9' => Some(byte - b'0'),
        b'a'..=b'f' => Some(byte - b'a' + 10),
        b'A'..=b'F' => Some(byte - b'A' + 10),
        _ => None,
    }
}
