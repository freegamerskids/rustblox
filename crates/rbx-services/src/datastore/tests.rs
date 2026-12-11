use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::atomic::{AtomicU64, Ordering};

use super::*;
use crate::value::UnsupportedType;

const T0: i64 = 1_735_689_600_000;
static NEXT_ROOT: AtomicU64 = AtomicU64::new(1);

fn temp_root() -> PathBuf {
    let id = NEXT_ROOT.fetch_add(1, Ordering::Relaxed);
    let path = std::env::temp_dir().join(format!(
        "rbx-services-datastore-{}-{id}",
        std::process::id()
    ));
    std::fs::create_dir_all(&path).expect("temp root");
    path
}

fn ready<T>(result: CallResult<T>) -> T {
    result.ready().expect("request should be ready")
}

fn meta(pairs: &[(&str, MetadataValue)]) -> BTreeMap<String, MetadataValue> {
    pairs
        .iter()
        .map(|(key, value)| ((*key).to_owned(), value.clone()))
        .collect()
}

#[test]
fn versioning_retention_and_tombstones_follow_the_vector() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("PlayerData", "global", DataStoreOptions::default())
        .expect("store");

    let mut options = DataStoreSetOptions::new();
    options
        .set_metadata(meta(&[("src", MetadataValue::String("join".to_owned()))]))
        .expect("metadata");
    let version1 = ready(
        store
            .set_async(
                T0,
                "k",
                &Value::str("a"),
                &[123],
                &options,
                Charge::Automatic,
            )
            .expect("set"),
    );
    assert_eq!(version1, "v0000000000000001-1735689600000");

    let (value, info) = ready(
        store
            .get_async(T0, "k", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("a"));
    assert_eq!(info.version, version1);
    assert_eq!(info.created_ms, T0);
    assert_eq!(info.updated_ms, T0);
    assert_eq!(info.user_ids, vec![123]);
    assert_eq!(
        info.metadata.get("src"),
        Some(&MetadataValue::String("join".to_owned()))
    );

    let version_same_hour = ready(
        store
            .set_async(
                T0 + 600_000,
                "k",
                &Value::str("b"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("set"),
    );
    assert_eq!(version_same_hour, version1);
    let (value, info) = ready(
        store
            .get_async(
                T0 + 600_000,
                "k",
                DataStoreGetOptions::default(),
                Charge::Automatic,
            )
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("b"));
    assert_eq!(info.created_ms, T0);
    assert_eq!(info.updated_ms, T0 + 600_000);

    let (value, info) = ready(
        store
            .get_version_async(T0 + 600_000, "k", &version1, Charge::Automatic)
            .expect("version"),
    )
    .expect("present");
    assert_eq!(value, Value::str("b"));
    assert_eq!(info.version, version1);

    let version2 = ready(
        store
            .set_async(
                T0 + 3_600_000,
                "k",
                &Value::str("c"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("set"),
    );
    assert_eq!(version2, "v0000000000000002-1735693200000");

    let (value, info) = ready(
        store
            .get_version_async(T0 + 3_600_000, "k", &version1, Charge::Automatic)
            .expect("version"),
    )
    .expect("present");
    assert_eq!(value, Value::str("b"));
    assert_eq!(info.created_ms, T0);
    assert_eq!(info.updated_ms, T0 + 600_000);

    let versions = ready(
        store
            .list_versions_async(T0 + 3_600_000, "k", true, None, None, 0, Charge::Automatic)
            .expect("versions"),
    );
    assert_eq!(versions.current_page().len(), 2);
    assert_eq!(versions.current_page()[0].version, version1);
    assert_eq!(versions.current_page()[1].version, version2);
    assert!(versions.current_page().iter().all(|item| !item.is_deleted));

    let (value, info) = ready(
        store
            .get_version_at_time_async(T0 + 3_600_001, "k", T0 + 1_800_000, Charge::Automatic)
            .expect("at time"),
    )
    .expect("present");
    assert_eq!(value, Value::str("b"));
    assert_eq!(info.version, version1);

    let (value, _) = ready(
        store
            .get_version_at_time_async(T0 + 3_600_001, "k", T0 + 1_000, Charge::Automatic)
            .expect("at time"),
    )
    .expect("present");
    assert_eq!(value, Value::str("b"));

    let removed = ready(
        store
            .remove_async(T0 + 7_200_000, "k", Charge::Automatic)
            .expect("remove"),
    )
    .expect("old value");
    assert_eq!(removed.value, Value::str("c"));
    assert_eq!(removed.info.expect("info").version, version2);

    assert!(
        ready(
            store
                .get_async(
                    T0 + 7_200_000,
                    "k",
                    DataStoreGetOptions::default(),
                    Charge::Automatic
                )
                .expect("get")
        )
        .is_none()
    );

    let tombstone = ready(
        store
            .get_version_async(
                T0 + 7_200_000,
                "k",
                "v0000000000000003-1735696800000",
                Charge::Automatic,
            )
            .expect("version"),
    )
    .expect("tombstone");
    assert_eq!(tombstone.0, Value::Null);
    assert_eq!(tombstone.1.created_ms, T0 + 7_200_000);

    let versions = ready(
        store
            .list_versions_async(T0 + 7_200_000, "k", true, None, None, 0, Charge::Automatic)
            .expect("versions"),
    );
    assert_eq!(versions.current_page().len(), 3);
    assert!(versions.current_page()[2].is_deleted);

    let purge_v1 = 1_738_285_200_000i64;
    let purge_v23 = 1_738_288_800_000i64;
    assert_eq!(
        ready(
            store
                .list_versions_async(purge_v1 - 1, "k", true, None, None, 0, Charge::Automatic)
                .expect("versions")
        )
        .current_page()
        .len(),
        3
    );
    let versions = ready(
        store
            .list_versions_async(purge_v1, "k", true, None, None, 0, Charge::Automatic)
            .expect("versions"),
    );
    assert_eq!(versions.current_page().len(), 2);
    assert_eq!(versions.current_page()[0].version, version2);

    let versions = ready(
        store
            .list_versions_async(purge_v23, "k", true, None, None, 0, Charge::Automatic)
            .expect("versions"),
    );
    assert!(versions.current_page().is_empty());

    let keys = ready(
        store
            .list_keys_async(purge_v23, "", 50, None, false, Charge::Automatic)
            .expect("keys"),
    );
    assert!(keys.current_page().is_empty());
    assert!(
        ready(
            store
                .get_async(
                    purge_v23,
                    "k",
                    DataStoreGetOptions::default(),
                    Charge::Automatic
                )
                .expect("get")
        )
        .is_none()
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn ordered_store_sorted_pages_and_batch() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let store = service
        .get_ordered_data_store("Points", "global")
        .expect("store");
    for (key, value) in [("Alex", 55.0), ("Charley", 32.0), ("Sydney", 68.0)] {
        assert!(!ready(
            store
                .set_async(T0, key, value, Charge::Automatic)
                .expect("set")
        ));
    }
    assert_eq!(
        ready(store.get_async(T0, "Alex", Charge::Automatic).expect("get")),
        Some(55)
    );

    let pages = ready(
        store
            .get_sorted_async(T0, false, 0, None, None, Charge::Automatic)
            .expect("sorted"),
    );
    assert_eq!(pages.current_page().len(), 3);
    let pages = ready(
        store
            .get_sorted_async(T0, false, 3, None, None, Charge::Automatic)
            .expect("sorted"),
    );
    let page = pages.current_page();
    assert_eq!(
        page.iter()
            .map(|entry| entry.key.as_str())
            .collect::<Vec<_>>(),
        vec!["Sydney", "Alex", "Charley"]
    );
    assert!(pages.is_finished());

    let mut pages = ready(
        store
            .get_sorted_async(T0, false, 2, None, None, Charge::Automatic)
            .expect("sorted"),
    );
    assert_eq!(pages.current_page()[0].key, "Sydney");
    assert!(!pages.is_finished());
    pages.advance_to_next_page().expect("advance");
    assert_eq!(pages.current_page()[0].key, "Charley");
    assert!(pages.is_finished());
    assert_eq!(
        pages
            .advance_to_next_page()
            .expect_err("finished")
            .to_string(),
        "N/A: No pages to advance to."
    );

    let pages = ready(
        store
            .get_sorted_async(T0, true, 50, Some(40.0), Some(60.0), Charge::Automatic)
            .expect("sorted"),
    );
    assert_eq!(pages.current_page().len(), 1);
    assert_eq!(pages.current_page()[0].key, "Alex");

    assert_eq!(
        store
            .get_sorted_async(T0, false, 101, None, None, Charge::Automatic)
            .expect_err("page size")
            .to_string(),
        "106: PageSize must be within a predefined range."
    );
    assert_eq!(
        store
            .get_sorted_async(T0, false, 50, Some(60.0), Some(40.0), Charge::Automatic)
            .expect_err("bounds")
            .to_string(),
        "107: MaxValue must be greater than or equal to MinValue."
    );
    assert_eq!(
        store
            .set_async(T0, "x", 1.5, Charge::Automatic)
            .expect_err("fraction")
            .to_string(),
        "104: Can't store number in OrderedDataStore."
    );

    let batch = ready(
        store
            .batch_get_async(
                T0,
                &["Alex".to_owned(), "Nope".to_owned()],
                Charge::Automatic,
            )
            .expect("batch"),
    );
    assert_eq!(batch.get("Alex"), Some(&55));
    assert_eq!(batch.len(), 1);

    let removed = ready(
        store
            .remove_async(T0, "Alex", Charge::Automatic)
            .expect("remove"),
    );
    assert_eq!(removed, Some(55));
    assert_eq!(
        ready(store.get_async(T0, "Alex", Charge::Automatic).expect("get")),
        None
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn read_cache_is_per_object_and_expires_after_four_seconds() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut a = service
        .get_data_store("D", "x", DataStoreOptions::default())
        .expect("a");
    let mut writer = service
        .get_data_store("D", "x", DataStoreOptions::default())
        .expect("writer");
    let mut b = service
        .get_data_store("D", "", DataStoreOptions { all_scopes: true })
        .expect("b");

    ready(
        writer
            .set_async(
                T0,
                "k",
                &Value::str("one"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("seed"),
    );
    let (value, _) = ready(
        a.get_async(T0, "k", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("one"));

    ready(
        b.set_async(
            T0 + 1_000,
            "x/k",
            &Value::str("two"),
            &[],
            &DataStoreSetOptions::new(),
            Charge::Automatic,
        )
        .expect("b set"),
    );
    let (value, _) = ready(
        a.get_async(
            T0 + 2_000,
            "k",
            DataStoreGetOptions::default(),
            Charge::Automatic,
        )
        .expect("cached"),
    )
    .expect("present");
    assert_eq!(value, Value::str("one"));

    let (value, _) = ready(
        a.get_async(
            T0 + 4_001,
            "k",
            DataStoreGetOptions::default(),
            Charge::Automatic,
        )
        .expect("expired"),
    )
    .expect("present");
    assert_eq!(value, Value::str("two"));

    ready(
        b.set_async(
            T0 + 4_500,
            "x/k",
            &Value::str("three"),
            &[],
            &DataStoreSetOptions::new(),
            Charge::Automatic,
        )
        .expect("b set"),
    );
    let (value, _) = ready(
        a.get_async(
            T0 + 5_000,
            "k",
            DataStoreGetOptions { use_cache: false },
            Charge::Automatic,
        )
        .expect("bypass"),
    )
    .expect("present");
    assert_eq!(value, Value::str("three"));

    let (value, _) = ready(
        a.get_async(
            T0 + 9_001,
            "k",
            DataStoreGetOptions::default(),
            Charge::Automatic,
        )
        .expect("expired again"),
    )
    .expect("present");
    assert_eq!(value, Value::str("three"));
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn metadata_and_user_ids_are_replaced_not_inherited() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    let mut options = DataStoreSetOptions::new();
    options
        .set_metadata(meta(&[
            ("a", MetadataValue::String("1".to_owned())),
            ("b", MetadataValue::String("2".to_owned())),
        ]))
        .expect("metadata");
    let version = ready(
        store
            .set_async(
                T0,
                "m",
                &Value::str("v"),
                &[456, 123, 123],
                &options,
                Charge::Automatic,
            )
            .expect("set"),
    );
    let (_, info) = ready(
        store
            .get_async(T0, "m", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present");
    assert_eq!(info.user_ids, vec![456, 123, 123]);
    assert_eq!(info.metadata.len(), 2);

    let same = ready(
        store
            .set_async(
                T0,
                "m",
                &Value::str("v2"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("set"),
    );
    assert_eq!(same, version);
    let (_, info) = ready(
        store
            .get_async(T0, "m", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present");
    assert!(info.user_ids.is_empty());
    assert!(info.metadata.is_empty());

    let mut too_large = DataStoreSetOptions::new();
    let mut metadata = BTreeMap::new();
    metadata.insert("a".repeat(51), MetadataValue::Number(1.0));
    assert_eq!(
        too_large
            .set_metadata(metadata)
            .expect_err("size")
            .to_string(),
        "511: Metadata attribute size exceeds 300 character limit."
    );
    let many: Vec<u64> = (0..1001).collect();
    assert_eq!(
        store
            .set_async(
                T0,
                "m3",
                &Value::Number(1.0),
                &many,
                &DataStoreSetOptions::new(),
                Charge::Automatic
            )
            .expect_err("ids")
            .to_string(),
        "512: UserID size exceeds 1000 limit."
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn increment_vector_and_nil_values() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    let options = DataStoreIncrementOptions::new();
    assert_eq!(
        ready(
            store
                .increment_async(T0, "n", 5.0, &[], &options, Charge::Automatic)
                .expect("inc")
        ),
        5.0
    );
    let version = ready(
        store
            .get_async(T0, "n", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present")
    .1
    .version;
    assert_eq!(
        ready(
            store
                .increment_async(T0, "n", -2.0, &[], &options, Charge::Automatic)
                .expect("inc")
        ),
        3.0
    );
    let after = ready(
        store
            .get_async(T0, "n", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present")
    .1
    .version;
    assert_eq!(version, after);

    ready(
        store
            .set_async(
                T0,
                "n",
                &Value::Number(1.5),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("set"),
    );
    assert_eq!(
        store
            .increment_async(T0, "n", 1.0, &[], &options, Charge::Automatic)
            .expect_err("fraction")
            .to_string(),
        "103: Can't increment a non-integer value."
    );
    ready(
        store
            .set_async(
                T0,
                "n",
                &Value::str("x"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("set"),
    );
    assert_eq!(
        store
            .increment_async(T0, "n", 1.0, &[], &options, Charge::Automatic)
            .expect_err("not number")
            .to_string(),
        "103: Can't increment a non-number value."
    );
    assert_eq!(
        store
            .increment_async(T0, "n", 0.5, &[], &options, Charge::Automatic)
            .expect_err("delta")
            .to_string(),
        "106: Delta must be an integer."
    );

    ready(
        store
            .set_async(
                T0,
                "nil",
                &Value::Null,
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("nil set"),
    );
    let (value, info) = ready(
        store
            .get_async(T0, "nil", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("nil get"),
    )
    .expect("stored nil");
    assert_eq!(value, Value::Null);
    assert!(!info.version.is_empty());
    assert_eq!(
        ready(
            store
                .increment_async(T0, "nil", 2.0, &[], &options, Charge::Automatic)
                .expect("nil inc")
        ),
        2.0
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn documented_error_strings() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    assert_eq!(
        store
            .get_async(T0, "", DataStoreGetOptions::default(), Charge::Automatic)
            .expect_err("empty")
            .to_string(),
        "101: Key name can't be empty."
    );
    assert_eq!(
        store
            .get_async(
                T0,
                &"a".repeat(51),
                DataStoreGetOptions::default(),
                Charge::Automatic
            )
            .expect_err("long")
            .to_string(),
        "102: Key name exceeds the 50 character limit."
    );
    assert_eq!(
        store
            .set_async(
                T0,
                "k",
                &Value::Unsupported(UnsupportedType::Function),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic
            )
            .expect_err("function")
            .to_string(),
        "103: Can't allow function in DataStore."
    );
    assert_eq!(
        store
            .set_async(
                T0,
                "k",
                &Value::String(vec![0xff]),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic
            )
            .expect_err("utf8")
            .to_string(),
        "104: Can't store string in DataStore."
    );
    assert_eq!(
        store
            .set_async(
                T0,
                "k",
                &Value::str(&"a".repeat(4_194_303)),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic
            )
            .expect_err("large")
            .to_string(),
        "105: Serialized value exceeds 4194304 byte limit."
    );
    ready(
        store
            .set_async(
                T0,
                "exact",
                &Value::str(&"a".repeat(4_194_302)),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("exact"),
    );
    assert_eq!(
        store
            .set_async(
                T0,
                "cycle",
                &Value::Cyclic,
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic
            )
            .expect_err("cycle")
            .to_string(),
        "104: Can't store table in DataStore."
    );
    assert_eq!(
        store
            .get_version_at_time_async(T0, "k", 0, Charge::Automatic)
            .expect_err("timestamp")
            .to_string(),
        "InvalidTimestamp: Timestamp must be positive and not more than ten minutes in the future."
    );
    assert_eq!(
        store
            .get_version_at_time_async(T0, "k", T0 + 600_001, Charge::Automatic)
            .expect_err("future timestamp")
            .to_string(),
        "InvalidTimestamp: Timestamp must be positive and not more than ten minutes in the future."
    );
    assert_eq!(
        store
            .list_keys_async(T0, "", 50, Some("c1:999:0"), false, Charge::Automatic)
            .expect_err("cursor")
            .to_string(),
        "InvalidExclusiveStartKey: The provided exclusive start key is not valid."
    );
    assert_eq!(
        service
            .get_data_store(&"a".repeat(51), "global", DataStoreOptions::default())
            .expect_err("name")
            .to_string(),
        "DataStoreNameLimit: Data store name exceeds the 50 character limit."
    );
    assert_eq!(
        service
            .get_data_store("d", &"a".repeat(51), DataStoreOptions::default())
            .expect_err("scope")
            .to_string(),
        "ScopeLimit: Scope exceeds the 50 character limit."
    );
    assert_eq!(
        service
            .get_data_store("d", "x", DataStoreOptions { all_scopes: true })
            .expect_err("all scopes")
            .to_string(),
        "DataStoreOptions: AllScopes requires an empty scope."
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn update_async_retries_and_cancellation() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    ready(
        store
            .set_async(
                T0,
                "k",
                &Value::str("v1"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("seed"),
    );

    let mut calls = 0;
    let mut seen = Vec::new();
    service.force_datastore_conflicts("k", 2);
    let outcome = ready(
        store
            .update_async(
                T0,
                "k",
                |value, _info| {
                    calls += 1;
                    let text = value.and_then(Value::as_str).unwrap_or_default().to_owned();
                    seen.push(text.clone());
                    Ok(UpdateDecision::Write(UpdateOutput {
                        value: Value::str(&format!("{text}+local")),
                        user_ids: Vec::new(),
                        metadata: BTreeMap::new(),
                    }))
                },
                Charge::Automatic,
            )
            .expect("update"),
    );
    assert_eq!(calls, 3);
    assert_eq!(seen, vec!["v1", "v2-external", "v3-external"]);
    match outcome {
        UpdateOutcome::Written { value, .. } => assert_eq!(value, Value::str("v3-external+local")),
        UpdateOutcome::Cancelled { .. } => panic!("written"),
    }
    let (value, _) = ready(
        store
            .get_async(T0, "k", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("v3-external+local"));
    // The seed write and this call's read/write pair are the only charges.
    assert_eq!(service.request_budget(T0, RequestType::StandardRead), 59);
    assert_eq!(service.request_budget(T0, RequestType::StandardWrite), 58);

    // Cancellation on the second attempt refunds the write unit.
    let mut calls = 0;
    service.force_datastore_conflicts("k", 1);
    let outcome = ready(
        store
            .update_async(
                T0,
                "k",
                |_value, _info| {
                    calls += 1;
                    if calls == 2 {
                        Ok(UpdateDecision::Cancel)
                    } else {
                        Ok(UpdateDecision::Write(UpdateOutput {
                            value: Value::str("ignored"),
                            user_ids: Vec::new(),
                            metadata: BTreeMap::new(),
                        }))
                    }
                },
                Charge::Automatic,
            )
            .expect("update"),
    );
    assert_eq!(calls, 2);
    let UpdateOutcome::Cancelled { info } = outcome else {
        panic!("cancelled");
    };
    assert!(info.is_some());
    // One read and no net write from this call: the read budget carries the
    // first call's charge, and the write budget is back at its previous value.
    assert_eq!(service.request_budget(T0, RequestType::StandardRead), 58);
    assert_eq!(service.request_budget(T0, RequestType::StandardWrite), 58);
    let (value, _) = ready(
        store
            .get_async(
                T0,
                "k",
                DataStoreGetOptions { use_cache: false },
                Charge::Automatic,
            )
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("v2-external"));

    // A callback error propagates and leaves the backend alone.
    let error = store
        .update_async(
            T0,
            "k",
            |_value, _info| Err(ServiceError::symbolic("boom", "boom")),
            Charge::Automatic,
        )
        .expect_err("callback error");
    assert_eq!(error.to_string(), "boom: boom");
    let (value, _) = ready(
        store
            .get_async(
                T0,
                "k",
                DataStoreGetOptions { use_cache: false },
                Charge::Automatic,
            )
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("v2-external"));

    // Twenty conflicts exhaust the retry budget.
    let mut calls = 0;
    service.force_datastore_conflicts("k", 20);
    let error = store
        .update_async(
            T0,
            "k",
            |_value, _info| {
                calls += 1;
                Ok(UpdateDecision::Write(UpdateOutput {
                    value: Value::str("never"),
                    user_ids: Vec::new(),
                    metadata: BTreeMap::new(),
                }))
            },
            Charge::Automatic,
        )
        .expect_err("exhausted");
    assert_eq!(calls, 20);
    assert_eq!(
        error.to_string(),
        "UpdateAsyncConflict: Exceeded maximum number of retries."
    );
    let (value, _) = ready(
        store
            .get_async(
                T0,
                "k",
                DataStoreGetOptions { use_cache: false },
                Charge::Automatic,
            )
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("v21-external"));
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn budget_vectors_through_the_service() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    assert_eq!(service.request_budget(T0, RequestType::StandardRead), 60);
    assert_eq!(service.request_budget(T0, RequestType::StandardWrite), 60);

    for _ in 0..60 {
        assert!(
            ready(
                store
                    .get_async(
                        T0,
                        "missing",
                        DataStoreGetOptions::default(),
                        Charge::Automatic
                    )
                    .expect("get")
            )
            .is_none()
        );
    }
    assert_eq!(service.request_budget(T0, RequestType::StandardRead), 0);
    let ticket = match store
        .get_async(
            T0,
            "missing",
            DataStoreGetOptions::default(),
            Charge::Automatic,
        )
        .expect("queued")
    {
        CallResult::Queued(ticket) => ticket,
        CallResult::Ready(_) => panic!("should be queued"),
    };
    assert_eq!(service.queued_count(), 1);
    assert_eq!(
        service.request_budget(T0 + 500, RequestType::StandardRead),
        0
    );
    assert!(!ticket.is_complete());
    service.service_queues(T0 + 1_000);
    assert!(ticket.is_complete());
    assert_eq!(
        service.request_budget(T0 + 1_000, RequestType::StandardRead),
        0
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn all_scopes_keys_and_listing() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut view = service
        .get_data_store("D", "", DataStoreOptions { all_scopes: true })
        .expect("view");
    ready(
        view.set_async(
            T0,
            "x/k",
            &Value::str("one"),
            &[],
            &DataStoreSetOptions::new(),
            Charge::Automatic,
        )
        .expect("set"),
    );
    let mut plain = service
        .get_data_store("D", "x", DataStoreOptions::default())
        .expect("plain");
    let (value, _) = ready(
        plain
            .get_async(T0, "k", DataStoreGetOptions::default(), Charge::Automatic)
            .expect("get"),
    )
    .expect("present");
    assert_eq!(value, Value::str("one"));

    let keys = ready(
        view.list_keys_async(T0, "", 50, None, false, Charge::Automatic)
            .expect("keys"),
    );
    assert_eq!(keys.current_page(), &["x/k".to_owned()]);

    let stores = ready(
        service
            .list_data_stores(T0, "D", 32, None, Charge::Automatic)
            .expect("stores"),
    );
    assert_eq!(stores.current_page().len(), 1);
    assert_eq!(stores.current_page()[0].name, "D");

    assert_eq!(
        view.get_async(
            T0,
            "no-slash",
            DataStoreGetOptions::default(),
            Charge::Automatic
        )
        .expect_err("bad key")
        .to_string(),
        "DataStoreOptions: AllScopes keys must be \"<scope>/<key>\"."
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn ordered_update_retries_and_cancels() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let store = service
        .get_ordered_data_store("Points", "global")
        .expect("store");
    ready(
        store
            .set_async(T0, "Alex", 55.0, Charge::Automatic)
            .expect("set"),
    );
    let outcome = ready(
        store
            .update_async(
                T0,
                "Alex",
                |value| Ok(Some(value.unwrap_or(0) + 1)),
                Charge::Automatic,
            )
            .expect("update"),
    );
    assert_eq!(outcome, OrderedUpdateOutcome::Written { value: 56 });
    let outcome = ready(
        store
            .update_async(T0, "Alex", |_value| Ok(None), Charge::Automatic)
            .expect("cancel"),
    );
    assert_eq!(outcome, OrderedUpdateOutcome::Cancelled);
    assert_eq!(
        ready(store.get_async(T0, "Alex", Charge::Automatic).expect("get")),
        Some(56)
    );

    let mut calls = 0;
    let mut seen = Vec::new();
    service.force_datastore_conflicts("Alex", 2);
    let outcome = ready(
        store
            .update_async(
                T0,
                "Alex",
                |value| {
                    calls += 1;
                    seen.push(value);
                    Ok(Some(value.unwrap_or(0) + 1))
                },
                Charge::Automatic,
            )
            .expect("update"),
    );
    assert_eq!(calls, 3);
    assert_eq!(seen, vec![Some(56), Some(2), Some(3)]);
    assert_eq!(outcome, OrderedUpdateOutcome::Written { value: 4 });
    assert_eq!(
        ready(store.get_async(T0, "Alex", Charge::Automatic).expect("get")),
        Some(4)
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn percent_encoded_layout_and_reset() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut spaced = service
        .get_data_store("A B", "x/y", DataStoreOptions::default())
        .expect("store");
    ready(
        spaced
            .set_async(
                T0,
                "k",
                &Value::str("v"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("set"),
    );
    let path = root.join("datastores/A%20B/x%2Fy.json");
    assert!(path.exists());
    assert!(root.join("datastores/A%20B/x%2Fy.json.lock").exists());
    let document: serde_json::Value =
        serde_json::from_slice(&std::fs::read(&path).expect("read")).expect("json");
    assert_eq!(document["format"], 1);
    assert_eq!(document["name"], "A B");
    assert_eq!(document["scope"], "x/y");
    assert!(document.get("ordered").is_none());
    assert_eq!(document["keys"]["k"]["next_version_seq"], 2);
    assert_eq!(
        document["keys"]["k"]["versions"][0]["superseded_ms"],
        serde_json::Value::Null
    );
    assert_eq!(document["keys"]["k"]["versions"][0]["deleted"], false);

    let mut empty_scope = service
        .get_data_store("D", "", DataStoreOptions::default())
        .expect("store");
    ready(
        empty_scope
            .set_async(
                T0,
                "k",
                &Value::str("v"),
                &[],
                &DataStoreSetOptions::new(),
                Charge::Automatic,
            )
            .expect("set"),
    );
    assert!(root.join("datastores/D/%00.json").exists());

    let mut view = service
        .get_data_store("D", "", DataStoreOptions { all_scopes: true })
        .expect("view");
    ready(
        view.set_async(
            T0,
            "s/k",
            &Value::str("v"),
            &[],
            &DataStoreSetOptions::new(),
            Charge::Automatic,
        )
        .expect("set"),
    );
    assert!(root.join("datastores/D/s.json").exists());
    assert!(!root.join("datastores/D.json").exists());

    let mut marketplace = root.clone();
    marketplace.push("marketplace");
    std::fs::create_dir_all(&marketplace).expect("marketplace");
    std::fs::write(marketplace.join("catalog.json"), b"{}").expect("catalog");
    DataRoot::new(&root).reset().expect("reset");
    assert!(!root.join("datastores").exists());
    assert!(marketplace.join("catalog.json").exists());
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn service_budget_rate_changes_and_update_queue() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    assert_eq!(service.request_budget(T0, RequestType::StandardRead), 60);
    assert_eq!(service.request_budget(T0, RequestType::StandardWrite), 60);
    assert!(
        service
            .set_rate_limit(T0, "StandardRead", 10_001, 0)
            .is_err()
    );
    assert_eq!(
        service
            .set_rate_limit(T0, "UpdateAsync", 100, 0)
            .expect_err("update")
            .to_string(),
        "SetRateLimitForRequestType: cannot configure UpdateAsync."
    );
    for _ in 0..60 {
        ready(
            store
                .get_async(
                    T0,
                    "missing",
                    DataStoreGetOptions::default(),
                    Charge::Automatic,
                )
                .expect("get"),
        );
    }
    assert_eq!(service.request_budget(T0, RequestType::StandardRead), 0);
    service
        .set_rate_limit(T0, "StandardRead", 120, 60)
        .expect("limit");
    assert_eq!(
        service.request_budget(T0 + 500, RequestType::StandardRead),
        1
    );
    assert_eq!(
        service.request_budget(T0 + 1_000, RequestType::StandardRead),
        2
    );
    service.set_player_count(1, T0 + 1_000);
    assert_eq!(
        service.request_budget(T0 + 2_000, RequestType::StandardRead),
        5
    );
    std::fs::remove_dir_all(root).expect("cleanup");

    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    service
        .set_rate_limit(T0, "StandardWrite", 0, 0)
        .expect("limit");
    let ticket = match store
        .update_async(
            T0,
            "k",
            |_value, _info| {
                Ok(UpdateDecision::Write(UpdateOutput {
                    value: Value::str("v"),
                    user_ids: Vec::new(),
                    metadata: BTreeMap::new(),
                }))
            },
            Charge::Automatic,
        )
        .expect("queued")
    {
        CallResult::Queued(ticket) => ticket,
        CallResult::Ready(_) => panic!("write budget is zero"),
    };
    assert_eq!(service.request_budget(T0, RequestType::StandardRead), 59);
    service.service_queues(T0 + 60_000);
    assert!(!ticket.is_complete());
    service
        .set_rate_limit(T0 + 60_000, "StandardWrite", 60, 0)
        .expect("limit");
    service.service_queues(T0 + 61_000);
    assert!(ticket.is_complete());
    assert_eq!(
        service.request_budget(T0 + 61_000, RequestType::StandardWrite),
        0
    );
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn budget_off_never_throttles() {
    let root = temp_root();
    let service = DataStoreService::with_config(&root, T0, BudgetPolicy::Off, 0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    for _ in 0..1_000 {
        ready(
            store
                .get_async(
                    T0,
                    "missing",
                    DataStoreGetOptions::default(),
                    Charge::Automatic,
                )
                .expect("get"),
        );
    }
    assert_eq!(
        service.request_budget(T0, RequestType::StandardRead),
        budget::UNLIMITED_BUDGET
    );
    assert_eq!(service.queued_count(), 0);
    std::fs::remove_dir_all(root).expect("cleanup");
}

#[test]
fn key_listing_prefix_pages_and_deleted_filter() {
    let root = temp_root();
    let service = DataStoreService::new(&root, T0);
    let mut store = service
        .get_data_store("D", "global", DataStoreOptions::default())
        .expect("store");
    for key in ["alpha", "beta", "gamma"] {
        ready(
            store
                .set_async(
                    T0,
                    key,
                    &Value::str("v"),
                    &[],
                    &DataStoreSetOptions::new(),
                    Charge::Automatic,
                )
                .expect("set"),
        );
    }
    ready(
        store
            .remove_async(T0, "beta", Charge::Automatic)
            .expect("remove"),
    );

    let pages = ready(
        store
            .list_keys_async(T0, "", 50, None, false, Charge::Automatic)
            .expect("keys"),
    );
    assert_eq!(
        pages.current_page(),
        &["alpha".to_owned(), "beta".to_owned(), "gamma".to_owned()]
    );
    assert!(pages.is_finished());

    let pages = ready(
        store
            .list_keys_async(T0, "", 50, None, true, Charge::Automatic)
            .expect("keys"),
    );
    assert_eq!(
        pages.current_page(),
        &["alpha".to_owned(), "gamma".to_owned()]
    );

    let pages = ready(
        store
            .list_keys_async(T0, "ga", 1, None, false, Charge::Automatic)
            .expect("keys"),
    );
    assert_eq!(pages.current_page(), &["gamma".to_owned()]);
    assert!(pages.is_finished());

    let first = ready(
        store
            .list_keys_async(T0, "", 2, None, false, Charge::Automatic)
            .expect("keys"),
    );
    assert_eq!(
        first.current_page(),
        &["alpha".to_owned(), "beta".to_owned()]
    );
    assert!(!first.is_finished());
    let cursor = first.cursor().to_owned();
    let second = ready(
        store
            .list_keys_async(T0, "", 2, Some(&cursor), false, Charge::Automatic)
            .expect("keys"),
    );
    assert_eq!(second.current_page(), &["gamma".to_owned()]);
    assert!(second.is_finished());
    std::fs::remove_dir_all(root).expect("cleanup");
}
