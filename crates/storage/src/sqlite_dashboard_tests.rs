use super::*;
struct Store {
    inner: super::super::Store,
    conn: Connection,
}
impl Store {
    fn new(root: &Path) -> Result<Self> {
        let inner = super::super::Store::new(root)?;
        inner.request("projects.list", json!({}))?;
        let (conn, _) = database::selected(root)?;
        Ok(Self { inner, conn })
    }
    fn request(&self, method: &str, params: Value) -> Result<Value> {
        self.inner.request(method, params)
    }
    fn dashboard(&self, input: DashboardQuery) -> Result<Value> {
        SqlStore { conn: &self.conn }.dashboard(input)
    }
    fn dashboard_at(&self, input: DashboardQuery, instant: DateTime<Utc>) -> Result<Value> {
        SqlStore { conn: &self.conn }.dashboard_at(input, instant)
    }
}

fn fixture() -> (tempfile::TempDir, Store, Value) {
    let root = tempfile::tempdir().unwrap();
    let store = Store::new(root.path()).unwrap();
    let personal =
        store.request("projects.list", json!({})).unwrap()["personal_project_id"].clone();
    (root, store, personal)
}
fn create(store: &Store, project: &Value, title: &str, mut extra: Value) -> Value {
    let status = extra.as_object_mut().unwrap().remove("status");
    let mut params = json!({"project_id":project,"title":title,"request_id":Uuid::new_v4()});
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    let task = store.request("tasks.create", params).unwrap();
    match status {
        Some(status) => store.request("tasks.update", json!({"project_id":project,"task_id":task["task"]["id"],"expected_etag":task["etag"],"request_id":Uuid::new_v4(),"patch":{"status":status}})).unwrap(),
        None => task,
    }
}
fn query(store: &Store, extra: Value) -> Value {
    let mut params = json!({"view":"today","date":"2026-12-01","timezone":"Asia/Yekaterinburg"});
    params
        .as_object_mut()
        .unwrap()
        .extend(extra.as_object().unwrap().clone());
    store.request("dashboard.get", params).unwrap()
}
fn titles(dashboard: &Value) -> Vec<String> {
    dashboard["sections"]
        .as_array()
        .unwrap()
        .iter()
        .flat_map(|section| section["tasks"].as_array().unwrap())
        .map(|task| task["task"]["title"].as_str().unwrap().to_owned())
        .collect()
}
fn connect(store: &Store, path: &Path) -> Value {
    fs::create_dir(path).unwrap();
    store
        .request(
            "projects.connect",
            json!({"path":path,"request_id":Uuid::new_v4()}),
        )
        .unwrap()["project_id"]
        .clone()
}

#[test]
fn today_sections_deduplicate_waiting_and_keep_missed_plans_out_of_overdue() {
    let (root, store, personal) = fixture();
    let project = connect(&store, &root.path().join("project"));
    create(
        &store,
        &personal,
        "Overdue waiting",
        json!({"status":"waiting","planned_on":"2026-11-29","due":{"kind":"date","date":"2026-11-30"}}),
    );
    create(
        &store,
        &project,
        "Due doing",
        json!({"status":"doing","planned_on":"2026-11-29","due":{"kind":"date","date":"2026-12-01"}}),
    );
    create(
        &store,
        &project,
        "Missed plan",
        json!({"planned_on":"2026-11-30"}),
    );
    create(
        &store,
        &personal,
        "Doing undated",
        json!({"status":"doing"}),
    );
    create(&store, &personal, "Todo undated", json!({}));
    create(
        &store,
        &project,
        "Waiting undated",
        json!({"status":"waiting"}),
    );
    create(
        &store,
        &personal,
        "Finished",
        json!({"status":"done","outcome":"Проверено","planned_on":"2026-12-01"}),
    );
    create(
        &store,
        &personal,
        "Canceled",
        json!({"status":"canceled","due":{"kind":"date","date":"2026-11-30"}}),
    );
    let dashboard = query(&store, json!({}));
    assert_eq!(
        titles(&dashboard),
        [
            "Overdue waiting",
            "Due doing",
            "Missed plan",
            "Doing undated"
        ]
    );
    let keys: Vec<_> = dashboard["sections"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["key"].as_str().unwrap())
        .collect();
    assert_eq!(keys, ["overdue", "due_today", "planned", "doing"]);
    assert_eq!(dashboard["total"], 4);
    let all = query(&store, json!({"view":"all"}));
    assert_eq!(all["total"], 6);
    assert!(titles(&all).contains(&"Waiting undated".to_owned()));
}

