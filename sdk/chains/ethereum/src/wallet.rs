//! [`WalletFactory`] (`base::WalletFactory`) and its wallets (`base::Wallet`).

use std::sync::Arc;

use base::{Address, Addressed, Asset, Decimal, Network, Networked, Signer, TransactionError};
use crypto::{Curve, SecretBytes};
use error::{Kind, ResultExt as _};

use crate::builder::Builder;
use crate::{KeyPair, Tokens, fee_estimator::Estimator, rpc::Client};

/// Makes the wallets of one Ethereum network. Their builders send ether and
/// the allowlisted tokens under the fee limits, with nonces from the node and
/// the sends in flight, and fees from the factory's one estimator.
#[derive(Clone)]
pub struct WalletFactory {
    pub(crate) rpc: Client,
    /// The sends in flight: nonces count them.
    pub(crate) transactions: Arc<dyn base::TransactionIndexStore>,
    pub(crate) tokens: Tokens,
    pub(crate) fees: Arc<Estimator>,
}

#[async_trait::async_trait]
impl base::WalletFactory for WalletFactory {
    async fn generate(&self) -> error::Result<SecretBytes> {
        Ok(KeyPair::generate(self.rpc.network())?.secret())
    }

    async fn from_pk(&self, secret: SecretBytes) -> error::Result<Arc<dyn base::Wallet>> {
        let key = KeyPair::import(&secret, self.rpc.network())
            .with_kind(Kind::InvalidArgument)
            .with_reason("invalid_secret")?;
        let wallet: Arc<dyn base::Wallet> = Arc::new(Wallet {
            key,
            factory: self.clone(),
        });
        Ok(wallet)
    }

    /// 64 hexadecimal digits, `0x` optional.
    async fn from_pk_text(&self, text: &str) -> error::Result<Arc<dyn base::Wallet>> {
        let text = text.trim();
        let digits = text
            .strip_prefix("0x")
            .or_else(|| text.strip_prefix("0X"))
            .unwrap_or(text);
        let secret = SecretBytes::from_hex(digits)
            .ok()
            .filter(|secret| secret.as_bytes().len() == 32)
            .ok_or_else(|| {
                error::Error::invalid_argument(
                    "an Ethereum key is 64 hexadecimal digits, 0x optional",
                )
                .with_reason("invalid_secret")
            });
        self.from_pk(secret?).await
    }

    /// Any-case `0x` hex; mixed case must carry a valid EIP-55 checksum.
    /// Returns canonical lowercase text.
    fn parse_address(&self, text: &str) -> error::Result<Address> {
        Ok(crate::Address::parse(text, self.rpc.network())?.into())
    }

    /// Ether, or one allowlisted token.
    fn transaction(&self, asset: &Asset) -> Result<Box<dyn base::Builder>, TransactionError> {
        let builder = |contract| -> Box<dyn base::Builder> {
            Box::new(Builder {
                rpc: self.rpc.clone(),
                transactions: Arc::clone(&self.transactions),
                fees: Arc::clone(&self.fees),
                asset: asset.clone(),
                contract,
                default: None,
                payment: None,
                state: None,
                fee: base::Fee::default(),
            })
        };
        Ok(builder(self.tokens.contract(asset)?))
    }

    /// Up to 2^256 − 1, ether and tokens alike: a `uint256`.
    fn carries(&self, _asset: &Asset, units: &Decimal) -> bool {
        units.to_atomic_be_bytes::<32>(0).is_ok()
    }

    fn fees(&self) -> Arc<dyn base::FeeEstimator> {
        self.fees.clone()
    }
}

/// One Ethereum key and its address.
pub(crate) struct Wallet {
    pub(crate) key: KeyPair,
    pub(crate) factory: WalletFactory,
}

impl Addressed for Wallet {
    fn address(&self) -> &Address {
        self.key.address()
    }
}

impl Networked for Wallet {
    fn network(&self) -> &Network {
        self.key.network()
    }
}

impl base::Wallet for Wallet {
    fn transaction(&self, asset: &Asset) -> Result<Box<dyn base::Builder>, TransactionError> {
        let mut builder = base::WalletFactory::transaction(&self.factory, asset)?;
        builder.with_default_source(Signer::from(self));
        Ok(builder)
    }

    fn private_key(&self) -> (Curve, SecretBytes) {
        (Curve::Secp256k1, self.key.secret())
    }
}
