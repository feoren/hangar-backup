//! Random secrets: session and device tokens, invite codes and the setup code. The database keeps
//! only their SHA-256, so a stolen one signs nobody in.

use std::fmt::Write as _;

use sha2::{Digest, Sha256};
use zeroize::Zeroizing;

#[derive(Debug, thiserror::Error)]
#[error("the system has no random numbers")]
pub struct NoRandomness;

/// 256 random bits as hex digits.
pub fn token() -> Result<Zeroizing<String>, NoRandomness> {
    let mut bytes = Zeroizing::new([0; 32]);
    getrandom::fill(bytes.as_mut()).map_err(|_| NoRandomness)?;
    let mut text = Zeroizing::new(String::with_capacity(64));
    for byte in bytes.iter() {
        // Writing to a string cannot fail.
        let _ = write!(text, "{byte:02x}");
    }
    Ok(text)
}

/// What the database holds instead of the secret, and what two secrets are compared by: the time
/// that takes tells nothing about the secret itself.
pub fn hash(secret: &str) -> [u8; 32] {
    Sha256::digest(secret).into()
}

/// Whether two hashes are the same, in a time that does not tell how much of them is.
pub fn is_same(one: &[u8; 32], other: &[u8; 32]) -> bool {
    aws_lc_rs::constant_time::verify_slices_are_equal(one, other).is_ok()
}

/// Without letters and digits that look alike.
const LETTERS: &[u8; 32] = b"ABCDEFGHJKLMNPQRSTUVWXYZ23456789";

/// A code to type in: `XXXX-XXXX-XXXX-XXXX`, 80 random bits.
pub fn typed_code() -> Result<Zeroizing<String>, NoRandomness> {
    let mut bytes = Zeroizing::new([0u8; 16]);
    getrandom::fill(bytes.as_mut()).map_err(|_| NoRandomness)?;
    let mut text = Zeroizing::new(String::with_capacity(19));
    for (index, byte) in bytes.iter().enumerate() {
        if index > 0 && index % 4 == 0 {
            text.push('-');
        }
        text.push(char::from(LETTERS[usize::from(byte % 32)]));
    }
    Ok(text)
}

/// Dashes, spaces and lower case do not matter in a typed code.
pub fn normalized(code: &str) -> Zeroizing<String> {
    let mut text = Zeroizing::new(String::with_capacity(code.len()));
    text.extend(
        code.chars()
            .filter(|c| *c != '-' && !c.is_whitespace())
            .map(|c| c.to_ascii_uppercase()),
    );
    text
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn secrets_differ_and_have_their_form() {
        let one = token().unwrap();
        assert_eq!(one.len(), 64);
        assert_ne!(one, token().unwrap());
        let code = typed_code().unwrap();
        assert_eq!(code.len(), 19);
        assert_ne!(code, typed_code().unwrap());
        assert_eq!(
            normalized(&format!(" {} ", code.to_lowercase())),
            normalized(&code)
        );
    }
}