#[test]
fn upcoming_uses_nearest_future_date_and_inclusive_thirty_day_boundary() {
    let (_root, store, id) = fixture();
    create(
        &store,
        &id,
        "Earlier plan",
        json!({"planned_on":"2026-12-02","due":{"kind":"date","date":"2026-12-05"}}),
    );
    create(
        &store,
        &id,
        "Past plan future deadline",
        json!({"planned_on":"2026-11-30","due":{"kind":"date","date":"2026-12-03"}}),
    );
    create(
        &store,
        &id,
        "Past deadline future plan",
        json!({"planned_on":"2026-12-04","due":{"kind":"date","date":"2026-11-30"}}),
    );
    create(
        &store,
        &id,
        "Day thirty waiting",
        json!({"status":"waiting","planned_on":"2026-12-31"}),
    );
    create(
        &store,
        &id,
        "Day thirty one",
        json!({"planned_on":"2027-01-01"}),
    );
    create(
        &store,
        &id,
        "Today only",
        json!({"planned_on":"2026-12-01"}),
    );
    let dashboard = query(&store, json!({"view":"upcoming"}));
    assert_eq!(
        titles(&dashboard),
        [
            "Earlier plan",
            "Past plan future deadline",
            "Past deadline future plan",
            "Day thirty waiting"
        ]
    );
    assert_eq!(dashboard["sections"][0]["key"], "2026-12-02");
    assert_eq!(dashboard["sections"][3]["key"], "2026-12-31");
    // Valid chrono dates near its maximum must not panic during +30-day checks.
    let mut params: DashboardQuery = decode(json!({"view":"upcoming","timezone":"UTC"})).unwrap();
    params.date = Some(NaiveDate::MAX.to_string());
    assert_eq!(store.dashboard(params).unwrap()["total"], 0);
}

#[test]
fn exact_deadline_boundaries_and_sort_by_instant_in_app_timezone() {
    let (_root, store, id) = fixture();
    create(
        &store,
        &id,
        "One second overdue",
        json!({"due":{"kind":"datetime","at":"2026-12-01T04:59:59Z","timezone":"UTC"}}),
    );
    create(
        &store,
        &id,
        "Exactly now",
        json!({"due":{"kind":"datetime","at":"2026-12-01T05:00:00Z","timezone":"Asia/Yekaterinburg"}}),
    );
    create(
        &store,
        &id,
        "Half second later",
        json!({"due":{"kind":"datetime","at":"2026-12-01T05:00:00.500Z","timezone":"UTC"}}),
    );
    create(
        &store,
        &id,
        "Later instant",
        json!({"due":{"kind":"datetime","at":"2026-12-01T06:00:00Z","timezone":"UTC"}}),
    );
    create(
        &store,
        &id,
        "Date remains today",
        json!({"due":{"kind":"date","date":"2026-12-01"}}),
    );
    let dashboard = store
        .dashboard_at(
            decode(json!({"timezone":"Asia/Yekaterinburg"})).unwrap(),
            "2026-12-01T05:00:00Z".parse().unwrap(),
        )
        .unwrap();
    assert_eq!(dashboard["sections"][0]["key"], "overdue");
    assert_eq!(dashboard["sections"][0]["count"], 1);
    assert_eq!(
        titles(&dashboard),
        [
            "One second overdue",
            "Date remains today",
            "Exactly now",
            "Half second later",
            "Later instant"
        ]
    );
    let (_midnight_root, midnight_store, midnight_id) = fixture();
    create(
        &midnight_store,
        &midnight_id,
        "Date boundary",
        json!({"due":{"kind":"date","date":"2026-12-01"}}),
    );
    for (instant, expected) in [
        ("2026-12-01T18:59:59Z", "due_today"),
        ("2026-12-01T19:00:00Z", "overdue"),
    ] {
        let result = midnight_store
            .dashboard_at(
                decode(json!({"timezone":"Asia/Yekaterinburg"})).unwrap(),
                instant.parse().unwrap(),
            )
            .unwrap();
        assert_eq!(result["sections"][0]["key"], expected);
    }
}

