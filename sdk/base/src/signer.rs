//! Who spends: an address and the key that signs for it.

use std::{fmt, sync::Arc};

use crypto::{Curve, SecretBytes};

use crate::{Address, Wallet};

/// Who spends: an address and the key that signs for it. Cheap to clone
/// (the secret is shared, zeroized on drop); `Debug` shows no secret.
#[derive(Clone)]
pub struct Signer {
    /// The spending address.
    pub address: Address,
    /// The key's curve.
    pub curve: Curve,
    secret: Arc<SecretBytes>,
}

impl Signer {
    /// The signer of `address` with `secret` on `curve`; the chain checks
    /// that the key derives the address when it signs.
    #[must_use]
    pub fn new(address: Address, curve: Curve, secret: SecretBytes) -> Self {
        Self {
            address,
            curve,
            secret: Arc::new(secret),
        }
    }

    /// The key bytes, in the chain's import format.
    #[must_use]
    pub fn secret(&self) -> &SecretBytes {
        &self.secret
    }
}

impl fmt::Debug for Signer {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter
            .debug_struct("Signer")
            .field("address", &self.address)
            .field("curve", &self.curve)
            .finish_non_exhaustive()
    }
}

impl<W: Wallet + ?Sized> From<&W> for Signer {
    fn from(wallet: &W) -> Self {
        let (curve, secret) = wallet.private_key();
        Self::new(wallet.address().clone(), curve, secret)
    }
}

impl From<&Arc<dyn Wallet>> for Signer {
    fn from(wallet: &Arc<dyn Wallet>) -> Self {
        Self::from(&**wallet)
    }
}
