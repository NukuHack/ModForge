//! Texture backend (formerly the separate modforge-tex crate).
//!
//! * [`kcd`]     – Kingdom Come split-DDS loader (`x.dds`, `x.dds.1..N`, `x.dds.a`, `x.dds.1a..`)
//! * [`convert`] – KCD texture -> TIFF / raw DDS pipeline (port of `KCDTextureExporter`)
//! * [`codec`]   – plain DDS decode / encode helpers (icons, imports)
//!
//! All `BCn` work is delegated to `rusty_dds`; nothing in here implements a codec.

pub mod codec;
pub mod convert;
pub mod kcd;

use std::fmt;

#[derive(Debug)]
pub enum TexError {
    Io(std::io::Error),
    Dds(rusty_dds::Error),
    Tiff(tiff::TiffError),
    Msg(std::borrow::Cow<'static, str>),
}

pub type Result<T> = std::result::Result<T, TexError>;

impl TexError {
    pub fn msg(s: impl Into<std::borrow::Cow<'static, str>>) -> Self {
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
macro_rules! from_error {
    ($($ty:ty => $variant:ident),+ $(,)?) => {$(
        impl From<$ty> for TexError {
            fn from(e: $ty) -> Self {
                TexError::$variant(e)
            }
        }
    )+};
}
from_error!(std::io::Error => Io, rusty_dds::Error => Dds, tiff::TiffError => Tiff);
