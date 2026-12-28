//! One current-user DPAPI blob per Fill Text Field action. Never put text in a launch argument.
use crate::{local, replace};
use std::{fs, io, path::PathBuf};
use windows::Win32::{Foundation::*, Security::Cryptography::*};
pub fn key(action: &str) -> Option<&str> {
    action.strip_prefix("fill:").filter(|s| {
        !s.is_empty() && s.len() <= 48 && s.bytes().all(|c| c.is_ascii_alphanumeric() || c == b'-')
    })
}
fn path(action: &str) -> io::Result<PathBuf> {
    let k = key(action).ok_or(io::ErrorKind::InvalidInput)?;
    Ok(local(&format!("LivePixel.fill-{k}.dat")))
}
fn crypt(input: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    if input.is_empty() || input.len() > 65536 {
        return Err(io::ErrorKind::InvalidData.into());
    }
    let source = CRYPT_INTEGER_BLOB {
        cbData: input.len() as u32,
        pbData: input.as_ptr().cast_mut(),
    };
    let mut blob = CRYPT_INTEGER_BLOB::default();
    unsafe {
        let r = if protect {
            CryptProtectData(
                &source,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut blob,
            )
        } else {
            CryptUnprotectData(
                &source,
                None,
                None,
                None,
                None,
                CRYPTPROTECT_UI_FORBIDDEN,
                &mut blob,
            )
        };
        r.map_err(io::Error::other)?;
        if blob.pbData.is_null() {
            return Err(io::ErrorKind::InvalidData.into());
        }
        let data = std::slice::from_raw_parts_mut(blob.pbData, blob.cbData as usize);
        let bytes = data.to_vec();
        data.fill(0);
        let _ = LocalFree(Some(HLOCAL(blob.pbData.cast())));
        Ok(bytes)
    }
}
pub fn read(action: &str) -> io::Result<String> {
    let bytes = match fs::read(path(action)?) {
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(String::new()),
        other => other?,
    };
    String::from_utf8(crypt(&bytes, false)?).map_err(|_| io::ErrorKind::InvalidData.into())
}
pub fn write(action: &str, text: &str) -> io::Result<()> {
    let path = path(action)?;
    if text.is_empty() {
        return match fs::remove_file(path) {
            Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
            r => r,
        };
    }
    if text.contains('\0') || text.encode_utf16().count() > 8192 {
        return Err(io::ErrorKind::InvalidInput.into());
    }
    replace(&path, &crypt(text.as_bytes(), true)?)
}
#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn protected_text() {
        let text = "A first line.\r\n第二行 🌿";
        let bytes = crypt(text.as_bytes(), true).unwrap();
        assert!(!bytes.windows(text.len()).any(|w| w == text.as_bytes()));
        assert_eq!(crypt(&bytes, false).unwrap(), text.as_bytes());
        assert_eq!(key("fill:alpha-42"), Some("alpha-42"));
        assert!(key("fill:../x").is_none());
        assert!(key("fill:").is_none());
        assert!(key("fill:abc|keys:A").is_none());
    }
}
