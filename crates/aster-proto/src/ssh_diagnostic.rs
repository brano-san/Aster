#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Diagnostic {
    X11Closed,
    X11Timeout,
    X11Enabled,
    X11Refused,
    HostKeyRejected,
    Cancelled,
    Jumps,
    Denied(String),
    Retry,
    Modifier(&'static str, String),
    InvalidList(&'static str),
    Unknown(&'static str, String),
    NoAlgorithms(&'static str),
}

impl Diagnostic {
    pub fn render(&self, format: impl FnOnce(&'static str, &[(&str,&str)]) -> String) -> String {
        match self {
            Self::X11Closed => format("Session closed during X11 setup", &[]),
            Self::X11Timeout => format("The server did not answer the X11 request", &[]),
            Self::X11Enabled => format("X11 forwarding enabled.", &[]),
            Self::X11Refused => format("The server refused X11 forwarding.", &[]),
            Self::HostKeyRejected => format("The SSH host key was not accepted", &[]),
            Self::Cancelled => format("SSH connection cancelled", &[]),
            Self::Jumps => format("too many jump hosts", &[]),
            Self::Denied(target) => format("{target}: permission denied", &[("target", target)]),
            Self::Retry => format("Permission denied, please try again.", &[]),
            Self::Modifier(kind, value) => format("Unsupported SSH {kind} list modifier in {value}. Use an explicit list of algorithm names.", &[("kind", kind), ("value", value)]),
            Self::InvalidList(kind) => format("Cannot apply the configured SSH {kind} list", &[("kind", kind)]),
            Self::Unknown(kind, value) => format("Unsupported SSH {kind} algorithm {value}", &[("kind", kind), ("value", value)]),
            Self::NoAlgorithms(kind) => format("No supported SSH {kind} algorithm in the configured list", &[("kind", kind)]),
        }
    }

    pub fn english(&self) -> String {
        self.render(|template, args| {
            let mut out = String::new();
            for part in template.split_inclusive('}') {
                if let Some((before, name)) = part.strip_suffix('}').and_then(|s| s.rsplit_once('{')) {
                    out.push_str(before);
                    if let Some((_,value)) = args.iter().find(|(k,_)| *k == name) { out.push_str(value); }
                } else { out.push_str(part); }
            }
            out
        })
    }
}
