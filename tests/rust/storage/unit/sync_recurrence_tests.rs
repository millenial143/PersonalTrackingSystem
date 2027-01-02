use super::*;

#[test]
fn local_resolution_uses_canonical_run_identity_and_preserves_wire_values() {
    let project = Uuid::new_v4();
    let series = Uuid::new_v4();
    let id = format!("{project}/{series}");
    let master_key = format!("task:{id}");
    let published_id = format!("{project}/{}", Uuid::new_v4());
    let local_key = format!("task:{project}/{}", Uuid::new_v4());
    let master = json!({
        "planned_on":"+2026-1-04",
        "extensions":{"pts.recurrence":{"kind":"interval","every_days":1,"start_on":"2026-01-03","timezone":"UTC"}}
    });
    let published = json!({
        "completed_at":"2026-01-03T12:00:00Z",
        "extensions":{"pts.recurrence_occurrence":{"series_id":series,"scheduled_on":"2026-01-03"}},
        "outcome":"Published"
    });
    let mut alternative = published.clone();
    alternative["extensions"][RECURRENCE_OCCURRENCE_KEY] = json!({
        "series_id":series.simple().to_string().to_uppercase(), "scheduled_on":"+2026-1-03"
    });
    alternative["outcome"] = json!("Alternative");
    let local = Values::from([
        (master_key.clone(), master.clone()),
        (local_key.clone(), alternative.clone()),
    ]);
    let mut index = Families::default();
    index.include(&local_key, &alternative);
    assert!(index.0[&id].contains(&local_key));
    let row = Record {
        kind: "task".into(),
        id: published_id,
        revision: 1,
        value: published.clone(),
        deleted: false,
    };
    let remote = Values::from([(master_key.clone(), master.clone()), (row.key(), published)]);
    assert_eq!(prefer_local(&id, &local, &remote, &[row]).unwrap(), remote);
}
