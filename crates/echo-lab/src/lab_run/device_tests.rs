//! T2: the dispatcher loads on-device scenarios with the device driver's step parsing. Synthetic files only;
//! no adb, Echo, Ring or account is used. echo-lab-device's `onboard` tests check the same options' bridge.
use super::*;

const PRIVATE: &str = "/data/local/echo-bridge/private";

fn on_device(root: &Path, scenario: &str) -> Options {
    let launcher = serde_json::json!({"private_dir":PRIVATE,"config":format!("{PRIVATE}/bridge.toml"),
        "trace":format!("{PRIVATE}/trace.jsonl"),"hassmic_log":"/data/local/hassmic/boot.log",
        "binary":"/data/local/echo-bridge/bin/echo-bridge","run_as":"runas nobody 3990,inet,input"});
    let template = include_str!("../../../../examples/bridge.example.toml");
    for (name, contents) in [
        ("port", String::new()),
        ("adb", String::new()),
        ("bridge.toml", template.replace("echo.example.invalid", "127.0.0.1")),
        ("launcher.json", launcher.to_string()),
    ] {
        std::fs::write(root.join(name), contents).unwrap();
    }
    let file = |name: &str| root.join(name).to_string_lossy().into_owned();
    let fixed = "--driver device --bench ring --live real --stt stt --ring synthetic --speech-model synthetic";
    let mut args: Vec<String> = fixed.split(' ').map(String::from).collect();
    for (flag, value) in [
        ("--speech-endpoint", "http://127.0.0.1:1/v1".to_owned()),
        ("--port", file("port")),
        ("--adb", file("adb")),
        ("--bridge-config", file("bridge.toml")),
        ("--device-bridge", file("launcher.json")),
        ("--out", file("out")),
    ] {
        args.extend([flag.to_owned(), value]);
    }
    args.push(format!(
        "{}/../../tests/scenarios/{scenario}.yaml",
        env!("CARGO_MANIFEST_DIR")
    ));
    run_options::parse(&args).unwrap()
}

#[test]
fn t2_on_device_mode_loads_m1_and_m4_steps_at_t5_with_m4_speech_as_text() {
    for (scenario, milestone) in [("m1-hassmic-bridge", "M1"), ("m4-spoof-tool", "M4")] {
        let root = tempfile::tempdir().unwrap();
        let options = on_device(root.path(), scenario);
        assert!(options.bridge.is_none() && options.on_device.is_some() && options.bridge_config.is_some());
        let (loaded, tier, steps) = load(&options).unwrap();
        assert_eq!((loaded.as_str(), tier.as_str()), (milestone, "T5"));
        assert_eq!(
            steps.iter().any(|step| matches!(step, Step::SayText(_))),
            milestone == "M4"
        );
    }
}
