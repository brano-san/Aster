use aster_core::input::Event;
use aster_core::notifications::Notification;
use std::io::{self, BufRead};
use std::process::Stdio;
use std::time::{Duration, Instant};

pub(crate) fn show(notification: &Notification) -> io::Result<Option<Event>> {
    let mut body = String::new();
    for c in notification.body.chars().take(1024).filter(|c| !c.is_control()) {
        match c {
            '&' => body.push_str("&amp;"),
            '<' => body.push_str("&lt;"),
            '>' => body.push_str("&gt;"),
            _ => body.push(c),
        }
    }
    let mut child = crate::child_env::command("notify-send")
        .args(["--app-name=Aster", "--wait", "--print-id", "--expire-time=12000"])
        .arg(format!("--action=default={}", notification.action))
        .arg("--")
        .args([&notification.title, &body])
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .spawn()?;
    let deadline = Instant::now() + Duration::from_secs(60);
    let stdout = child.stdout.take().ok_or_else(|| io::Error::other("missing notification output"))?;
    let (send, receive) = std::sync::mpsc::channel();
    let reader = std::thread::spawn(move || {
        let mut lines = io::BufReader::new(stdout).lines();
        let id = lines.next().transpose()?.and_then(|line| line.trim().parse::<u32>().ok());
        let _ = send.send(id);
        Ok::<_, io::Error>(lines.map_while(Result::ok).any(|line| line.trim() == "default"))
    });
    let mut id = None;
    let status = loop {
        if id.is_none() { id = receive.try_recv().ok().flatten(); }
        if notification.is_withdrawn() {
            if let Some(id) = id {
                let result = close(id);
                let _ = child.kill();
                let _ = child.wait();
                return result.map(|()| None);
            }
        }
        if let Some(status) = child.try_wait()? { break status; }
        if Instant::now() >= deadline {
            let _ = child.kill();
            let _ = child.wait();
            return Ok(None);
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    if !status.success() {
        return Err(io::Error::other(format!("notification failed ({status})")));
    }
    let clicked = reader.join().map_err(|_| io::Error::other("notification reader stopped"))??;
    Ok(clicked.then_some(Event::NotificationClicked(notification.target)))
}

fn close(id: u32) -> io::Result<()> {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_all().build()?;
    runtime.block_on(crate::desktop::bus_call(Duration::from_secs(3), async {
        let bus = zbus::connection::Builder::session()?.method_timeout(Duration::from_secs(3)).build().await?;
        let proxy = zbus::Proxy::new(&bus, "org.freedesktop.Notifications", "/org/freedesktop/Notifications", "org.freedesktop.Notifications").await?;
        proxy.call::<_, _, ()>("CloseNotification", &(id,)).await
    }))
}