#[test]
fn all_status_archive_toggles_unavailable_diagnostics_and_pagination() {
    let (root, store, personal) = fixture();
    let archived_path = root.path().join("archived");
    let archived = connect(&store, &archived_path);
    let missing_path = root.path().join("missing");
    let missing = connect(&store, &missing_path);
    create(&store, &personal, "Open", json!({}));
    create(
        &store,
        &personal,
        "Done",
        json!({"status":"done","outcome":"Проверено"}),
    );
    create(&store, &personal, "Canceled", json!({"status":"canceled"}));
    create(
        &store,
        &archived,
        "Archived open",
        json!({"status":"doing"}),
    );
    create(&store, &missing, "Unavailable task", json!({}));
    let mut project: Value = serde_json::from_str(
        &store
            .conn
            .query_row(
                "SELECT json FROM projects WHERE id=?1",
                [archived.as_str().unwrap()],
                |r| r.get::<_, String>(0),
            )
            .unwrap(),
    )
    .unwrap();
    project["archived_at"] = json!("2026-11-30T12:00:00Z");
    store
        .conn
        .execute(
            "UPDATE projects SET json=?2 WHERE id=?1",
            params![
                archived.as_str().unwrap(),
                serde_json::to_string(&project).unwrap()
            ],
        )
        .unwrap();
    fs::rename(&missing_path, root.path().join("moved")).unwrap();
    let default = query(&store, json!({"view":"all"}));
    assert_eq!(titles(&default).len(), 2);
    assert!(titles(&default).contains(&"Unavailable task".to_owned()));
    assert_eq!(default["partial"], true);
    assert!(!default["diagnostics"].as_array().unwrap().is_empty());
    let all = query(
        &store,
        json!({"view":"all","include_archived":true,"filters":{"include_done":true}}),
    );
    assert_eq!(all["total"], 5);
    let done = query(
        &store,
        json!({"view":"all","filters":{"statuses":["todo","doing","waiting","done"]}}),
    );
    assert_eq!(done["total"], 3);
    assert!(titles(&done).contains(&"Done".to_owned()));
    assert!(!titles(&done).contains(&"Canceled".to_owned()));
    let canceled = query(
        &store,
        json!({"view":"all","filters":{"statuses":["canceled"]}}),
    );
    assert_eq!(titles(&canceled), ["Canceled"]);
    let today = query(
        &store,
        json!({"include_archived":true,"filters":{"include_done":true}}),
    );
    assert_eq!(today["total"], 0);
    let mut result = query(
        &store,
        json!({"view":"all","include_archived":true,"filters":{"include_done":true},"limit":1}),
    );
    let mut seen = titles(&result);
    while !result["next_cursor"].is_null() {
        result = query(
            &store,
            json!({"view":"all","include_archived":true,"filters":{"include_done":true},"limit":1,"cursor":result["next_cursor"]}),
        );
        seen.extend(titles(&result));
    }
    assert_eq!(seen, titles(&all));
}

