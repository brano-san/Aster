use super::*;

#[test]
fn notification_handles_early_click_foreign_id_and_owner_change() {
    let click = Message::signal(PATH, SERVICE, "ActionInvoked").sender(":1.2").build(&(7u32, "default")).unwrap();
    assert_eq!(outcome(signal(&click).unwrap(), ":1.2", 7), Some(true));
    assert_eq!(outcome(signal(&click).unwrap(), ":1.3", 7), None);
    assert_eq!(outcome(signal(&click).unwrap(), ":1.2", 8), None);
    let closed = Message::signal(PATH, SERVICE, "NotificationClosed").sender(":1.2").build(&(7u32, 2u32)).unwrap();
    assert_eq!(outcome(signal(&closed).unwrap(), ":1.2", 7), Some(false));
    let change = |old: &str| Message::signal(BUS_PATH, BUS, "NameOwnerChanged").sender(BUS).build(&(SERVICE, old, ":1.3")).unwrap();
    assert_eq!(signal(&change("")), None);
    assert_eq!(outcome(signal(&change(":1.2")).unwrap(), ":1.2", 7), Some(false));
    assert_eq!(outcome(signal(&change(":1.2")).unwrap(), ":1.3", 7), None);
    assert_eq!(escaped("<a>\n&"), "&lt;a&gt;&amp;");
}

struct Signals(Option<Message>);

impl Stream for Signals {
    type Item = zbus::Result<Message>;

    fn poll_next(mut self: Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<Option<Self::Item>> {
        self.0.take().map_or(Poll::Pending, |message| Poll::Ready(Some(Ok(message))))
    }
}

#[test]
fn notification_handles_early_click_withdrawal_and_timeout() {
    let runtime = tokio::runtime::Builder::new_current_thread().enable_time().build().unwrap();
    runtime.block_on(async {
        let click = Message::signal(PATH, SERVICE, "ActionInvoked").sender(":1.2").build(&(7u32, "default")).unwrap();
        let mut stream = Signals(Some(click.clone()));
        let reply = async {
            tokio::task::yield_now().await;
            Ok(click)
        };
        let (_, early) = with_early_signals(&mut stream, reply).await.unwrap();
        assert_eq!(early, [Signal::Action(":1.2".into(), 7)]);
        let mut closed = false;
        let close = async { closed = true; Ok(()) };
        assert!(!follow(stream, early, ":1.2", 7, || true, close).await.unwrap());
        assert!(closed);
        let waiting = follow(Signals(None), vec![], ":1.2", 7, || false, async { panic!() });
        let result = crate::desktop::bus_call(Duration::ZERO, waiting).await;
        assert_eq!(result.unwrap_err().kind(), io::ErrorKind::TimedOut);
    });
}
