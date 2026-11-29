use std::time::Duration;
use tokio::sync::watch;

/// Coalesce changes for a fixed window, not until input goes quiet.
/// This keeps live statistics moving even during uninterrupted typing.
pub(crate) async fn next_refresh(changes: &mut watch::Receiver<()>, interval: Duration) -> bool {
    if changes.changed().await.is_err() {
        return false;
    }
    tokio::time::sleep(interval).await;
    let _ = changes.borrow_and_update();
    true
}

#[cfg(test)]
mod tests {
    use super::*;

    #[tokio::test]
    async fn continuous_input_cannot_postpone_refresh() {
        let (tx, mut changes) = watch::channel(());
        let producer = tokio::spawn(async move {
            for _ in 0..100 {
                tx.send_modify(|_| ());
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
        });
        let refreshed = tokio::time::timeout(
            Duration::from_millis(150),
            next_refresh(&mut changes, Duration::from_millis(20)),
        )
        .await
        .expect("continuous input must not starve the UI");
        assert!(refreshed);
        assert!(!producer.is_finished());
        producer.abort();
    }

    #[tokio::test]
    async fn no_input_does_not_generate_refreshes() {
        let (_tx, mut changes) = watch::channel(());
        assert!(tokio::time::timeout(
            Duration::from_millis(20),
            next_refresh(&mut changes, Duration::from_millis(1)),
        )
        .await
        .is_err());
    }
}
