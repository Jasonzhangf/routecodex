// @chip:circuit-pure
#[cfg(test)]
mod tests {
    use super::super::*;

    #[test]
    fn slot_store_enforces_per_key_cap_releases_on_drop_and_reclaims_stale() {
        let store = SlotStore::new();
        let pid = ProviderId::parse("omlx").expect("valid provider id");
        let g1 = store.try_acquire_key(&pid, "k1", 2, 60_000).expect("slot 1");
        let g2 = store.try_acquire_key(&pid, "k1", 2, 60_000).expect("slot 2");
        let gk2 = store
            .try_acquire_key(&pid, "k2", 1, 60_000)
            .expect("k2 isolated");
        assert!(store.try_acquire_key(&pid, "k1", 2, 60_000).is_none());
        assert_eq!(store.active_count_for_key(&pid, "k1", 60_000), 2);
        assert_eq!(store.active_count(&pid, 60_000), 3);
        assert_eq!(
            store.in_flight_snapshot(60_000),
            vec![("omlx".to_owned(), 3)]
        );
        drop(g1);
        drop(gk2);
        assert_eq!(store.active_count_for_key(&pid, "k1", 60_000), 1);
        assert_eq!(store.active_count(&pid, 60_000), 1);
        drop(g2);

        let _stale = store.try_acquire_key(&pid, "k1", 1, 1).expect("stale slot");
        std::thread::sleep(Duration::from_millis(5));
        assert_eq!(store.active_count_for_key(&pid, "k1", 1), 0);
        assert!(store.try_acquire_key(&pid, "k1", 1, 1).is_some());
    }

    #[tokio::test]
    async fn fifo_queue_promotes_on_drop_and_local_overload_escalates() {
        let store = Arc::new(SlotStore::new());
        let pid = ProviderId::parse("omlx").expect("valid provider id");
        let t1 = store.enqueue_fifo_waiter(&pid, "default");
        let t2 = store.enqueue_fifo_waiter(&pid, "default");
        assert!(store.is_fifo_head(&t1));
        assert!(!store.is_fifo_head(&t2));
        assert!(store.is_blocked_for_selection(&pid, "default", Some(4), 60_000));

        let waiter = tokio::spawn({
            let s = Arc::clone(&store);
            let p = pid.clone();
            async move {
                s.wait_until_fifo_head(&t2).await;
                assert!(s.is_fifo_head(&t2));
                p
            }
        });
        tokio::time::sleep(Duration::from_millis(15)).await;
        drop(t1);
        tokio::time::timeout(Duration::from_secs(1), waiter)
            .await
            .expect("head drop promotes t2")
            .unwrap();

        let (o1, d1) = store.record_local_overload(&pid, "default", &[25, 50]);
        let (o2, d2) = store.record_local_overload(&pid, "default", &[25, 50]);
        assert_eq!((o1, d1), (1, Duration::from_millis(25)));
        assert_eq!((o2, d2), (2, Duration::from_millis(50)));
        assert!(store.local_backoff_until(&pid, "default").is_some());
        store.record_local_success(&pid, "default");
        assert!(store.local_backoff_until(&pid, "default").is_none());
    }
}
