use display2mqtt_core::*;
pub fn config() -> Config {
    Config::parse(include_str!("../../../../config/example.toml")).unwrap()
}
pub fn extended() -> Topology {
    let outputs = [
        (Technology::DisplayPort, "ABC1234", 144),
        (Technology::Hdmi, "ABC1235", 85),
    ]
    .into_iter()
    .enumerate()
    .map(|(i, (technology, id, hz))| Output {
        key: OutputKey::new(1, i as u32),
        identity: OutputIdentity {
            technology,
            hardware_id: Some(id.into()),
            friendly_name: Some("Wide".into()),
            device_path: Some(format!("fixture-{i}")),
            adapter_path: Some("fixture-adapter".into()),
            connector_instance: Some(i as u32),
        },
        hdr_enabled: Some(false),
        active: Some(ActiveState {
            mode: DisplayMode {
                resolution: Resolution {
                    width: 3440,
                    height: 1440,
                },
                refresh: RefreshRate::new(hz, 1).unwrap(),
            },
            position: Position {
                x: 3440 * i as i32,
                y: 0,
            },
            primary: i == 0,
            preferences: Some(Preferences::default()),
            timing: None,
        }),
    })
    .collect();
    Topology { outputs }
}
pub fn gaming() -> ProfileName {
    ProfileName::new("gaming").unwrap()
}
pub fn destination(c: &Config, t: &Topology) -> Plan {
    let PlanDecision::Apply(p) = plan(c, &gaming(), t).unwrap() else {
        panic!("expected a change")
    };
    p
}
