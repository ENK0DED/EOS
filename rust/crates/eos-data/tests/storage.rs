//! DatabaseRecordProtocolMixin bookkeeping and data conversion limits.
mod common;
use common::{datetime, parity_record};
use eos_data::sequence::DataSequence;
use eos_data::store::{MemoryStore, RecordStore};
use eos_data::timestamp::DbTimestamp;
use eos_data::{resample, series::Column};
use eos_pydantic::value::Value;

#[test]
fn persisted_cutoff_and_deletion_only_save() -> Result<(), Box<dyn std::error::Error>> {
    let mut store = MemoryStore::new();
    let mut source = DataSequence::new(parity_record(None), "meter");
    let at = datetime("2024-01-01T00:02Z", "UTC")?;
    let last = datetime("2024-01-01T05:02Z", "UTC")?;
    for dt in [&at, &last] {
        source.update_value(dt, vec![("power_w".into(), Value::Float(5.5))])?;
    }
    let class = source.record_class().clone();
    let rows = source
        .records()?
        .iter()
        .zip([&at, &last])
        .map(|(r, t)| Ok((DbTimestamp::from_datetime(t)?, class.dump(r)?)))
        .collect::<eos_data::Result<_>>()?;
    store.save_records("meter", rows)?;
    store.set_metadata("meter", "last_compact_cutoff_900", "20240101T030000Z")?;
    let mut seq = DataSequence::new(class, "meter").with_store(Box::new(store));
    assert!(seq.load()?);
    assert!(!seq.load()?);
    assert_eq!(seq.db_compact(None)?, 0);
    assert_eq!(seq.delete_by_datetime(Some(&at), Some(&last))?, 1);
    assert_eq!(seq.db_save_records()?, 1);
    assert!(!seq.save()?);
    assert!(!seq.load()?);
    assert_eq!(seq.len(), 1);
    Ok(())
}

#[test]
fn oversized_and_invalid_grids_are_refused_before_allocation() {
    assert!(resample::bin_edges(0, resample::MAX_BINS, 1, 0).is_err());
    assert!(resample::bin_edges(0, 100, 0, 0).is_err());
    assert!(resample::bin_edges(i64::MIN, i64::MAX, 1, 0).is_err());
    assert!(resample::mean(&[0], &Column::Float(vec![1.0, 2.0]), 1, 0).is_err());
}

#[test]
fn deeply_nested_import_is_refused() {
    let text = format!("{}0{}", "[".repeat(5000), "]".repeat(5000));
    let mut seq = DataSequence::new(parity_record(None), "meter");
    assert!(seq.import_from_json(&text, &Default::default()).is_err());
    assert!(seq.load_json(&text).is_err());
}
