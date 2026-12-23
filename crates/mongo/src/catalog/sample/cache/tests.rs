use std::sync::atomic::{AtomicU32, Ordering};

use tokio::{join, time::sleep};

use super::*;

fn sample(bytes: usize) -> Sample {
    Sample {
        documents: Some(0),
        fields: vec![],
        relations: vec![],
        bytes,
        taken_at: Instant::now(),
    }
}

/// Counts how often a sample is taken.
#[derive(Default)]
struct Source {
    samples: Samples,
    taken: AtomicU32,
}

impl Source {
    async fn get(&self, (collection, age): (&str, Age), bytes: usize) -> u32 {
        let namespace = Namespace {
            database: "activity".to_owned(),
            collection: collection.to_owned(),
        };
        let wanted = Wanted {
            namespace: &namespace,
            kind: Some(CollectionKind::Collection),
            age,
        };
        let take = async {
            sleep(Duration::from_secs(1)).await;
            self.taken.fetch_add(1, Ordering::Relaxed);
            Ok(sample(bytes))
        };
        self.samples.get(wanted, take).await.unwrap();
        self.taken.load(Ordering::Relaxed)
    }

    async fn recent(&self, collection: &str) -> u32 {
        self.get((collection, Age::Recent), 1).await
    }
}

#[tokio::test(start_paused = true)]
async fn a_sample_is_kept_for_ten_minutes() {
    let source = Source::default();
    assert_eq!(source.recent("carts").await, 1);
    sleep(Duration::from_secs(10 * 60 - 1)).await;
    assert_eq!(source.recent("carts").await, 1);
    assert_eq!(source.recent("users").await, 2);
    sleep(Duration::from_secs(1)).await;
    assert_eq!(source.recent("carts").await, 3);

    assert_eq!(source.get(("carts", Age::New), 1).await, 4);
    assert_eq!(source.recent("carts").await, 4);
    source.samples.clear();
    assert_eq!(source.recent("carts").await, 5);
}

#[tokio::test(start_paused = true)]
async fn calls_at_the_same_time_share_one_sample() {
    let source = Source::default();
    join!(
        source.recent("carts"),
        source.recent("carts"),
        source.get(("carts", Age::New), 1),
    );
    assert_eq!(source.taken.load(Ordering::Relaxed), 1);

    // Whoever waits takes over from a call that was stopped
    let stopped = tokio::time::timeout(Duration::from_millis(500), source.recent("users"));
    let (stopped, taken) = join!(stopped, source.recent("users"));
    assert!(stopped.is_err());
    assert_eq!(taken, 2);
}

#[tokio::test(start_paused = true)]
async fn samples_have_a_limit_together() {
    let source = Source::default();
    let half = MAX_BYTES / 2 - SAMPLE_BYTES;
    source.get(("carts", Age::Recent), half).await;
    source.get(("users", Age::Recent), half).await;
    assert_eq!(source.recent("carts").await, 2);
    source.get(("events", Age::Recent), half).await;
    assert_eq!(source.recent("users").await, 3);
    assert_eq!(source.recent("carts").await, 4);
}

#[tokio::test(start_paused = true)]
async fn a_sample_that_was_taken_again_is_not_the_oldest() {
    let source = Source::default();
    let half = MAX_BYTES / 2 - SAMPLE_BYTES;
    source.get(("carts", Age::Recent), half).await;
    source.get(("users", Age::Recent), half).await;
    source.get(("carts", Age::New), half).await;
    source.get(("events", Age::Recent), half).await;
    assert_eq!(source.recent("carts").await, 4);
    assert_eq!(source.recent("users").await, 5);
}

#[tokio::test(start_paused = true)]
async fn what_is_known_is_found_without_looking_at_the_rest() {
    let source = Source::default();
    source.recent("carts").await;
    for number in 0..50_000 {
        let namespace = Namespace {
            database: "activity".to_owned(),
            collection: format!("made_up_{number}"),
        };
        let empty = OnceCell::new_with(Some(Arc::new(sample(0))));
        source.samples.slots().insert(namespace, Arc::new(empty));
    }
    let started = std::time::Instant::now();
    for _ in 0..2000 {
        assert_eq!(source.recent("carts").await, 1);
    }
    assert!(started.elapsed().as_secs() < 2, "{:?}", started.elapsed());
}

#[tokio::test(start_paused = true)]
async fn samples_without_fields_have_a_limit_too() {
    let samples = Samples::default();
    for number in 0..100_000 {
        let namespace = Namespace {
            database: "activity".to_owned(),
            collection: format!("made_up_{number}"),
        };
        let empty = OnceCell::new_with(Some(Arc::new(sample(0))));
        samples.slots().insert(namespace, Arc::new(empty));
    }
    samples.forget_oldest();
    let kept = samples.slots().len();
    assert!(kept > 1000 && kept * 1024 <= MAX_BYTES, "{kept}");
}
