use std::{num::NonZeroU64, process::Command, time::Duration};

use datawicket_core::engine::{Limits, RunEvent, RunHandle, RunRequest, RunSummary};

use super::{console::Console, server::Server};

const ROWS: u64 = 1_000_000;
const LIMIT_KILOBYTES: u64 = 100_000;

/// Of this whole process, so the test does not run next to others.
fn resident_kilobytes() -> u64 {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    String::from_utf8(output.stdout)
        .unwrap()
        .trim()
        .parse()
        .unwrap()
}

#[tokio::test(flavor = "multi_thread")]
async fn a_slow_reader_of_a_million_rows_costs_little() {
    let server = Server::start_alone("18").await;
    let console = Console::open(&server).await;
    // About 180 MB of text.
    let request = console.request(
        "select id, repeat('x', 150) as note, now() as at from generate_series(1, 1000000) id",
    );
    let request = RunRequest {
        limits: Limits {
            rows: NonZeroU64::new(2 * ROWS).unwrap(),
            time: Duration::from_secs(300),
            ..request.limits
        },
        ..request
    };
    let handle = console.session.run(request).await.unwrap();
    let (summary, peak) = read_slowly(handle).await;
    assert_eq!((summary.returned, summary.truncated), (ROWS, false));
    assert!(peak < LIMIT_KILOBYTES, "used {peak} kB");
}

/// Returns the most memory this process had while reading.
async fn read_slowly(mut handle: RunHandle) -> (RunSummary, u64) {
    let mut peak = 0;
    loop {
        let event = handle.events.recv().await.unwrap();
        if let RunEvent::Finished(result) = event {
            return (result.unwrap(), peak);
        }
        tokio::time::sleep(Duration::from_millis(5)).await;
        peak = peak.max(resident_kilobytes());
    }
}