#[test]
fn planned_date_and_deadline_persist_and_clear_independently_after_reopen() {
    let (root, store, id) = fixture();
    let task = create(
        &store,
        &id,
        "Independent dates",
        json!({"planned_on":"2026-12-05","due":{"kind":"date","date":"2026-12-01"}}),
    );
    drop(store);
    let store = Store::new(root.path()).unwrap();
    let saved = store
        .request(
            "tasks.get",
            json!({"project_id":id,"task_id":task["task"]["id"]}),
        )
        .unwrap();
    assert_eq!(saved["task"]["planned_on"], "2026-12-05");
    assert_eq!(saved["task"]["due"], task["task"]["due"]);
    let cleared = store.request("tasks.update", json!({"project_id":id,"task_id":task["task"]["id"],"expected_etag":saved["etag"],"request_id":Uuid::new_v4(),"patch":{"planned_on":null}})).unwrap();
    assert_eq!(cleared["task"]["due"], task["task"]["due"]);
    drop(store);
    let store = Store::new(root.path()).unwrap();
    let saved = store
        .request(
            "tasks.get",
            json!({"project_id":id,"task_id":task["task"]["id"]}),
        )
        .unwrap();
    assert!(saved["task"]["planned_on"].is_null());
    let planned = store.request("tasks.update", json!({"project_id":id,"task_id":task["task"]["id"],"expected_etag":saved["etag"],"request_id":Uuid::new_v4(),"patch":{"planned_on":"2026-12-02","due":null}})).unwrap();
    assert_eq!(planned["task"]["planned_on"], "2026-12-02");
    assert!(planned["task"]["due"].is_null());
}

#[test]
fn deadline_crossing_now_expires_cursor_even_when_task_order_is_unchanged() {
    let (_root, store, id) = fixture();
    create(
        &store,
        &id,
        "Deadline crossing now",
        json!({"due":{"kind":"datetime","at":"2026-12-01T05:00:00Z","timezone":"UTC"}}),
    );
    create(
        &store,
        &id,
        "Later deadline",
        json!({"due":{"kind":"datetime","at":"2026-12-01T06:00:00Z","timezone":"UTC"}}),
    );
    let first = store
        .dashboard_at(
            decode(json!({"timezone":"UTC","limit":1})).unwrap(),
            "2026-12-01T04:59:59Z".parse().unwrap(),
        )
        .unwrap();
    assert_eq!(first["sections"][0]["key"], "due_today");
    let stale = store
        .dashboard_at(
            decode(json!({"timezone":"UTC","limit":1,"cursor":first["next_cursor"]})).unwrap(),
            "2026-12-01T05:00:01Z".parse().unwrap(),
        )
        .unwrap_err();
    assert!(matches!(stale.code, ErrorCode::CursorExpired));
}

#[test]
fn multiple_planned_dates_match_each_day_and_filters_without_filling_gaps() {
    let (_root, store, personal) = fixture();
    let task = create(
        &store,
        &personal,
        "Several days",
        json!({"extensions":{"pts.planned_dates":["2026-11-30","2026-12-02","2026-12-05"]}}),
    );
    assert!(
        !titles(&query(&store, json!({"date":"2026-12-01"}))).contains(&"Several days".to_owned())
    );
    for date in ["2026-11-30", "2026-12-02", "2026-12-05"] {
        assert!(titles(&query(&store, json!({"date":date}))).contains(&"Several days".to_owned()));
    }
    let filtered = store
        .request(
            "tasks.list",
            json!({"project_id":personal,"planned_from":"2026-12-02","planned_to":"2026-12-02"}),
        )
        .unwrap();
    assert_eq!(filtered["tasks"].as_array().unwrap().len(), 1);
    let future = query(&store, json!({"view":"upcoming","date":"2026-12-01"}));
    assert_eq!(future["sections"][0]["key"], "2026-12-02");
    store.request("tasks.update",json!({"project_id":personal,"task_id":task["task"]["id"],"expected_etag":task["etag"],"request_id":Uuid::new_v4(),"patch":{"status":"done","outcome":"Done for all planned days"}})).unwrap();
    assert!(
        !titles(&query(&store, json!({"date":"2026-12-05"}))).contains(&"Several days".to_owned())
    );
}
