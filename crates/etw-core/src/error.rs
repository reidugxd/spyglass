use windows::Win32::Foundation::{
    ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS, ERROR_NO_SYSTEM_RESOURCES,
    ERROR_WMI_INSTANCE_NOT_FOUND, WIN32_ERROR,
};

pub type Result<T> = std::result::Result<T, Error>;

#[derive(Debug, thiserror::Error)]
pub enum Error {
    #[error(
        "access denied by {api}: kernel ETW providers need an elevated (Administrator) terminal"
    )]
    AccessDenied { api: &'static str },
    #[error("no system resources: too many ETW sessions are running (Windows allows 64)")]
    NoSystemResources,
    #[error("an ETW session with this name already exists")]
    AlreadyExists,
    #[error("ETW session not found")]
    NotFound,
    #[error("{api} failed with Win32 error {code} (0x{code:08x})")]
    Win32 { api: &'static str, code: u32 },
    #[error("an event-id filter can hold at most 64 ids, got {0}")]
    TooManyFilterEvents(usize),
    #[error("could not spawn the consumer thread: {0}")]
    Thread(#[from] std::io::Error),
}

impl Error {
    pub(crate) fn from_win32(api: &'static str, code: WIN32_ERROR) -> Self {
        match code {
            ERROR_ACCESS_DENIED => Error::AccessDenied { api },
            ERROR_NO_SYSTEM_RESOURCES => Error::NoSystemResources,
            ERROR_ALREADY_EXISTS => Error::AlreadyExists,
            ERROR_WMI_INSTANCE_NOT_FOUND => Error::NotFound,
            WIN32_ERROR(code) => Error::Win32 { api, code },
        }
    }
}

/// Turns a `WIN32_ERROR` returned by an ETW API into a `Result`.
pub(crate) fn check(api: &'static str, code: WIN32_ERROR) -> Result<()> {
    if code.0 == 0 {
        Ok(())
    } else {
        Err(Error::from_win32(api, code))
    }
}
