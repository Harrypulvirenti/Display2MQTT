use display2mqtt_core::*;

const EXAMPLE: &str = include_str!("../../../config/example.toml");
#[test]
fn example_config_parses() {
    let c = Config::parse(EXAMPLE).unwrap();
    assert_eq!(c.displays.keys().next().unwrap().as_str(), "direct_dp");
    assert_eq!(c.mqtt.unwrap().port, 8883);
    assert!(c.profiles["gaming"].unattended);
}
const DUAL: &str = r#"
[displays.z]
technology="hdmi"
[displays.a]
technology="displayport"
[profiles.dual]
[[profiles.dual.on]]
display="z"
resolution="100x50"
refresh="60"
primary=true
[[profiles.dual.on]]
display="a"
resolution="100x50"
refresh="60"
"#;
fn rejects(s: &str, key: &str) {
    let err = Config::parse(s).unwrap_err().to_string();
    assert!(err.contains(key), "{err}");
}
#[test]
fn declaration_order() {
    let c = Config::parse(DUAL).unwrap();
    assert_eq!(c.displays.keys().next().unwrap().as_str(), "z");
}
#[test]
fn unknown_keys() {
    for s in [
        format!("{EXAMPLE}typo=true"),
        format!("{DUAL}typo=true"),
        format!("typo=true\n{DUAL}"),
    ] {
        rejects(&s, "typo");
    }
}
#[test]
fn password_redacted() {
    for value in ["'synthetic-marker'", "['synthetic-marker']"] {
        let err = Config::parse(&EXAMPLE.replace("[mqtt]", &format!("[mqtt]\npassword={value}")))
            .unwrap_err();
        assert!(err.to_string().contains("Credential Manager"));
        assert!(!format!("{err:?} {err}").contains("synthetic-marker"));
    }
}
#[test]
fn duplicate_primary() {
    rejects(&format!("{DUAL}primary=true"), "primary");
}
#[test]
fn missing_primary() {
    rejects(&DUAL.replace("primary=true", ""), "primary");
}
#[test]
fn empty_on() {
    rejects("[displays.a]\ntechnology='hdmi'\n[profiles.x]\non=[]", "on");
}
#[test]
fn conflicting_alias() {
    rejects(
        &DUAL.replace("[profiles.dual]", "[profiles.dual]\noff=['a']"),
        "off",
    );
}
#[test]
fn overlaps() {
    rejects(&format!("{DUAL}position=[99,0]"), "position");
}
#[test]
fn bad_resolutions() {
    for bad in ["0x1", "1x", "4294967296x1", "1x2x3", "-1x2"] {
        rejects(&DUAL.replace("100x50", bad), "resolution");
    }
}
#[test]
fn bad_rates() {
    for bad in [
        "0",
        "-1",
        "1/0",
        "1.2.3",
        "1/2/3",
        "4294967296",
        "NaN",
        "60.",
        "0.00000000001",
    ] {
        rejects(&DUAL.replace("60", bad), "refresh");
    }
}
#[test]
fn rational_tolerance() {
    let rate = |s: &str| s.parse::<RefreshRate>().unwrap();
    assert!(!rate("60000/1001").matches(rate("60")));
    assert!(rate("144/1").matches(rate("143999/1000")));
    assert!(rate("144").matches(rate("144.01")));
    assert!(!rate("144").matches(rate("144.0101")));
    assert_eq!(rate("59.94"), rate("2997/50"));
    assert!(rate("4294967295/4294967294").matches(rate("1")));
}
#[test]
fn translated_coordinate_overflow() {
    rejects(
        &(DUAL.replace("primary=true", "primary=true\nposition=[-2147483648,0]")
            + "position=[2147483647,0]"),
        "position",
    );
}

