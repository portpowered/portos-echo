use serde_json::json;

#[test]
fn watch_tool_condition_schema() {
    let specs = super::super::runner_specs();
    let watch = specs.iter().find(|spec| spec.name == "watch").unwrap();
    let args = &watch.input_schema;
    assert_eq!(args["required"], json!(["label", "on", "prompt", "timeout_seconds"]));
    assert_eq!(args["additionalProperties"], false);
    assert_eq!(
        args["properties"]["timeout_seconds"],
        json!({"type":"integer","minimum":10,"maximum":7200})
    );
    assert_eq!(args["properties"]["speak"], json!({"type":"boolean","default":true}));
    let condition = &args["properties"]["on"];
    let variants = condition["oneOf"].as_array().unwrap();
    let sources: Vec<_> = variants
        .iter()
        .map(|schema| &schema["properties"]["source"]["const"])
        .collect();
    assert_eq!(sources, ["file", "cloud_task", "portos", "portos", "presence"]);
    assert_eq!(variants[2]["required"], json!(["source", "route", "attribute"]));
    assert_eq!(variants[2]["properties"]["equals"], json!({}));
    assert_eq!(variants[3]["required"], json!(["source", "route", "event"]));
    assert_eq!(
        variants[4]["properties"]["state"]["enum"],
        json!(["present", "arrived", "left", "looking"])
    );
    assert_eq!(
        &specs
            .iter()
            .find(|spec| spec.name == "start_loop")
            .unwrap()
            .input_schema["properties"]["until"],
        condition
    );
}
