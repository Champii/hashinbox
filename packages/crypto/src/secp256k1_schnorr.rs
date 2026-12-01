use std::fmt;

use error::bail;
use k256::{
    NonZeroScalar, Scalar,
    ecdsa::signature::hazmat::PrehashSigner as _,
    elliptic_curve::PrimeField as _,
    schnorr::{Signature, SigningKey},
};
use sha2::{Digest as _, Sha256};
use zeroize::Zeroize as _;

use crate::{Error, KEY_LENGTH, PrivateKey, SecretBytes};

/// A secp256k1 BIP-340 Schnorr key (Bitcoin Taproot). [`PrivateKey::from_bytes`]
/// is the untweaked key; [`Self::tweaked`] derives the BIP-341 output key.
/// k256 zeroizes it on drop; no `Clone` or Serde, and `Debug` is redacted.
pub struct Secp256k1Schnorr(SigningKey);

impl PrivateKey for Secp256k1Schnorr {
    /// A zero or out-of-range draw (probability ~2^-128) is an
    /// invalid argument error rather than a retry.
    fn generate() -> Result<Self, Error> {
        Self::from_bytes(crate::random_bytes()?.as_slice())
    }

    /// The length is checked because k256 accepts other lengths.
    fn from_bytes(bytes: &[u8]) -> Result<Self, Error> {
        let key = SigningKey::from_bytes(bytes)
            .ok()
            .filter(|_| bytes.len() == KEY_LENGTH);
        let Some(key) = key else {
            bail!(
                InvalidArgument,
                reason = "invalid_key",
                "secret key must be 32 valid bytes"
            );
        };
        Ok(Self(key))
    }

    /// The even-Y normalized secret: it imports to the same x-only key.
    fn to_bytes(&self) -> SecretBytes {
        let mut bytes = self.0.to_bytes();
        let secret = SecretBytes::new(&bytes[..]);
        bytes[..].zeroize();
        secret
    }

    /// BIP-340 Schnorr over a 32-byte digest: 64 bytes.
    fn sign(&self, message: &[u8]) -> Result<Vec<u8>, Error> {
        let signature: Signature = self
            .0
            .sign_prehash(&crate::digest(message)?)
            .map_err(|_| Error::internal("Schnorr signing failed").with_reason("signing"))?;
        Ok(signature.to_bytes().to_vec())
    }
}

impl Secp256k1Schnorr {
    /// The BIP-341 tweaked key: the secret plus
    /// `TapTweak(x-only key || merkle_root)`; `None` is a key-path-only output.
    ///
    /// # Errors
    ///
    /// An invalid argument when the tweak is out of range or yields zero
    /// (probability ~2^-128).
    pub fn tweaked(&self, merkle_root: Option<[u8; 32]>) -> Result<Self, Error> {
        let tag = Sha256::digest(b"TapTweak");
        let mut hasher = Sha256::new();
        hasher.update(tag);
        hasher.update(tag);
        hasher.update(self.x_only_public_key());
        if let Some(root) = merkle_root {
            hasher.update(root);
        }
        let hash = hasher.finalize();
        let scalar: Option<NonZeroScalar> = Option::<Scalar>::from(Scalar::from_repr(hash))
            .and_then(|tweak| {
                NonZeroScalar::new(*self.0.as_nonzero_scalar().as_ref() + tweak).into()
            });
        let Some(scalar) = scalar else {
            bail!(
                InvalidArgument,
                reason = "invalid_key",
                "Taproot tweak is invalid"
            );
        };
        Ok(Self(SigningKey::from(scalar)))
    }

    /// The 32-byte BIP-340 x-only public key.
    #[must_use]
    pub fn x_only_public_key(&self) -> [u8; 32] {
        self.0.verifying_key().to_bytes().into()
    }
}

impl fmt::Debug for Secp256k1Schnorr {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("Secp256k1Schnorr(..)")
    }
}
