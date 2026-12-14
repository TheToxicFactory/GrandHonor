pub mod archive;
pub mod framing;
pub mod locale;
pub mod protocol;
pub mod shadow;
pub mod smbios;
pub mod url_guard;
pub mod version;

/// Limit both readers and writers, including files that grow after opening.
pub const SETTINGS_LIMIT: usize = 4 * 1024 * 1024;

pub fn read_settings(path: &std::path::Path) -> std::io::Result<String> {
    use std::io::{Error, ErrorKind, Read};
    let mut text = String::new();
    std::fs::File::open(path)?.take(SETTINGS_LIMIT as u64 + 1).read_to_string(&mut text)?;
    if text.len() > SETTINGS_LIMIT {
        return Err(Error::new(ErrorKind::InvalidData, "Settings size limit exceeded"));
    }
    Ok(text)
}
