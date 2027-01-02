//! Checksums, worked out by Windows.

use windows::Win32::Security::Cryptography::{
    BCryptHash, BCRYPT_ALG_HANDLE, BCRYPT_HMAC_SHA256_ALG_HANDLE, BCRYPT_SHA256_ALG_HANDLE,
};

/// Of up to 4 GB at once.
pub fn sha256(data: &[u8]) -> Result<[u8; 32], String> {
    hash(BCRYPT_SHA256_ALG_HANDLE, None, data)
}

/// The one with a key: HMAC with SHA-256.
pub fn hmac_sha256(key: &[u8], data: &[u8]) -> Result<[u8; 32], String> {
    hash(BCRYPT_HMAC_SHA256_ALG_HANDLE, Some(key), data)
}

fn hash(way: BCRYPT_ALG_HANDLE, key: Option<&[u8]>, data: &[u8]) -> Result<[u8; 32], String> {
    // The binding panics for lengths that don't fit into 32 bits.
    if u32::try_from(data.len()).is_err() {
        return Err("SHA-256: too much at once".to_owned());
    }
    let mut hash = [0; 32];
    // SAFETY: both ways are constants of Windows 10 and later that need no
    // opening or closing; the slices are valid for the whole call, and `hash`
    // has exactly the length of a SHA-256.
    let status = unsafe { BCryptHash(way, key, data, &mut hash) };
    status.ok().map_err(|why| format!("SHA-256: {why}"))?;
    Ok(hash)
}

/// In small hexadecimal digits.
pub fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn known_checksums() {
        let nothing = "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855";
        assert_eq!(sha256(b"").as_ref().map(|sum| hex(sum)), Ok(nothing.to_owned()));
        // The second example of RFC 4231.
        let with_key = "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843";
        assert_eq!(hmac_sha256(b"Jefe", b"what do ya want for nothing?").as_ref().map(|sum| hex(sum)), Ok(with_key.to_owned()));
    }
}
