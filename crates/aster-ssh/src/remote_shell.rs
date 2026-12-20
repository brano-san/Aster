use crate::client::Conn;
use aster_proto::remote_shell::{Command, Error, Report};
use aster_proto::ssh::SshEvent;
use russh::ChannelMsg;
use std::sync::{Arc, atomic::{AtomicU64, Ordering}};
use std::time::Duration;
use tokio::sync::mpsc;

const START: &str = "# >>> aster >>>";
const END: &str = "# <<< aster <<<";
const SESSION_INFO: &str = "sh -c 'uname -a; uptime; free -h 2>/dev/null; df -h . 2>/dev/null; exit 0'";
const LIMIT: usize = 1024 * 1024;
static TOKEN: AtomicU64 = AtomicU64::new(1);

struct Plan {
    token: u64,
    file: &'static str,
    before: Option<String>,
    after: String,
}

fn hook(shell: &str) -> Result<(&'static str, String), Error> {
    let (path, body) = aster_proto::remote_shell::integration(shell)?;
    Ok((path, format!("{START}\n{}\n{END}\n", body.trim_end())))
}

fn edit(original: &str, block: Option<&str>) -> Result<(String, String, String), Error> {
    let mut begin = None;
    let mut range = None;
    let mut pos = 0;
    for line in original.split_inclusive('\n') {
        let next = pos + line.len();
        match line.trim_end_matches(['\r','\n']) {
            START if begin.is_none() && range.is_none() => begin = Some(pos),
            END if begin.is_some() => range = Some(begin.take().unwrap()..next),
            START | END => return Err(Error::Ambiguous),
            _ => {}
        }
        pos = next;
    }
    if begin.is_some() { return Err(Error::Incomplete); }
    let mut range = range.unwrap_or(original.len()..original.len());
    if block.is_none() && !range.is_empty() && range.end == original.len() && range.start > LIMIT {
        let newline = if original[..range.start].ends_with("\r\n") { "\r\n" } else { "\n" };
        if range.start == LIMIT + newline.len() && original.is_char_boundary(LIMIT) && !original[..LIMIT].ends_with('\n') {
            range.start = LIMIT;
        }
    }
    let removed = original[range.clone()].to_owned();
    if removed.chars().any(|c| c.is_control() && !matches!(c, '\t' | '\n' | '\r')) || removed.replace("\r\n", "\n").contains('\r') {
        return Err(Error::Control);
    }
    let mut added = block.unwrap_or_default().to_owned();
    if !added.is_empty() && range.start > 0 && !original[..range.start].ends_with('\n') { added.insert(0, '\n'); }
    if original.contains("\r\n") { added = added.replace('\n', "\r\n"); }
    if original.len() - range.len() + added.len() > LIMIT { return Err(Error::Limit); }
    let mut after = original.to_owned();
    after.replace_range(range, &added);
    Ok((after, removed, added))
}

struct ActiveChannel(Option<russh::ChannelWriteHalf<russh::client::Msg>>);

impl Drop for ActiveChannel {
    fn drop(&mut self) {
        if let Some(writer) = self.0.take() {
            tokio::spawn(async move {
                let _ = tokio::time::timeout(Duration::from_secs(2), writer.close()).await;
            });
        }
    }
}

pub(super) async fn execute(conn: &Conn, command: &str, input: &[&[u8]], limit: usize) -> Result<Vec<u8>, Error> {
    let exchange = async {
        let channel = conn.open_session().await.map_err(|e| Error::Detail(e.to_string()))?;
        let (mut rx, writer) = channel.split();
        let mut active = ActiveChannel(Some(writer));
        let tx = active.0.as_ref().unwrap();
        tx.exec(true, command).await.map_err(|e| Error::Detail(e.to_string()))?;
        let send = async {
            for block in input.iter().flat_map(|part| part.chunks(32 * 1024)) { tx.data_bytes(block.to_vec()).await.map_err(|e| Error::Detail(e.to_string()))?; }
            tx.eof().await.map_err(|e| Error::Detail(e.to_string()))
        };
        let receive = async {
            let mut out = Vec::new();
            let mut err = Vec::new();
            let mut status = None;
            while let Some(message) = rx.wait().await {
                match message {
                    ChannelMsg::Data { data } if out.len() + data.len() <= limit => out.extend_from_slice(&data),
                    ChannelMsg::Data { .. } => return Err(Error::Limit),
                    ChannelMsg::ExtendedData { data, .. } => err.extend(data.iter().take(2048usize.saturating_sub(err.len()))),
                    ChannelMsg::ExitStatus { exit_status } => status = Some(exit_status),
                    ChannelMsg::Failure | ChannelMsg::ExitSignal { .. } => return Err(Error::Command),
                    ChannelMsg::Close => break,
                    _ => {}
                }
            }
            if status == Some(0) { Ok(out) } else {
                let message: String = String::from_utf8_lossy(&err).chars().filter(|c| !c.is_control()).collect();
                Err(match status { Some(code) => Error::Exit(code,message), None if message.is_empty() => Error::Command, None => Error::Detail(message) })
            }
        };
        let ((), output) = tokio::try_join!(send, receive)?;
        active.0.take();
        Ok(output)
    };
    tokio::time::timeout(Duration::from_secs(30), exchange).await.map_err(|_| Error::Timeout)?
}

