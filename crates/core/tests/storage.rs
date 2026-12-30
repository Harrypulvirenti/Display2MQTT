mod common;
use common::*;
use display2mqtt_core::*;
use std::fs;

#[test]
fn replace_and_quarantine() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/issue-3-storage-{}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let store = FileStorage::new(root.clone());
    let mut t = extended();
    let p = destination(&config(), &t);
    let mut j = Journal {
        id: TransitionId([42; 16]),
        kind: TransitionKind::Apply,
        unpublished: None,
        state: JournalState::Applying,
        previous: Snapshot::capture(&t).unwrap(),
        target: Snapshot::from_plan(&p, &t).unwrap(),
    };
    store.write_journal(&j).unwrap();
    j.state = JournalState::RolledBack;
    store.write_journal(&j).unwrap();
    assert_eq!(store.journal().unwrap(), Some(j.clone()));
    j.kind = TransitionKind::Extend;
    j.state = JournalState::Extending;
    j.previous.outputs.clear();
    j.target.outputs.clear();
    store.write_journal(&j).unwrap();
    assert_eq!(store.journal().unwrap(), Some(j));
    store.remove_journal().unwrap();
    store.remove_journal().unwrap();
    assert_eq!(store.journal(), Ok(None));
    store
        .write_known_good(&Snapshot::capture(&t).unwrap())
        .unwrap();
    t.outputs[1].active = None;
    let saved = Snapshot::capture(&t).unwrap();
    store.write_known_good(&saved).unwrap();
    assert_eq!(store.known_good().unwrap(), Some(saved));
    let path = root.join("known-good.json");
    let mut value: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    assert_eq!(value["schema_version"], 1);
    assert!(!value.to_string().contains("\"key\""));
    value["schema_version"] = 2.into();
    fs::write(&path, value.to_string()).unwrap();
    assert_eq!(store.known_good(), Err(StorageError::Corrupt));
    fs::write(root.join("journal.json"), b"{").unwrap();
    assert_eq!(store.journal(), Err(StorageError::Corrupt));
    assert_eq!(store.journal(), Ok(None));
    assert_eq!(store.known_good(), Ok(None));
    assert_eq!(fs::read_dir(&root).unwrap().count(), 2);
    fs::remove_dir_all(root).unwrap();
}
#[test]
fn invalid_snapshot_is_quarantined() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/issue-3-invalid-{}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let store = FileStorage::new(root.clone());
    fs::write(
        root.join("known-good.json"),
        r#"{"schema_version":1,"data":{"outputs":[]}}"#,
    )
    .unwrap();
    let result = store.known_good();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(result, Err(StorageError::Corrupt));
}

#[test]
fn unknown_preferences_only_round_trip_in_a_planned_target() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join(format!(
        "../../target/issue-3-preferences-{}",
        std::process::id()
    ));
    fs::create_dir(&root).unwrap();
    let store = FileStorage::new(root.clone());
    let mut t = extended();
    t.outputs[0].active = None;
    let hdmi = t.outputs[1].active.as_mut().unwrap();
    hdmi.primary = true;
    hdmi.position = Position::default();
    let mut j = Journal {
        id: TransitionId([37; 16]),
        kind: TransitionKind::Apply,
        unpublished: None,
        state: JournalState::Applying,
        previous: Snapshot::capture(&t).unwrap(),
        target: Snapshot::from_plan(&destination(&config(), &t), &t).unwrap(),
    };
    store.write_journal(&j).unwrap();
    assert_eq!(store.journal(), Ok(Some(j.clone())));
    store.write_known_good(&j.target).unwrap();
    let good = store.known_good();
    j.state = JournalState::Committed { persisted: true };
    store.write_journal(&j).unwrap();
    let committed = store.journal();
    fs::remove_dir_all(root).unwrap();
    assert_eq!(good, Err(StorageError::Corrupt));
    assert_eq!(committed, Err(StorageError::Corrupt));
}

