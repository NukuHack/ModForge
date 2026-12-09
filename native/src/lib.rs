//! ModForge texture backend.
//!
//! * [`kcd`]     – Kingdom Come split-DDS loader (`x.dds`, `x.dds.1..N`, `x.dds.a`, `x.dds.1a..`)
//! * [`convert`] – KCD texture -> TIFF / raw DDS pipeline (port of KCDTextureExporter)
//! * [`codec`]   – plain DDS decode / encode helpers (icons, imports)
//! * [`jni_api`] – thin JNI surface used by `com.nukuhack.image.NativeTex`
//!
//! All BCn work is delegated to `rusty_dds`; nothing in here implements a codec.

pub mod codec;
pub mod convert;
pub mod jni_api;
pub mod kcd;

use std::fmt;

#[derive(Debug)]
pub enum TexError {
    Io(std::io::Error),
    Dds(rusty_dds::Error),
    Tiff(tiff::TiffError),
    Msg(String),
}

pub type Result<T> = std::result::Result<T, TexError>;

impl TexError {
    pub fn msg(s: impl Into<String>) -> Self {
        TexError::Msg(s.into())
    }
}

impl fmt::Display for TexError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            TexError::Io(e) => write!(f, "I/O error: {e}"),
            TexError::Dds(e) => write!(f, "DDS error: {e}"),
            TexError::Tiff(e) => write!(f, "TIFF error: {e}"),
            TexError::Msg(m) => f.write_str(m),
        }
    }
}
impl std::error::Error for TexError {}
impl From<std::io::Error> for TexError {
    fn from(e: std::io::Error) -> Self {
        TexError::Io(e)
    }
}
impl From<rusty_dds::Error> for TexError {
    fn from(e: rusty_dds::Error) -> Self {
        TexError::Dds(e)
    }
}
impl From<tiff::TiffError> for TexError {
    fn from(e: tiff::TiffError) -> Self {
        TexError::Tiff(e)
    }
}