async fn preview(conn: &Conn, install: bool) -> Result<(Option<Plan>, Report), Error> {
    let shell = execute(conn, "echo $SHELL", &[], 1024).await?;
    let (file, block) = hook(std::str::from_utf8(&shell).map_err(|_| Error::Encoding)?)?;
    let read = format!(r#"sh -c 'cd "$HOME" || exit 1; f={file}; if test -f "$f"; then printf 1 && cat "$f"; elif test -e "$f" || test -L "$f"; then exit 1; else printf 0; fi'"#);
    let allowance = if install { 0 } else { 64 * 1024 };
    let bytes = execute(conn, &read, &[], LIMIT + allowance + 1).await?;
    let before = match bytes.split_first() {
        Some((b'0', [])) => None,
        Some((b'1', tail)) => Some(std::str::from_utf8(tail).map_err(|_| Error::Encoding)?.to_owned()),
        _ => return Err(Error::Startup),
    };
    let (after, removed, added) = edit(before.as_deref().unwrap_or_default(), install.then_some(&block))?;
    if removed == added { return Ok((None, Report::Unchanged)); }
    let token = TOKEN.fetch_add(1, Ordering::Relaxed);
    Ok((Some(Plan { token, file, before, after }), Report::Preview { token, file: format!("~/{file}"), removed, added }))
}

fn update_script(file: &str, exists: bool, len: usize, size: usize) -> String {
    let total = len + size;
    let block = len.max(1);
    let count = usize::from(len != 0);
    let dir = file.rsplit_once('/').map_or(".", |(dir, _)| dir);
    format!(r#"sh -c 'set -eu
cd "$HOME"
umask 077
mkdir -p {dir}
f={file}
links=0
while test -L "$f"; do
    links=$((links + 1))
    test "$links" -le 40 || exit 1
    d=$(cd -P "$(dirname "$f")" && pwd -P)
    target=$(readlink "$d/$(basename "$f")")
    case "$target" in /*) f=$target ;; *) f=$d/$target ;; esac
done
d=$(cd -P "$(dirname "$f")" && pwd -P)
f=$d/$(basename "$f")
w=$(mktemp -d "$d/.aster-hook.XXXXXXXX")
trap "rm -f -- \"\$w/input\" \"\$w/before\" \"\$w/next\"; rmdir -- \"\$w\"" EXIT
cat > "$w/input"
test "$(wc -c < "$w/input")" -eq {total} || exit 1
exec 3< "$w/input"
dd bs={block} count={count} 2>/dev/null <&3 > "$w/before"
test "$(wc -c < "$w/before")" -eq {len} || exit 1
if {exists}; then cp -p "$f" "$w/next"; fi
cat <&3 > "$w/next"
exec 3<&-
test "$(wc -c < "$w/next")" -eq {size} || exit 1
if {exists}; then cmp -s "$w/before" "$f" || exit 3; mv -f "$w/next" "$f"
else ln "$w/next" "$f"; fi'"#)
}

async fn apply(conn: &Conn, plan: Plan) -> Result<Report, Error> {
    let file = plan.file;
    let exists = plan.before.is_some();
    let before = plan.before.unwrap_or_default();
    let len = before.len();
    let size = plan.after.len();
    let input = [before.as_bytes(), plan.after.as_bytes()];
    let script = update_script(file, exists, len, size);
    execute(conn, &script, &input, 4096).await.map_err(|error| match error {
        Error::Exit(3,_) => Error::StartupChanged,
        other => other,
    })?;
    Ok(Report::Applied)
}

pub(super) struct Worker {
    stop: tokio_util::sync::CancellationToken,
    commands: mpsc::Sender<Command>,
}

impl Drop for Worker {
    fn drop(&mut self) { self.stop.cancel(); }
}

impl Worker {
    #[cfg(test)]
    pub fn queue(&self) -> mpsc::WeakSender<Command> { self.commands.downgrade() }

    pub fn try_send(&self, command: Command) -> Result<(), mpsc::error::TrySendError<Command>> {
        self.commands.try_send(command)
    }
}

pub(super) fn worker(conn: Arc<Conn>, events: crossbeam_channel::Sender<SshEvent>, stop: tokio_util::sync::CancellationToken) -> Worker {
    let closed = stop.clone();
    let (send, mut receive) = mpsc::channel(4);
    tokio::spawn(async move {
        let mut pending: Option<Plan> = None;
        loop {
            let command = tokio::select! {
                biased;
                _ = closed.cancelled() => break,
                command = receive.recv() => match command { Some(command) => command, None => break },
            };
            let result = match command {
                Command::Preview { install } => {
                    pending = None;
                    tokio::select! {
                        biased;
                        _ = closed.cancelled() => break,
                        result = preview(&conn, install) => result.map(|(plan, report)| { pending = plan; report }),
                    }
                }
                Command::SessionInfo => tokio::select! {
                    biased;
                    _ = closed.cancelled() => break,
                    result = execute(&conn, SESSION_INFO, &[], 65536) => result.map(|out| Report::SessionInfo(String::from_utf8_lossy(&out).into_owned())),
                },
                Command::Apply(token) => match pending.take().filter(|p| p.token == token) {
                    Some(_) if closed.is_cancelled() => break,
                    Some(plan) => apply(&conn, plan).await,
                    None => Err(Error::Expired),
                },
            };
            if events.send(SshEvent::RemoteShell(result.unwrap_or_else(Report::Error))).is_err() { break; }
        }
    });
    Worker { stop, commands: send }
}

#[cfg(test)]
#[path = "../test/remote_shell.rs"]
mod tests;