#[test]
fn custom_snapshot_round_trips_and_restores_after_key_change() {
    let mut fixture: serde_json::Value =
        serde_json::from_str(include_str!("fixtures/baa2014-pending.json")).unwrap();
    let state = &mut fixture["data"]["previous"]["outputs"][0]["state"]["Active"];
    state["custom_scaling"] = true.into();
    state["timing"] = "v1:fixture".into();
    let j: Journal = serde_json::from_value(fixture["data"].clone()).unwrap();
    let mut t = extended();
    t.outputs[0].key = OutputKey::new(54, 46);
    let p = j.previous.resolve(&t).unwrap();
    assert_eq!(p.outputs()[0].key, t.outputs[0].key);
    assert!(p.outputs()[0].state.reports_custom());
    assert_eq!(
        p.outputs()[0].state.timing.as_ref().unwrap().as_str(),
        "v1:fixture"
    );
    let saved = serde_json::to_value(&j).unwrap();
    assert_eq!(saved, fixture["data"]);
    let mut active = saved["previous"]["outputs"][0]["state"]["Active"].clone();
    let old: LegacyActiveState = serde_json::from_value(active.clone()).unwrap();
    assert!(matches!(
        old.preferences.as_ref().unwrap().scaling,
        LegacyScaling::Preferred
    ));
    assert_eq!(old.timing.as_ref().unwrap().as_str(), "v1:fixture");
    active["preferences"]["scaling"] = "Custom".into();
    assert!(serde_json::from_value::<LegacyActiveState>(active).is_err());
    // An older writer drops the markers, but leaves usable recovery data.
    fixture["data"]["previous"]["outputs"][0]["state"]["Active"] =
        serde_json::to_value(old).unwrap();
    let old: Journal = serde_json::from_value(fixture["data"].clone()).unwrap();
    assert!(old.previous.resolve(&t).is_ok());
    let mut state = p.outputs()[0].state.clone();
    state.timing = None;
    let bytes = serde_json::to_vec(&state).unwrap();
    assert!(serde_json::from_slice::<LegacyActiveState>(&bytes).is_ok());
    assert_eq!(
        serde_json::from_slice::<ActiveState>(&bytes).unwrap(),
        state
    );
}

// These are the fields read at the only changed nesting level by builds
// before custom scaling support. In particular ActiveState had no deny_unknown_fields attribute.
#[derive(serde::Deserialize, serde::Serialize)]
struct LegacyActiveState {
    mode: DisplayMode,
    position: Position,
    primary: bool,
    preferences: Option<LegacyPreferences>,
    timing: Option<Timing>,
}

#[derive(serde::Deserialize, serde::Serialize)]
struct LegacyPreferences {
    rotation: Rotation,
    scaling: LegacyScaling,
    pixel_format: PixelFormat,
}
#[derive(serde::Deserialize, serde::Serialize)]
enum LegacyScaling {
    Preferred,
    Identity,
    Centered,
    Stretched,
    AspectRatio,
}

#[test]
fn snapshot_never_promotes_a_profile_timing() {
    let mut state = extended().outputs[0].active.take().unwrap();
    state.timing = Some(Timing::try_from("v2:custom:fixture".to_owned()).unwrap());
    let mut saved = serde_json::to_value(state).unwrap();
    assert_eq!(saved["timing"], "v1:fixture");
    assert!(saved.get("custom_timing").is_none());
    // Even a manually inserted profile prefix must not reach the backend.
    let mut prefixed = saved.clone();
    prefixed["timing"] = "v2:custom:fixture".into();
    let plain: ActiveState = serde_json::from_value(prefixed).unwrap();
    assert_eq!(plain.timing.unwrap().as_str(), "v1:fixture");
    let mut unknown = saved.clone();
    unknown["preferences"] = serde_json::Value::Null;
    unknown["custom_scaling"] = true.into();
    assert!(
        serde_json::from_value::<ActiveState>(unknown)
            .unwrap()
            .preferences
            .is_none()
    );
    for hint in [
        serde_json::json!(true),
        serde_json::json!(false),
        serde_json::json!("true"),
        serde_json::json!(1),
        serde_json::json!(null),
        serde_json::json!([true]),
    ] {
        saved["custom_timing"] = hint.clone();
        saved["custom_scaling"] = hint.clone();
        let restored: ActiveState = serde_json::from_value(saved.clone()).unwrap();
        assert_eq!(restored.reports_custom(), hint == true);
        assert_eq!(restored.timing.unwrap().as_str(), "v1:fixture");
    }
}

#[test]
fn out_of_range_number_in_scaling_hint_is_ignored() {
    let state = extended().outputs[0].active.take().unwrap();
    let text = serde_json::to_string(&state).unwrap();
    let marked = text.replacen('{', r#"{"custom_scaling":1e999,"#, 1);
    assert_eq!(serde_json::from_str::<ActiveState>(&marked).unwrap(), state);
}
