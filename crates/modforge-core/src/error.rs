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
            Error::LimitExceeded { detail } => f.write_str(detail),
            Error::Parse { file, detail } => write!(f, "{file}: {detail}"),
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
}
impl From<String> for Error {
    fn from(s: String) -> Self {
        Error::Msg(s.into())
    }
}
impl From<&str> for Error {
    fn from(s: &str) -> Self {
        Error::Msg(s.to_owned().into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn msg_literal_is_borrowed() {
        assert!(matches!(
            Error::msg("literal"),
            Error::Msg(std::borrow::Cow::Borrowed("literal"))
        ));
        assert!(matches!(
            Error::msg(format!("owned {}", 1)),
            Error::Msg(std::borrow::Cow::Owned(_))
        ));
        assert_eq!(Error::from("x").to_string(), "x");
    }

    #[test]
    fn typed_kinds_display_english_fallback() {
        let e = Error::DiskSpace {
            what: "export".to_owned(),
            needed: 2048,
            free: 512,
            path: "/game/Mods".into(),
        };
        assert!(matches!(e, Error::DiskSpace { .. }));
        let text = e.to_string();
        assert!(text.contains("Not enough disk space for export"), "{text}");
        assert!(!text.contains("  "), "{text}");
        assert_eq!(
            Error::UnsafePath {
                name: "../evil".to_owned()
            }
            .to_string(),
            "Blocked unsafe entry: ../evil"
        );
        assert_eq!(
            Error::Parse {
                file: "item.xsd".to_owned(),
                detail: "malformed".to_owned()
            }
            .to_string(),
            "item.xsd: malformed"
        );
    }
}