#[test]
fn displays_only_init() {
    let c = Config::parse("[displays.screen]\ntechnology='hdmi'").unwrap();
    assert!(c.profiles.is_empty());
    rejects("[displays.screen]\ntechnology='hdmi'\n[profiles.bad]", "on");
}
#[test]
fn host_is_bare_and_redacted() {
    for host in [
        "localhost",
        "broker.example",
        "a-b.example.",
        "127.0.0.1",
        "::1",
        "2001:db8::1",
    ] {
        assert!(Config::parse(&EXAMPLE.replace("broker.example", host)).is_ok());
    }
    for host in [
        "mqtt://invalid",
        "user:marker@invalid",
        "some/path",
        "white space",
        "invalid:1883",
        "a..b",
        "-invalid",
        "999.999.999.999",
        "invalid?query",
    ] {
        let Err(err) = Config::parse(&EXAMPLE.replace("broker.example", host)) else {
            panic!("accepted invalid host")
        };
        assert!(err.to_string().contains("mqtt.host"));
        assert!(!format!("{err:?} {err}").contains(host));
    }
}
#[test]
fn decimal_reduces_before_narrowing() {
    assert_eq!(
        "60.000000025".parse(),
        RefreshRate::new(2400000001, 40000000)
    );
    assert_eq!("0.0000000005".parse(), RefreshRate::new(1, 2000000000));
    assert!("4294967295.5".parse::<RefreshRate>().is_err());
    assert!("18446744073709551615.9".parse::<RefreshRate>().is_err());
}

#[test]
fn alias_alphabet_and_length() {
    for s in ["", "a.b", "x y", "é", "a/b", "a+", &"x".repeat(65)] {
        assert!(Alias::new(s).is_err(), "{s}");
    }
    for s in ["a", "A-z_09", &"x".repeat(64)] {
        assert!(Alias::new(s).is_ok());
    }
}
#[test]
fn profile_byte_limit_and_whitespace() {
    for s in ["", " a", "a ", "a\nb", "a\u{85}", &"é".repeat(33)] {
        assert!(ProfileName::new(s).is_err(), "{s}");
    }
    for s in ["a", "Living room", &"é".repeat(32)] {
        assert!(ProfileName::new(s).is_ok());
    }
}

#[test]
fn empty_mqtt_username() {
    let empty = EXAMPLE.replace("username = \"gaming-pc\"", "username = \"\"");
    let Err(err) = Config::parse(&empty) else {
        panic!("empty user name accepted")
    };
    assert_eq!(
        err.0,
        "mqtt.username: enter a user name or omit it for anonymous access"
    );
    assert!(Config::parse(&empty.replace("username =", "# username =")).is_ok());
}

#[test]
fn mqtt_approval_limit_counts_only_unattended_profiles_even_without_a_broker() {
    let mut text = String::from("[displays.a]\ntechnology='hdmi'\n");
    for i in 0..300 {
        text.push_str(&format!(
            "[profiles.p{i}]\nunattended={}\non=[{{display='a',primary=true,resolution='100x50',refresh='60'}}]\n",
            i < 128
        ));
    }
    assert_eq!(Config::parse(&text).unwrap().profiles.len(), 300);
    let extra = text.replacen("unattended=false", "unattended=true", 1);
    let err = Config::parse(&extra).unwrap_err();
    assert!(err.0.contains("128") && err.0.contains("unattended = false"));
}

#[test]
fn readable_names() {
    let named = |s: &str| {
        DUAL.replace(
            "[profiles.dual]",
            &format!("[profiles.dual]\ndisplay_name=\"{s}\""),
        )
    };
    for s in ["Été 12 & A-B_C.,()+'/東京", &"é".repeat(32), "DUAL"] {
        Config::parse(&named(s)).unwrap();
    }
    for s in [
        "",
        " a",
        "a ",
        "a  b",
        "a\tb",
        "a\nb",
        "a\u{301}",
        "a\u{345}",
        "a\u{200b}",
        "a\u{202e}",
        "a\u{3164}",
        "a\u{115f}",
        "a\u{1160}",
        "a\u{ffa0}",
        "a\u{2066}",
        "a\u{feff}",
        "a\u{200d}",
        "a!",
        "a\u{a0}b",
        &"é".repeat(33),
    ] {
        assert!(Config::parse(&named(s)).is_err(), "{s:?}");
    }
    let second = DUAL
        .split_once("[profiles.dual]")
        .unwrap()
        .1
        .replace("profiles.dual", "profiles.Dual");
    let pair = |s: String| format!("{s}\n[profiles.Dual]\n{second}");
    Config::parse(&pair(DUAL.into())).unwrap();
    rejects(&pair(named("dual")), "display_name");
    rejects(
        &pair(named("Été")).replace("[profiles.Dual]", "[profiles.Dual]\ndisplay_name='ÉTÉ'"),
        "display_name",
    );
}
