use super::*;
use crate::BridgeConfig;

const BASE: &str = include_str!("../../../../examples/bridge.example.toml");

#[test]
fn park_config_loads_bounds_and_rejects_invalid_values() {
    let read = |fields: &str| BridgeConfig::from_toml_str(&format!("{BASE}\n[wakes]\n{fields}"));
    for cap in [1, 480] {
        assert!(read(&format!("park_max_minutes={cap}\npark_presence_camera=false")).is_ok());
    }
    for (key, value) in [
        ("park_max_minutes", "0"),
        ("park_max_minutes", "481"),
        ("park_presence_camera", "1"),
    ] {
        let error = read(&format!("{key}={value}")).unwrap_err().to_string();
        assert!(error.contains(&format!("wakes.{key}")), "{error}");
    }
}

#[test]
fn config_wakes_defaults_when_table_or_keys_are_absent() {
    let defaults = WakesConfig {
        max_durable: 32,
        max_session: 8,
        min_period_seconds: 5,
        loop_max_minutes: 30,
        missed_grace_seconds: 300,
    };
    assert_eq!(BridgeConfig::from_toml_str(BASE).unwrap().wakes, defaults);
    assert_eq!(
        BridgeConfig::from_toml_str(&format!("{BASE}\n[wakes]\nmax_session=1"))
            .unwrap()
            .wakes,
        WakesConfig {
            max_session: 1,
            ..defaults
        }
    );
}

#[test]
fn config_wakes_bounds_every_key() {
    let read = |fields: &str| BridgeConfig::from_toml_str(&format!("{BASE}\n[wakes]\n{fields}"));
    assert_eq!(
        read("max_durable=1\nmax_session=1\nmin_period_seconds=1\nloop_max_minutes=1\nmissed_grace_seconds=1")
            .unwrap()
            .wakes,
        WakesConfig {
            max_durable: 1,
            max_session: 1,
            min_period_seconds: 1,
            loop_max_minutes: 1,
            missed_grace_seconds: 1,
        }
    );
    assert_eq!(
        read("max_durable=128\nmax_session=32\nmin_period_seconds=20\nloop_max_minutes=120\nmissed_grace_seconds=1200")
            .unwrap()
            .wakes,
        WakesConfig {
            max_durable: 128,
            max_session: 32,
            min_period_seconds: 20,
            loop_max_minutes: 120,
            missed_grace_seconds: 1200,
        }
    );
    for (key, max) in [
        ("max_durable", 128),
        ("max_session", 32),
        ("min_period_seconds", 20),
        ("loop_max_minutes", 120),
        ("missed_grace_seconds", 1200),
    ] {
        for invalid in [-1, 0, max + 1] {
            let error = read(&format!("{key}={invalid}")).unwrap_err().to_string();
            assert!(error.contains(&format!("wakes.{key}")), "{error}");
        }
    }
}
