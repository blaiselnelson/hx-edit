//! The parts of Patchwright that do not need a window: Helix files, the
//! rules for editing a preset, and read-only access to a connected Helix.

pub mod app;
pub mod catalog;
pub mod device;
pub mod document;
pub mod edit;
pub mod view;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error("{0}")]
    Invalid(String),
    #[error("{what}: {source}")]
    Io {
        what: String,
        source: std::io::Error,
    },
    #[error("{0}")]
    Format(#[from] hx_catalog::Error),
    #[error("{0}")]
    Device(#[from] hx_usb::Error),
}

pub type Result<T> = std::result::Result<T, Error>;

pub(crate) fn invalid<T>(message: impl Into<String>) -> Result<T> {
    Err(Error::Invalid(message.into()))
}

pub(crate) fn io(what: impl Into<String>) -> impl FnOnce(std::io::Error) -> Error {
    let what = what.into();
    move |source| Error::Io { what, source }
}
