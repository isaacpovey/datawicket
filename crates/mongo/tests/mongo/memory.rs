use std::{process::Command, thread};

use datawicket_mongo::{to_bson, to_value};
use mongodb::bson::{
    Binary, RawBsonRef, RawDocumentBuf, RawJavaScriptCodeWithScope, rawdoc, spec::BinarySubtype,
};

const LARGE_BYTES: usize = 10_000_000;
const SCOPES: usize = 100;
/// Several copies of the large value, but far from one for each scope.
const LIMIT_KILOBYTES: u64 = 200_000;

/// Of this whole process.
fn resident_kilobytes() -> u64 {
    let output = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .unwrap();
    let text = String::from_utf8(output.stdout).unwrap();
    text.trim().parse().unwrap()
}

fn large_value_under_many_scopes() -> RawDocumentBuf {
    let large = Binary {
        subtype: BinarySubtype::Generic,
        bytes: vec![7; LARGE_BYTES],
    };
    (0..SCOPES).fold(rawdoc! { "large": large }, |scope, _| {
        let code = RawJavaScriptCodeWithScope {
            code: String::new(),
            scope,
        };
        rawdoc! { "f": code }
    })
}

#[test]
#[ignore = "nested_scopes_do_not_multiply_memory starts it"]
fn measure() {
    let document = large_value_under_many_scopes();
    let peak = thread::scope(|threads| {
        let work = threads.spawn(|| {
            let value = to_value(RawBsonRef::Document(&document)).unwrap();
            to_bson(&value).unwrap()
        });
        let mut peak = resident_kilobytes();
        while !work.is_finished() {
            peak = peak.max(resident_kilobytes());
        }
        work.join().unwrap();
        peak
    });
    assert!(peak < LIMIT_KILOBYTES, "used {peak} kB");
}

/// In its own process, because the allocator keeps what other tests have used.
#[test]
fn nested_scopes_do_not_multiply_memory() {
    let output = Command::new(std::env::current_exe().unwrap())
        .args(["--exact", "--ignored", "memory::measure"])
        .output()
        .unwrap();
    let report = String::from_utf8_lossy(&output.stdout);
    assert!(report.contains("1 passed"), "{report}");
}
