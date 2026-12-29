//! Atomic writes and Windows account protection shared by local LivePixel data.
use std::{fs, io, path::Path};
use windows::Win32::{Foundation::*, Security::Cryptography::*};

// Replace in the same directory so a hot reload never observes a partial file.
pub fn replace(path: &Path, bytes: &[u8]) -> io::Result<()> {
    use std::io::Write;
    let tmp = path.with_extension(format!(
        "{}.{}.tmp",
        path.extension().unwrap_or_default().to_string_lossy(),
        std::process::id()
    ));
    let mut file = fs::OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&tmp)?;
    let res = file.write_all(bytes).and_then(|_| file.sync_all());
    drop(file);
    let result = res.and_then(|_| fs::rename(&tmp, path));
    if result.is_err() {
        let _ = fs::remove_file(tmp);
    }
    result
}

pub(crate) fn crypt(input: &[u8], protect: bool) -> io::Result<Vec<u8>> {
    if input.is_empty() || input.len() > u32::MAX as usize {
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
