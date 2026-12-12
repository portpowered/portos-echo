//! T2: the dispatcher loads the M3 scenario for the sim driver as echo-lab-call's native M3 tests build its
//! steps (`m3::world::tests::native_steps`): each `say` as M3's utterance text, every other step through the
//! kit's parser, then the budgets. Synthetic options only; no bridge runs.
use super::*;

fn shape(step: &Step) -> (std::mem::Discriminant<Step>, Option<String>) {
    let detail = match step {
        Step::SayText(text) => Some(text.clone()),
        Step::Budget(name, ceiling) => Some(format!("{name}={ceiling}")),
        _ => None,
    };
    (std::mem::discriminant(step), detail)
}

#[test]
fn t2_sim_loads_m3_says_as_utterance_text_then_budgets() {
    let scenario = format!(
        "{}/../../tests/scenarios/m3-full-duplex.yaml",
        env!("CARGO_MANIFEST_DIR")
    );
    let root = tempfile::tempdir().unwrap();
    let bridge = std::env::current_exe().unwrap();
    let options = run_options::parse(&[
        scenario.clone(),
        "--driver".into(),
        "sim".into(),
        "--bridge".into(),
        bridge.to_string_lossy().into_owned(),
        "--out".into(),
        root.path().join("artifacts").to_string_lossy().into_owned(),
    ])
    .unwrap();
    let (milestone, tier, steps) = load(&options).unwrap();
    assert_eq!((milestone.as_str(), tier.as_str()), ("M3", "T3"));
    let value = crate::lab_validate::load(&scenario).unwrap();
    let mut expected: Vec<Step> = value["steps"]
        .as_array()
        .unwrap()
        .iter()
        .map(|step| match step["say"].as_str() {
            Some(say) => sim::m3::utterance(say).unwrap(),
            None => sim::parse_step(step, &scenario).unwrap(),
        })
        .collect();
    for (name, ceiling) in value["budgets"].as_object().unwrap() {
        expected.push(Step::Budget(name.clone(), ceiling.as_f64().unwrap()));
    }
    let shapes = |steps: &[Step]| steps.iter().map(shape).collect::<Vec<_>>();
    assert_eq!(shapes(&steps), shapes(&expected));
    assert_eq!(steps.iter().filter(|step| matches!(step, Step::SayText(_))).count(), 3);
}
