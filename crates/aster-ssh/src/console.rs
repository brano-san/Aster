use aster_proto::input::{InputMode, InputProcessor};
pub use aster_proto::ssh::{HostKeyAnswer, HostKeyDecision, HostKeyPrompt, InteractiveAnswer, InteractiveChallenge, SshEvent, StoredHostKey, InteractivePrompt};
use crossbeam_channel::Sender;
use tokio::sync::mpsc::UnboundedReceiver;

#[derive(Clone)]
pub struct Typed(std::sync::Arc<dyn Fn() + Send + Sync>);

impl Typed {
    pub fn new(reached: impl Fn() + Send + Sync + 'static) -> Self { Self(std::sync::Arc::new(reached)) }

    pub(crate) fn reach_shell(&self) { (self.0)(); }
}

impl std::fmt::Debug for Typed {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result { f.write_str("Typed") }
}

impl PartialEq for Typed {
    fn eq(&self, other: &Self) -> bool { std::sync::Arc::ptr_eq(&self.0, &other.0) }
}

impl Eq for Typed {}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Input {
    Typed(Typed),
    Data(Vec<u8>),
    Transfer(Vec<u8>, aster_proto::transfer_write::Receipt),
    RemoteShell(aster_proto::remote_shell::Command),
    Resize(u16, u16),
    Close,
    Sftp(crate::sftp::Request),
    Interactive(InteractiveAnswer),
    HostKey(HostKeyAnswer),
    Forward(aster_proto::ssh_forward::Command),
}

#[cfg(test)]
#[derive(Default)]
pub(crate) struct TestIo {
    pub queued: tokio::sync::Notify,
    pub closing: tokio::sync::Notify,
    pub hold_close: std::sync::atomic::AtomicBool,
    pub hook_queue: std::sync::Mutex<Option<tokio::sync::mpsc::WeakSender<aster_proto::remote_shell::Command>>>,
    pub full: tokio::sync::Notify,
    pub pause: tokio::sync::Notify,
    pub resume: tokio::sync::Notify,
    pub stalled: std::sync::atomic::AtomicBool,
    pub failed: tokio::sync::Notify,
}

pub(crate) struct Banners {
    out: std::sync::Weak<Sender<Vec<u8>>>,
    bytes: usize,
    messages: usize,
}

const NOTICE: &str = "\x1b[2m…\x1b[0m\r\n";

impl Banners {
    pub fn new(out: &std::sync::Arc<Sender<Vec<u8>>>, skip: bool) -> Self {
        Self { out: std::sync::Arc::downgrade(out), bytes: 64 * 1024 - NOTICE.len(), messages: if skip { 0 } else { 64 } }
    }

