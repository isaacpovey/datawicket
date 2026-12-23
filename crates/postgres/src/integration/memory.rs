use std::{num::NonZeroU64, process::Command, time::Duration};

use datawicket_core::engine::{Limits, RunEvent, RunHandle, RunRequest, RunSummary};

use super::{
    console::Console,
    server::{Server, room},
};

const LIMIT_KILOBYTES: u64 = 100_000;

/// Of this whole process.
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

/// The reader stops for a while, so that everything that can be buffered is, and then goes on
/// slowly. Returns the most memory this process had.
async fn read_slowly(mut handle: RunHandle) -> (RunSummary, u64) {
    tokio::time::sleep(Duration::from_secs(5)).await;
    let mut peak = resident_kilobytes();
    for received in 1_u32.. {
        let event = handle.events.recv().await.unwrap();
        if let RunEvent::Finished(result) = event {
            return (result.unwrap(), peak);
        }
        if received.is_multiple_of(20) {
            tokio::time::sleep(Duration::from_millis(5)).await;
            peak = peak.max(resident_kilobytes());
        }
    }
    unreachable!("a run ends with Finished")
}

/// The query to measure, and how many rows it gives.
const SOURCE: &str = "DATAWICKET_TEST_SOURCE";
const ROWS: &str = "DATAWICKET_TEST_ROWS";

#[tokio::test(flavor = "multi_thread")]
#[ignore = "a_slow_reader_costs_little starts it"]
async fn measure() {
    let source = std::env::var(SOURCE).unwrap();
    let rows: u64 = std::env::var(ROWS).unwrap().parse().unwrap();
    let server = Server::start("18").await;
    let console = Console::open(&server).await;
    let request = console.request(&source);
    let request = RunRequest {
        limits: Limits {
            rows: NonZeroU64::new(2 * rows).unwrap(),
            time: Duration::from_secs(300),
            ..request.limits
        },
        ..request
    };
    let handle = console.session.run(request).await.unwrap();
    let (summary, peak) = read_slowly(handle).await;
    assert_eq!((summary.returned, summary.truncated), (rows, false));
    assert!(peak < LIMIT_KILOBYTES, "used {peak} kB");
}

/// Each in its own process, because the allocator keeps what other tests have used.
#[tokio::test(flavor = "multi_thread")]
async fn a_slow_reader_costs_little() {
    // About 180 MB of text.
    let narrow =
        "select id, repeat('x', 150) as note, now() as at from generate_series(1, 1000000) id";
    // Nulls take almost nothing on the wire, but as much as any other value once decoded.
    let columns = ["null::int4"; 100].join(", ");
    let nulls = format!("select {columns} from generate_series(1, 1000000)");
    let large = "select repeat('x', 3000000) from generate_series(1, 100)";
    let _room = room().await;
    for (source, rows) in [(narrow, "1000000"), (&nulls, "1000000"), (large, "100")] {
        let output = Command::new(std::env::current_exe().unwrap())
            .args(["--exact", "--ignored", "integration::memory::measure"])
            .env(SOURCE, source)
            .env(ROWS, rows)
            .output()
            .unwrap();
        let report = String::from_utf8_lossy(&output.stdout);
        assert!(report.contains("1 passed"), "{source}: {report}");
    }
}
