#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Command {
    Preview { install: bool },
    Apply(u64),
    SessionInfo,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Report {
    Preview { token: u64, file: String, removed: String, added: String },
    Unchanged,
    Applied,
    SessionInfo(String),
    Error(String),
}