    pub fn show(&mut self, text: &str) {
        if self.messages == 0 || text.is_empty() { return; }
        let Some(out) = self.out.upgrade() else { return };
        if self.messages > 1 {
            let (data, truncated) = dimmed(text, self.bytes);
            if !data.is_empty() {
                self.bytes -= data.len();
                self.messages -= 1;
                let _ = out.send(data);
            }
            if !truncated { return; }
        }
        self.messages = 0;
        let _ = out.send(NOTICE.as_bytes().to_vec());
    }
}

fn dimmed(text: &str, limit: usize) -> (Vec<u8>, bool) {
    const PREFIX: &str = "\x1b[2m";
    const END: &str = "\x1b[0m\r\n";
    let mut output = String::new();
    for line in text.lines() {
        if output.len() + PREFIX.len() + END.len() > limit { return (output.into_bytes(), true); }
        output.push_str(PREFIX);
        for c in line.chars().filter(|c| !c.is_control()) {
            if output.len() + c.len_utf8() + END.len() > limit {
                output.push_str(END);
                return (output.into_bytes(), true);
            }
            output.push(c);
        }
        output.push_str(END);
    }
    (output.into_bytes(), false)
}

pub struct Console {
    #[cfg(test)]
    pub(crate) io: std::sync::Arc<TestIo>,
    pub(crate) out: std::sync::Arc<Sender<Vec<u8>>>,
    pub(crate) stop_shell: tokio_util::sync::CancellationToken,
    pub(crate) shell_open: std::sync::Arc<std::sync::atomic::AtomicBool>,
    pub(crate) flow: Option<std::sync::Arc<crate::output::Flow>>,
    pub(crate) input: Option<UnboundedReceiver<Input>>,
    pub size: (u16, u16),
    pub closed: bool,
    pub(crate) interactive: Option<Sender<SshEvent>>,
    pub(crate) forwards: Option<Sender<SshEvent>>,
    pub(crate) diagnostic: fn(&aster_proto::ssh_diagnostic::Diagnostic) -> String,
    format_error: fn(&str) -> String,
    pub(crate) proxy_factory: Option<crate::client::ProxyFactory>,
    pub(crate) reads: std::sync::Arc<crate::sftp_reads::Queue>,
    typed_ahead: Vec<u8>,
}

pub fn crlf(text: &str) -> String {
    text.replace("\r\n", "\n").replace('\n', "\r\n")
}

impl Console {
    pub fn new(out: Sender<Vec<u8>>, input: UnboundedReceiver<Input>, size: (u16, u16)) -> Self {
        Self { #[cfg(test)] io: Default::default(), out: std::sync::Arc::new(out), stop_shell: Default::default(), shell_open: Default::default(), flow: None, input: Some(input), size, closed: false, interactive: None, forwards: None, proxy_factory: None, reads: Default::default(), typed_ahead: Vec::new(), format_error: str::to_owned, diagnostic: aster_proto::ssh_diagnostic::Diagnostic::english }
    }

    pub fn with_error_formatter(mut self, format_error: fn(&str) -> String) -> Self {
        self.format_error = format_error;
        self
    }

    pub fn print(&self, text: &str) {
        let _ = self.out.send(crlf(text).into_bytes());
    }

    fn service(&self, color: u8, text: &str) {
        let mut output = String::new();
        for line in text.lines() {
            use std::fmt::Write;
            let _ = write!(output, "\x1b[{color}m");
            output.extend((self.format_error)(line).chars().filter(|c| !c.is_control()));
            output.push_str("\x1b[0m\r\n");
        }
        let _ = self.out.send(output.into_bytes());
    }

    pub fn note(&self, text: &str) {
        let _ = self.out.send(dimmed(text, usize::MAX).0);
    }

    pub fn warn(&self, text: &str) {
        self.service(33, text);
    }

    pub fn error(&self, text: &str) {
        self.service(31, text);
    }

    pub(crate) fn sink(&self) -> Sender<Vec<u8>> {
        (*self.out).clone()
    }

    pub fn write(&self, bytes: Vec<u8>) {
        let _ = self.out.send(bytes);
    }

    pub async fn next(&mut self) -> Option<Input> {
        let input = self.input.as_mut()?.recv().await;
        match &input {
            Some(Input::Resize(c, r)) => self.size = (*c, *r),
            Some(Input::Close) | None => self.closed = true,
            _ => {}
        }
        input
    }

    pub(crate) fn forget_typed_ahead(&mut self) { self.typed_ahead.clear(); }

    pub async fn ask(&mut self, prompt: &str, echo: bool) -> Option<String> {
        self.print(prompt);
        let mut editor = InputProcessor::new(InputMode::Readline);
        loop {
            let input = if self.typed_ahead.is_empty() { self.next().await? } else { Input::Data(std::mem::take(&mut self.typed_ahead)) };
            match input {
                Input::Data(mut bytes) => {
                    if let Some(end) = bytes.iter().position(|byte| matches!(byte, b'\r' | b'\n')) {
                        let next = end + if bytes[end..].starts_with(b"\r\n") { 2 } else { 1 };
                        self.typed_ahead = bytes.split_off(next);
                        bytes.truncate(end + 1);
                    }
                    let p = editor.feed(&bytes);
                    if p.send == [3] {
                        if echo { self.write(p.echo); } else { self.write(b"^C\r\n".to_vec()); }
                        return None;
                    }
                    if echo {
                        self.write(p.echo);
                    }
                    if let Some(line) = p.send.strip_suffix(b"\r") {
                        if !echo {
                            self.write(b"\r\n".to_vec());
                        }
                        return Some(String::from_utf8_lossy(line).into_owned());
                    }
                }
                Input::Typed(_) | Input::Transfer(..) | Input::RemoteShell(_) | Input::Resize(..) | Input::Sftp(_) | Input::Interactive(_) | Input::HostKey(_) | Input::Forward(_) => {}
                Input::Close => return None,
            }
        }
    }

    pub async fn ask_interactive(&mut self, challenge: InteractiveChallenge) -> Option<InteractiveAnswer> {
        let id = challenge.id;
        if let Some(tx) = &self.interactive {
            let count = challenge.prompts.len();
            if count == 0 && challenge.name.trim().is_empty() && challenge.instructions.trim().is_empty() {
                return Some(InteractiveAnswer { id, answers: Some(Vec::new()), remember: false });
            }
            tx.send(SshEvent::Challenge(challenge)).ok()?;
            loop {
                match self.next().await? {
                    Input::Interactive(answer) if answer.id == id && answer.answers.as_ref().is_none_or(|items| items.len() == count) => return Some(answer),
                    Input::Data(bytes) if bytes.contains(&3) => return None,
                    Input::Close => return None,
                    _ => {}
                }
            }
        }
        for text in [challenge.name, challenge.instructions] {
            if !text.trim().is_empty() { self.note(text.trim_end()); }
        }
        let mut answers = Vec::with_capacity(challenge.prompts.len());
        for prompt in challenge.prompts {
            answers.push(self.ask(&prompt.label, prompt.echo).await?);
        }
        Some(InteractiveAnswer { id, answers: Some(answers), remember: false })
    }

    pub(crate) fn has_panel(&self) -> bool {
        self.interactive.is_some()
    }

    pub(crate) fn show_host_key(&self, prompt: HostKeyPrompt) -> bool {
        self.interactive.as_ref().is_some_and(|tx| tx.send(SshEvent::HostKey(prompt)).is_ok())
    }

    pub(crate) async fn host_key_answer(&mut self, id: u64) -> HostKeyDecision {
        loop {
            match self.next().await {
                Some(Input::HostKey(answer)) if answer.id == id => return answer.decision,
                Some(Input::Data(bytes)) if bytes.contains(&3) => return HostKeyDecision::Cancel,
                Some(Input::Close) | None => return HostKeyDecision::Cancel,
                _ => {}
            }
        }
    }

    pub(crate) fn finish_interactive(&self) {
        if let Some(tx) = &self.interactive { let _ = tx.send(SshEvent::Finished); }
    }

    pub(crate) fn forward_status(&self, statuses: Vec<aster_proto::ssh_forward::ForwardStatus>) {
        if let Some(tx) = &self.forwards { let _ = tx.send(SshEvent::Forwards(statuses)); }
    }
}

#[cfg(test)]
#[path = "../test/console.rs"]
mod tests;
