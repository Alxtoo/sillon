//! Windows DPAPI: data can only be decrypted by the same Windows user.

use std::io;

use windows::Win32::Foundation::{HLOCAL, LocalFree};
use windows::Win32::Security::Cryptography::{
    CRYPT_INTEGER_BLOB, CRYPTPROTECT_UI_FORBIDDEN, CryptProtectData, CryptUnprotectData,
};
use windows::core::PCWSTR;

// Application-specific entropy; not a security boundary against the same user.
const ENTROPY: &[u8] = b"ytm-revamped/session/v1";

fn blob(data: &[u8]) -> io::Result<CRYPT_INTEGER_BLOB> {
    let cb_data = u32::try_from(data.len())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "DPAPI input is too large"))?;
    Ok(CRYPT_INTEGER_BLOB {
        cbData: cb_data,
        pbData: data.as_ptr() as *mut u8,
    })
}

fn take(out: CRYPT_INTEGER_BLOB) -> Vec<u8> {
    // SAFETY: DPAPI returned a LocalAlloc'd buffer of cbData bytes that we now own.
    unsafe {
        let bytes = if out.cbData == 0 {
            Vec::new()
        } else {
            std::slice::from_raw_parts(out.pbData, out.cbData as usize).to_vec()
        };
        let _ = LocalFree(Some(HLOCAL(out.pbData.cast())));
        bytes
    }
}

pub fn protect(plain: &[u8]) -> io::Result<Vec<u8>> {
    protect_for(ENTROPY, plain)
}

pub fn protect_for(purpose: &[u8], plain: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(plain)?;
    let entropy = blob(purpose)?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: input/entropy point at live slices for the duration of the call.
    unsafe {
        CryptProtectData(
            &input,
            PCWSTR::null(),
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(io::Error::other)?;
    Ok(take(out))
}

pub fn unprotect(cipher: &[u8]) -> io::Result<Vec<u8>> {
    unprotect_for(ENTROPY, cipher)
}

pub fn unprotect_for(purpose: &[u8], cipher: &[u8]) -> io::Result<Vec<u8>> {
    let input = blob(cipher)?;
    let entropy = blob(purpose)?;
    let mut out = CRYPT_INTEGER_BLOB::default();
    // SAFETY: as above.
    unsafe {
        CryptUnprotectData(
            &input,
            None,
            Some(&entropy),
            None,
            None,
            CRYPTPROTECT_UI_FORBIDDEN,
            &mut out,
        )
    }
    .map_err(|e| io::Error::new(io::ErrorKind::InvalidData, e))?;
    Ok(take(out))
}

#[cfg(test)]
mod tests {
    #[test]
    fn purposes_are_isolated_and_cookie_entropy_stays_compatible() {
        let cipher = super::protect_for(b"fake-purpose-a", b"fake-session-key").unwrap();
        assert_eq!(
            super::unprotect_for(b"fake-purpose-a", &cipher).unwrap(),
            b"fake-session-key"
        );
        assert!(super::unprotect_for(b"fake-purpose-b", &cipher).is_err());
        assert!(super::unprotect(&cipher).is_err());
        let cookie = super::protect(b"fake-cookie").unwrap();
        assert_eq!(
            super::unprotect_for(b"ytm-revamped/session/v1", &cookie).unwrap(),
            b"fake-cookie"
        );
        let cookie = super::protect_for(b"ytm-revamped/session/v1", b"fake-cookie").unwrap();
        assert_eq!(super::unprotect(&cookie).unwrap(), b"fake-cookie");
    }
    #[test]
    fn empty_plaintext_round_trips() {
        let encrypted = super::protect(b"").unwrap();
        assert_eq!(super::unprotect(&encrypted).unwrap(), b"");
    }
}
