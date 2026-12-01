use std::fmt;

use zeroize::Zeroizing;

/// Secret bytes, zeroized on drop. No `Clone`, `Display` or Serde; `Debug`
/// is redacted.
pub struct SecretBytes(Zeroizing<Vec<u8>>);

impl SecretBytes {
    /// Takes ownership of secret bytes.
    #[must_use]
    pub fn new(bytes: impl Into<Vec<u8>>) -> Self {
        Self(Zeroizing::new(bytes.into()))
    }

    /// Borrows the secret; the only way to read it.
    #[must_use]
    pub fn as_bytes(&self) -> &[u8] {
        &self.0
    }

    /// Decodes hexadecimal text (either case, no prefix). The caller checks
    /// the length its key format requires.
    ///
    /// # Errors
    ///
    /// An invalid argument for text that is not hexadecimal. The message quotes
    /// nothing back.
    pub fn from_hex(text: &str) -> Result<Self, crate::Error> {
        let Ok(bytes) = hex::decode(text) else {
            error::bail!(
                InvalidArgument,
                reason = "invalid_key",
                "secret key text is not an even number of hexadecimal digits"
            );
        };
        Ok(Self::new(bytes))
    }
}

impl SecretBytes {
    /// Decodes Base58 text (the Bitcoin alphabet, no checksum), surrounding
    /// whitespace ignored. The caller checks the length its key format
    /// requires.
    ///
    /// # Errors
    ///
    /// An invalid argument for text that is not Base58. The message quotes
    /// nothing back.
    pub fn from_base58(text: &str) -> Result<Self, crate::Error> {
        let Ok(bytes) = bs58::decode(text.trim()).into_vec() else {
            error::bail!(
                InvalidArgument,
                reason = "invalid_key",
                "secret key text is not Base58"
            );
        };
        Ok(Self::new(bytes))
    }
}

impl fmt::Debug for SecretBytes {
    fn fmt(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
        formatter.write_str("SecretBytes(..)")
    }
}
