//! T1: the cloud tools over a fake [`CloudTasks`]: environment choice, the
//! duplicate-start guard, argument checks and fixed error codes.
use super::*;
use echo_codex_embed::{CloudFuture, CreatedCloudTask, DiffCounts};
use std::sync::Mutex as Plain;

#[derive(Default)]
struct Fake {
    environments: Vec<CloudEnvironment>,
    error: Option<CloudError>,
    /// `(environment, brief, branch)` of every start.
    starts: Plain<Vec<(String, String, String)>>,
    reads: Plain<Vec<String>>,
}

impl CloudTasks for Fake {
    fn environments(&self) -> CloudFuture<'_, Vec<CloudEnvironment>> {
        Box::pin(async move { self.error.map_or_else(|| Ok(self.environments.clone()), Err) })
    }

    fn start<'a>(&'a self, env_id: &'a str, brief: &'a str, branch: &'a str) -> CloudFuture<'a, CreatedCloudTask> {
        Box::pin(async move {
            let mut starts = self.starts.lock().unwrap();
            starts.push((env_id.into(), brief.into(), branch.into()));
            let id = format!("task_e_{}", starts.len());
            Ok(CreatedCloudTask {
                url: format!("tasks/{id}"),
                id,
            })
        })
    }

    fn tasks<'a>(&'a self, env_id: Option<&'a str>, limit: u8) -> CloudFuture<'a, Vec<CloudTaskRow>> {
        Box::pin(async move {
            Ok(vec![CloudTaskRow {
                id: format!("{}/{limit}", env_id.unwrap_or("all")),
                title: "Lint check".into(),
                status: "ready",
                updated_at: None,
                environment_label: Some("portos-echo".into()),
                diff: DiffCounts {
                    files_changed: 1,
                    lines_added: 2,
                    lines_removed: 0,
                },
                url: String::new(),
            }])
        })
    }

    fn task<'a>(&'a self, id: &'a str) -> CloudFuture<'a, CloudTaskDetail> {
        Box::pin(async move {
            self.reads.lock().unwrap().push(id.into());
            Err(CloudError::NotFound)
        })
    }
}

fn env(id: &str, label: Option<&str>) -> CloudEnvironment {
    CloudEnvironment {
        id: id.into(),
        label: label.map(Into::into),
        pinned: false,
    }
}

fn cloud(environments: Vec<CloudEnvironment>) -> (Cloud, Arc<Fake>) {
    let fake = Arc::new(Fake {
        environments,
        ..Fake::default()
    });
    (Cloud::new(Arc::clone(&fake) as Arc<dyn CloudTasks>, None), fake)
}

async fn call(cloud: &Cloud, name: &str, args: Value, run: Option<&Arc<()>>) -> ToolResult {
    cloud.call(name, &args, run).await.unwrap()
}

#[tokio::test]
async fn start_chooses_the_environment_or_returns_the_list_to_ask_from() {
    let one = vec![env("env-1", Some("portos-echo"))];
    let two = vec![env("env-1", Some("portos-echo")), env("env-2", Some("Infinite-You"))];
    let twins = vec![env("env-1", Some("web")), env("env-2", Some("WEB"))];
    let cases = [
        (one.clone(), json!({"brief":"b"}), Ok("env-1")),
        (
            one,
            json!({"brief":"b","environment":"other"}),
            Err("environment_not_found"),
        ),
        (
            two.clone(),
            json!({"brief":"b","environment":"infinite-you"}),
            Ok("env-2"),
        ),
        (two.clone(), json!({"brief":"b","environment":"env-1"}), Ok("env-1")),
        (two.clone(), json!({"brief":"b"}), Err("environment_ambiguous")),
        (
            two,
            json!({"brief":"b","environment":"nope"}),
            Err("environment_not_found"),
        ),
        (
            twins,
            json!({"brief":"b","environment":"web"}),
            Err("environment_ambiguous"),
        ),
        (vec![], json!({"brief":"b"}), Err("no_environments")),
    ];
    for (environments, args, expected) in cases {
        let count = environments.len();
        let (cloud, fake) = cloud(environments);
        let result = call(&cloud, START, args.clone(), None).await;
        let starts = fake.starts.lock().unwrap().clone();
        match expected {
            Ok(id) => {
                assert!(!result.is_error, "{args}");
                assert_eq!(starts, [(id.to_owned(), "b".to_owned(), "main".to_owned())], "{args}");
                assert_eq!(result.content["task_id"], "task_e_1");
            }
            Err(code) => {
                assert!(result.is_error && starts.is_empty(), "{args}");
                assert_eq!(result.content["error"], code, "{args}");
                let listed = result.content["environments"].as_array().map_or(0, Vec::len);
                assert_eq!(listed, if code == "no_environments" { 0 } else { count }, "{args}");
            }
        }
    }
}

