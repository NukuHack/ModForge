use std::fmt;

#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Msg(String),
    Zip(zip::result::ZipError),
    Tex(crate::tex::TexError),
    Image(image::ImageError),
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn msg(s: impl Into<String>) -> Self {
        Error::Msg(s.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Error::Io(e) => write!(f, "{e}"),
            Error::Msg(m) => f.write_str(m),
            Error::Zip(e) => write!(f, "{e}"),
            Error::Tex(e) => write!(f, "{e}"),
            Error::Image(e) => write!(f, "{e}"),
        }
    }
}
impl std::error::Error for Error {}
macro_rules! from_error {
    ($($ty:ty => $variant:ident),* $(,)?) => {$(
        impl From<$ty> for Error {
            fn from(e: $ty) -> Self {
                Error::$variant(e)
            }
        }
    )*};
}
from_error! {
    std::io::Error => Io,
    zip::result::ZipError => Zip,
    crate::tex::TexError => Tex,
    image::ImageError => Image,
    String => Msg,
}
impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error::Msg(s.to_owned())
    }
}
