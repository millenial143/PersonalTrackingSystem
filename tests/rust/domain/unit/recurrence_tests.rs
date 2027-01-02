use super::*;
use serde_json::json;

fn rule(value: Value) -> Result<Recurrence> {
    Ok(
        Recurrence::from_extensions(&Map::from_iter([(RECURRENCE_KEY.to_owned(), value)]))?
            .unwrap(),
    )
}

#[test]
fn recurrence_stays_anchored_across_months_leap_days_and_missed_dates() {
    let rule = rule(json!({"kind":"interval","every_days":3,"start_on":"2024-02-26","timezone":"Asia/Yekaterinburg"})).unwrap();
    for (minimum, expected) in [
        ("2024-02-25", "2024-02-26"),
        ("2024-02-27", "2024-02-29"),
        ("2024-03-01", "2024-03-03"),
        ("2024-04-01", "2024-04-02"),
    ] {
        assert_eq!(
            rule.on_or_after(parse_day(minimum).unwrap())
                .unwrap()
                .to_string(),
            expected
        );
    }
}

#[test]
fn recurrence_weekdays_use_iso_days_and_validate_rules() {
    let rule_value = json!({"kind":"weekdays","weekdays":[1,5],"start_on":"2026-01-03","timezone":"Asia/Yekaterinburg"});
    let schedule = rule(rule_value.clone()).unwrap();
    assert_eq!(
        schedule
            .on_or_after(schedule.start().unwrap())
            .unwrap()
            .to_string(),
        "2026-01-05"
    );
    assert_eq!(
        schedule
            .on_or_after(parse_day("2026-01-06").unwrap())
            .unwrap()
            .to_string(),
        "2026-01-09"
    );
    let crossing = DateTime::parse_from_rfc3339("2026-01-04T20:00:00Z").unwrap();
    assert_eq!(
        crossing
            .with_timezone(&schedule.timezone().unwrap())
            .date_naive()
            .to_string(),
        "2026-01-05"
    );
    for (field, invalid) in [
        ("weekdays", json!([])),
        ("weekdays", json!([5, 1])),
        ("weekdays", json!([1, 1])),
        ("weekdays", json!([0, 8])),
        ("timezone", json!("GMT+5")),
        ("start_on", json!("2026-02-29")),
        ("every_days", json!(1)),
    ] {
        let mut value = rule_value.clone();
        value[field] = invalid;
        assert!(rule(value).is_err());
    }
    for every_days in [0, 3651] {
        assert!(rule(json!({"kind":"interval","every_days":every_days,"start_on":"2026-01-03","timezone":"UTC"})).is_err());
    }
}