#[tokio::test]
async fn a_repeated_start_in_one_run_returns_the_first_task() {
    let (cloud, fake) = cloud(vec![env("env-1", Some("portos-echo"))]);
    let (run, next) = (Arc::new(()), Arc::new(()));
    let brief = json!({"brief":"run make lint-shape","branch":"dev"});
    let first = call(&cloud, START, brief.clone(), Some(&run)).await;
    let again = call(&cloud, START, brief.clone(), Some(&run)).await;
    let other = call(&cloud, START, json!({"brief":"another"}), Some(&run)).await;
    let later = call(&cloud, START, brief, Some(&next)).await;

    assert_eq!(
        (&first.content["task_id"], &first.content["duplicate"]),
        (&json!("task_e_1"), &json!(false))
    );
    assert_eq!(
        (&again.content["task_id"], &again.content["duplicate"]),
        (&json!("task_e_1"), &json!(true))
    );
    assert_eq!(other.content["task_id"], "task_e_2");
    assert_eq!(later.content["task_id"], "task_e_3");
    assert_eq!(first.content["environment"], "portos-echo");
    assert_eq!(fake.starts.lock().unwrap().len(), 3);
    assert_eq!(fake.starts.lock().unwrap()[0].2, "dev");
    // A new call's session starts with an empty guard.
    let fresh = call(&cloud.for_call(), START, json!({"brief":"another"}), Some(&run)).await;
    assert_eq!(fresh.content["task_id"], "task_e_4");
}

#[tokio::test]
async fn arguments_and_failures_give_fixed_codes() {
    let (cloud, fake) = cloud(vec![env("env-1", Some("portos-echo"))]);
    let invalid = [
        (START, json!({})),
        (START, json!({"brief":"   "})),
        (START, json!({"brief":"b","best_of_n":4})),
        (TASKS, json!({"limit":0})),
        (TASKS, json!({"limit":21})),
        (TASK, json!({"task_id":"../environments"})),
        (ENVIRONMENTS, json!({"x":1})),
    ];
    for (name, args) in invalid {
        let result = call(&cloud, name, args.clone(), None).await;
        assert_eq!(
            (result.is_error, &result.content),
            (true, &json!({"error":"invalid_arguments"})),
            "{args}"
        );
    }
    assert!(fake.starts.lock().unwrap().is_empty() && fake.reads.lock().unwrap().is_empty());

    let rows = call(&cloud, TASKS, json!({"environment":"PORTOS-ECHO"}), None).await;
    assert_eq!(rows.content["tasks"][0]["task_id"], "env-1/5");
    let all = call(&cloud, TASKS, json!({"limit":3}), None).await;
    assert_eq!(all.content["tasks"][0]["task_id"], "all/3");
    let missing = call(&cloud, TASK, json!({"task_id":"task_e_9"}), None).await;
    assert_eq!(missing.content, json!({"error":"not_found"}));
    assert!(cloud.call("show_emotion", &json!({}), None).await.is_none());

    let fake = Arc::new(Fake {
        error: Some(CloudError::NotSignedIn),
        ..Fake::default()
    });
    let signed_out = Cloud::new(fake, None);
    let result = call(&signed_out, ENVIRONMENTS, json!({}), None).await;
    assert_eq!(
        (result.is_error, result.content),
        (true, json!({"error":"not_signed_in"}))
    );
}

#[test]
fn the_specs_are_the_reserved_names() {
    let names: Vec<String> = specs().into_iter().map(|spec| spec.name).collect();
    assert_eq!(names, NAMES);
}
