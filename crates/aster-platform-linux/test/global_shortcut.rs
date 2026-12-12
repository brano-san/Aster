use super::*;

struct Closed;

impl Stream for Closed {
    type Item = ();

    fn poll_next(self: Pin<&mut Self>, _: &mut std::task::Context<'_>) -> Poll<Option<()>> {
        Poll::Ready(Some(()))
    }
}

#[test]
fn silent_requests_expire_and_close_precedes_activation() {
    tokio::runtime::Builder::new_current_thread().enable_all().build().unwrap().block_on(async {
        assert!(reply_within::<()>(std::future::pending(), Duration::ZERO).await.is_err());
        assert_eq!(while_open(&mut Closed, std::future::ready(1)).await, None);
    });
}
