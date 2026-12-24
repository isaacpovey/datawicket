use datawicket_core::catalog::{Enforces, Index, ObjectDetail, Scans};
use time::{OffsetDateTime, macros::date};

use super::{super::facts::*, index, orders};

fn used(count: u64, index: Index) -> Option<UseCount> {
    let index = Index {
        scans: Some(Scans {
            count,
            since: Some(OffsetDateTime::from_unix_timestamp(1_796_300_000).unwrap()),
        }),
        ..index
    };
    index_facts(&index).use_count
}

#[test]
fn an_index_without_scans_is_never_used() {
    let plain = || index("orders_note", &["note"]);
    assert_eq!(
        used(4_100_000, plain()),
        Some(UseCount::Times("4.1M".into()))
    );
    let since = Some(date!(2026 - 12 - 03));
    assert_eq!(used(0, plain()), Some(UseCount::Never(since)));
    for enforces in [Enforces::UniqueValues, Enforces::Exclusion] {
        let index = Index {
            enforces: Some(enforces),
            ..plain()
        };
        // It does something without any query.
        assert_eq!(used(0, index), Some(UseCount::Times("0".into())));
    }
    // The server did not say.
    assert_eq!(index_facts(&plain()).use_count, None);
}

#[test]
fn keys_are_marked_and_lead_to_their_table() {
    let columns = columns(&orders());
    let keys: Vec<_> = columns.iter().map(|it| it.key).collect();
    let foreign = Some(Key::Foreign);
    assert_eq!(keys, [Some(Key::Primary), foreign, foreign, None, None]);
    let tables: Vec<_> = columns.iter().flat_map(|it| &it.points_to).collect();
    assert_eq!(
        tables,
        [&super::table("customers"), &super::table("stores")]
    );
}

#[test]
fn how_large_leaves_out_what_is_not_known() {
    let large = |estimated_rows, size_bytes| {
        let orders = ObjectDetail {
            estimated_rows,
            size_bytes,
            ..orders()
        };
        how_large(&orders, "row").map(|it| it.to_string())
    };
    let words = |words: &str| Some(words.to_owned());
    assert_eq!(
        large(Some(1_200_000), Some(412_000_000)),
        words("1.2M rows, 412 MB")
    );
    assert_eq!(large(Some(1), None), words("1 row"));
    assert_eq!(large(None, Some(500)), words("500 B"));
    assert_eq!(large(None, None), None);
}
