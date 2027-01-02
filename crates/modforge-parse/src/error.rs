use std::fmt;

/// Core error. The typed variants are the kinds a caller can
/// act on or present differently (the GUI localizes them);
/// everything else stays `Msg` until a caller needs its kind —
/// see docs/ROADMAP.md. Display text is the English fallback.
#[derive(Debug)]
pub enum Error {
    Io(std::io::Error),
    Msg(std::borrow::Cow<'static, str>),
    Zip(zip::result::ZipError),
    Tex(crate::tex::TexError),
    Image(image::ImageError),
    /// Precheck failed: `needed` bytes do not fit on the
    /// filesystem holding `path` (`free` bytes available).
    DiskSpace {
        what: String,
        needed: u64,
        free: u64,
        path: std::path::PathBuf,
    },
    /// An archive/pak entry name that would escape its root.
    UnsafePath {
        name: String,
    },
    /// A safety cap (entries, expanded size, …) was exceeded.
    /// `detail` is the English explanation.
    LimitExceeded {
        detail: String,
    },
    /// The user cancelled at a progress checkpoint
    /// (export / pak merge). Callers match this to report
    /// a cancellation as such, not as a failure; `detail`
    /// is the exact English explanation, unchanged from
    /// the old `Msg` text.
    Cancelled {
        detail: String,
    },
    /// A file that exists but does not parse.
    Parse {
        file: String,
        detail: String,
    },
}

pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    pub fn msg(s: impl Into<std::borrow::Cow<'static, str>>) -> Self {
        Error::Msg(s.into())
    }

    /// Whether this is a user cancellation at a progress
    /// checkpoint (see [`Error::Cancelled`]).
    #[must_use]
    pub const fn is_cancelled(&self) -> bool {
        matches!(self, Error::Cancelled { .. })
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
            Error::DiskSpace {
                what,
                needed,
                free,
                path,
            } => write!(
                f,
                "Not enough disk space for {what}: needs {}, only {} free on {}",
                crate::util::human_bytes(*needed),
                crate::util::human_bytes(*free),
                path.display()
            ),
            Error::UnsafePath { name } => {
                write!(f, "Blocked unsafe entry: {name}")
            }
            Error::LimitExceeded { detail } | Error::Cancelled { detail } => f.write_str(detail),
            Error::Parse { file, detail } => write!(f, "{file}: {detail}"),
        }
    }
}
impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Error::Io(e) => Some(e),
            Error::Zip(e) => Some(e),
            Error::Tex(e) => Some(e),
            Error::Image(e) => Some(e),
            _ => None,
        }
    }
}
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
}
impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::Msg(s.into())
    }
}
impl From<&'static str> for Error {
    fn from(s: &'static str) -> Self {
        Error::Msg(std::borrow::Cow::Borrowed(s))
    }
}

#[cfg(test)]
mod tests;
