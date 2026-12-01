//! Bytes from the operating-system random source.

use crate::Error;

/// `N` random bytes from the OS.
///
/// # Errors
///
/// An internal error when the OS gives none.
pub fn random<const N: usize>() -> Result<[u8; N], Error> {
    let mut bytes = [0; N];
    fill(&mut bytes)?;
    Ok(bytes)
}

/// Fills `bytes` from the OS.
///
/// # Errors
///
/// An internal error when the OS gives none.
pub(crate) fn fill(bytes: &mut [u8]) -> Result<(), Error> {
    rand_core::RngCore::try_fill_bytes(&mut rand_core::OsRng, bytes).map_err(|_| {
        Error::internal("operating-system randomness is unavailable").with_reason("random")
    })
}
