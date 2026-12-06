use crate::i18n::{t, tf};

#[derive(Debug)]
pub enum TransferMessage {
    Incoming,
    Offered,
    Receiving,
    Receive(String),
    Save(String, String),
    Write(String),
    Saved(String, String),
    Complete,
    Cancelled,
    Sent(String),
    Skipped(String),
    Sending(String),
    Refused,
    NotFile(String),
    Read(String, String),
}

impl TransferMessage {
    pub fn message(&self) -> String {
        match self {
            Self::Incoming => t("The remote side wants to send files: Enter receives them into Downloads, Esc refuses").into(),
            Self::Offered => t("The remote side is waiting for files: drop them onto the window or type a path and press Enter; Esc cancels").into(),
            Self::Receiving => t("Receiving files").into(),
            Self::Receive(file) => tf("Receiving {file}", &[("file", file)]),
            Self::Save(file, reason) => tf("Cannot save {file}: {reason}", &[("file", file), ("reason", reason)]),
            Self::Write(file) => tf("Cannot write {file}", &[("file", file)]),
            Self::Saved(file, path) => tf("Saved {file} to {path}", &[("file", file), ("path", path)]),
            Self::Complete => t("Transfer complete").into(),
            Self::Cancelled => t("Transfer cancelled").into(),
            Self::Sent(file) => tf("Sent {file}", &[("file", file)]),
            Self::Skipped(file) => tf("The remote side skipped {file}", &[("file", file)]),
            Self::Sending(file) => tf("Sending {file}", &[("file", file)]),
            Self::Refused => t("Refused the files").into(),
            Self::NotFile(file) => tf("{file} is not a file; only files can be sent", &[("file", file)]),
            Self::Read(file, reason) => tf("Cannot open {file}: {reason}", &[("file", file), ("reason", reason)]),
        }
    }
}
