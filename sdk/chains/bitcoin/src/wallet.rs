//! [`WalletFactory`] (`base::WalletFactory`) and its wallets (`base::Wallet`).

use std::sync::Arc;

use base::{
    Address, Addressed, Asset, Decimal, Future, InputStore, Network, Networked, Signer,
    TransactionError, TransactionErrorKind,
};
use crypto::{Curve, SecretBytes};
use error::{Kind, ResultExt as _};

use crate::AddressType;
use crate::builder::Builder;
use crate::{FeeRate, KeyPair, Network as Native, fee_estimator::Estimator, rpc::Client};

/// Makes the wallets of one Bitcoin network and address type. Their builders
/// spend the store's inputs and price fees at the factory's one cached rate,
/// as its estimator does.
#[derive(Clone)]
pub struct WalletFactory {
    pub(crate) rpc: Client,
    pub(crate) inputs: Arc<dyn InputStore>,
    pub(crate) address_type: AddressType,
    pub(crate) rates: Arc<dyn base::FeeRateProvider>,
    pub(crate) floor: FeeRate,
    pub(crate) fees: Arc<Estimator>,
}

impl WalletFactory {
    pub(crate) fn native(&self) -> Native {
        self.rpc.network()
    }
}

impl base::WalletFactory for WalletFactory {
    fn generate(&self) -> Future<'_, error::Result<SecretBytes>> {
        Box::pin(async move { Ok(KeyPair::generate(self.native(), self.address_type)?.secret()) })
    }

    fn from_pk(&self, secret: SecretBytes) -> Future<'_, error::Result<Arc<dyn base::Wallet>>> {
        Box::pin(async move {
            let key = KeyPair::import(&secret, self.native(), self.address_type)
                .with_kind(Kind::InvalidArgument)
                .with_reason("invalid_secret")?;
            let wallet: Arc<dyn base::Wallet> = Arc::new(Wallet {
                key,
                factory: self.clone(),
            });
            Ok(wallet)
        })
    }

    /// WIF of a compressed key of this network.
    fn from_pk_text(&self, text: &str) -> Future<'_, error::Result<Arc<dyn base::Wallet>>> {
        let secret = wif(text, self.native());
        Box::pin(async move { self.from_pk(secret?).await })
    }

    /// Any-case text of an address of this network; returns canonical text.
    fn parse_address(&self, text: &str) -> error::Result<Address> {
        Ok(crate::Address::parse(text, self.native())?.into())
    }

    /// BTC only.
    fn transaction(&self, asset: &Asset) -> Result<Box<dyn base::Builder>, TransactionError> {
        error::ensure!(
            *asset == Asset::native(self.native().into()),
            TransactionError::new(
                TransactionErrorKind::Unsupported,
                "a Bitcoin wallet sends BTC only"
            )
        );
        Ok(Box::new(Builder {
            rpc: self.rpc.clone(),
            inputs: Arc::clone(&self.inputs),
            rates: Arc::clone(&self.rates),
            floor: self.floor,
            default: None,
            payment: None,
            state: None,
            fee: base::Fee::default(),
        }))
    }

    /// Up to 21 000 000 BTC in satoshis, all there will ever be.
    fn carries(&self, _asset: &Asset, units: &Decimal) -> bool {
        units
            .to_atomic_u64(0)
            .is_ok_and(|sats| sats <= bitcoin::Amount::MAX_MONEY.to_sat())
    }

    fn fees(&self) -> Arc<dyn base::FeeEstimator> {
        self.fees.clone()
    }
}

/// One Bitcoin key and its address.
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

/// The 32-byte secret of `text`: WIF of a compressed key of `network`.
fn wif(text: &str, network: Native) -> error::Result<SecretBytes> {
    // The cause may quote the key's text.
    let key = bitcoin::PrivateKey::from_wif(text.trim()).map_err(|_| {
        error::Error::invalid_argument("a Bitcoin key is WIF").with_reason("invalid_secret")
    })?;
    error::ensure!(
        key.compressed,
        InvalidArgument,
        reason = "invalid_secret",
        "an uncompressed WIF key derives no SegWit or Taproot address"
    );
    error::ensure!(
        key.network == bitcoin::NetworkKind::from(network.native()),
        InvalidArgument,
        reason = "invalid_secret",
        "the WIF key is of another network"
    );
    Ok(SecretBytes::new(key.inner.secret_bytes()))
}
