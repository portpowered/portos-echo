use super::*;
use base64::{Engine as _, engine::general_purpose::URL_SAFE_NO_PAD};

fn record(generation: Option<u64>, linked: bool) -> Vec<u8> {
    let key = p256::ecdsa::SigningKey::from_slice(&[1; 32]).unwrap();
    let point = key.verifying_key().to_sec1_point(false);
    let encode = |bytes: &[u8]| URL_SAFE_NO_PAD.encode(bytes);
    let mut value = json!({
        "version": 1, "client_id": "synthetic-client", "issuer": "http://127.0.0.1:1",
        "resource": "http://127.0.0.1:1/mcp", "private_key_jwk": {
            "kty": "EC", "crv": "P-256", "d": encode(&key.to_bytes()),
            "x": encode(point.x().unwrap()), "y": encode(point.y().unwrap())
        },
        "grant": linked.then(|| json!({"access_token":"synthetic-access", "refresh_token":"synthetic-refresh",
            "expires_at_unix": 123, "scope": "endpoint:read"})),
    });
    if let Some(generation) = generation {
        value["grant_generation"] = json!(generation);
    }
    serde_json::to_vec(&value).unwrap()
}

fn configured(private: &Path) -> Layout {
    let config = format!(
        "[echo]\nhost='127.0.0.1'\n[live]\nmode='chatgpt'\ncredential_file='{p}/live.json'\n[agent]\n\
         [screen]\npairing_token_file='{p}/screen-pairing.txt'\n[audit]\nlog_dir='{p}/logs'\n\
         [mcp]\nstate_dir='{p}/portos'\nclient_id='synthetic-client'\nscopes=['endpoint:read']\n[[mcp.server]]\n\
         name='portos'\nurl='http://127.0.0.1:1/mcp'\nauth='portos_device_code'\n",
        p = private.display()
    );
    let layout = Layout::new(
        &private.join("bridge.toml"),
        &BridgeConfig::from_toml_str(&config).unwrap(),
    );
    store_io::write_atomic(&layout.current().join("bridge.toml"), config.as_bytes(), 0o600).unwrap();
    layout
}

#[test]
fn portos_grant_policy_uses_tracked_generation_and_exact_bytes() {
    let root = tempfile::tempdir().unwrap();
    let layout = configured(root.path());
    let binding = layout.portos.as_ref().unwrap();
    let current = record(Some(3), true);
    let old = record(Some(2), true);
    let legacy = record(None, true);
    let unlinked = record(Some(3), false);
    copy_committed(&layout, 3, &current).unwrap();
    assert!(matches!(policy(&layout, binding, &old, Some(&current)), Policy::Older));
    assert!(matches!(
        policy(&layout, binding, &old, Some(&unlinked)),
        Policy::Unlinked
    ));
    assert!(matches!(
        policy(&layout, binding, &current, Some(&current)),
        Policy::Current
    ));
    assert!(matches!(
        policy(&layout, binding, &current, Some(&legacy)),
        Policy::Unverified
    ));
    assert!(matches!(policy(&layout, binding, &old, None), Policy::Unverified));
    assert!(matches!(
        policy(&layout, binding, &current, Some(b"{}")),
        Policy::Restore(_)
    ));
    let mut edited = current.clone();
    edited.push(b'\n');
    assert!(matches!(policy(&layout, binding, &edited, None), Policy::Unverified));
}

#[test]
fn portos_grant_policy_failed_backup_and_replaced_set_do_not_rearm_fenced_bytes() {
    let root = tempfile::tempdir().unwrap();
    let layout = configured(root.path());
    let binding = layout.portos.as_ref().unwrap();
    let copy = layout.current().join(key(&layout).unwrap());
    let old = record(Some(2), true);
    copy_committed(&layout, 2, &old).unwrap();
    Guard::blocked(2).save(&layout).unwrap();
    let new = record(Some(3), true);
    store_io::write_atomic(&binding.path, &new, 0o600).unwrap();
    fs::write(
        copy.with_file_name(format!(".grant.json.tmp-{}", std::process::id())),
        b"injected collision",
    )
    .unwrap();
    assert_eq!(
        copy_committed(&layout, 3, &new).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert_eq!(fs::read(&binding.path).unwrap(), new);
    assert_eq!(fs::read(&copy).unwrap(), old);
    assert!(matches!(policy(&layout, binding, &old, None), Policy::Unverified));
    let replacement = store_io::read_set(&layout.current(), &layout).unwrap();
    store_io::publish(&layout.last_good(), &replacement, std::time::UNIX_EPOCH).unwrap();
    assert!(matches!(policy(&layout, binding, &old, None), Policy::Unverified));
    assert_eq!(Guard::read(&layout).unwrap().generation, 2);
}

#[test]
fn portos_grant_schema_rejects_ambiguous_guards() {
    let root = tempfile::tempdir().unwrap();
    let layout = configured(root.path());
    let path = guard_path(&layout);
    Guard::blocked(u64::MAX).save(&layout).unwrap();
    let blocked = json!({"version":1, "generation":u64::MAX, "state":"blocked", "grant_sha256":null});
    assert_eq!(
        serde_json::from_slice::<serde_json::Value>(&fs::read(&path).unwrap()).unwrap(),
        blocked
    );
    fs::remove_file(scope_path(&layout)).unwrap();
    assert_eq!(Guard::read_at(&layout, &path).unwrap().generation, u64::MAX);
    assert!(Guard::read(&layout).is_none());
    Guard::blocked(u64::MAX).save(&layout).unwrap();
    for (state, sha, valid) in [
        ("eligible", json!("1".repeat(64)), true),
        ("staged", json!("a".repeat(64)), true),
        ("attempted", json!("a".repeat(64)), true),
        ("attempted", json!("z".repeat(64)), false),
        ("blocked", json!(null), true),
        ("blocked", json!("a".repeat(64)), false),
        ("eligible", json!(null), false),
        ("unknown", json!(null), false),
    ] {
        let row = json!({"version":1, "generation":u64::MAX, "state":state, "grant_sha256":sha});
        store_io::write_atomic(&path, &serde_json::to_vec(&row).unwrap(), 0o600).unwrap();
        assert_eq!(Guard::read(&layout).is_some(), valid, "state: {state}");
    }
    let mut extra = blocked.clone();
    extra["scope_sha256"] = json!(layout.portos.as_ref().unwrap().scope());
    let mut missing = blocked.clone();
    missing.as_object_mut().unwrap().remove("grant_sha256");
    let mut wrong_version = blocked.clone();
    wrong_version["version"] = json!(2);
    let mut wrong_generation = blocked;
    wrong_generation["generation"] = json!(-1);
    for row in [extra, missing, wrong_version, wrong_generation] {
        store_io::write_atomic(&path, &serde_json::to_vec(&row).unwrap(), 0o600).unwrap();
        assert!(Guard::read(&layout).is_none());
    }
}

#[test]
fn portos_grant_policy_scope_write_failure_preserves_the_original_fence() {
    let root = tempfile::tempdir().unwrap();
    let mut layout = configured(root.path());
    let original = layout.portos.as_ref().unwrap();
    let alternate = Binding {
        path: root.path().join("alternate/grant.json"),
        resource: original.resource.clone(),
        client_id: original.client_id.clone(),
    };
    Guard::blocked(3).save(&layout).unwrap();
    let obstruction = scope_path(&layout).with_file_name(format!(".portos-freshness.scope.tmp-{}", std::process::id()));
    fs::write(obstruction, b"injected collision").unwrap();

    let original = layout.portos.replace(alternate).unwrap();
    assert_eq!(
        Guard::blocked(0).save(&layout).unwrap_err().kind(),
        io::ErrorKind::AlreadyExists
    );
    assert!(Guard::read(&layout).is_none());
    layout.portos = Some(original);
    let guard = Guard::read(&layout).unwrap();
    assert_eq!(guard.generation, 3);
    assert!(guard.state == Status::Blocked);
}

/// The device sequence: a rotation commits generation 3 at boot, the endpoint
/// refresh fences it and writes ahead, the token endpoint answers without
/// `invalid_grant` and the process ends. The next start stages the committed
/// copy for one confirming refresh instead of starting unlinked, and again
/// after a start killed during that refresh. Once the issuer refused it, the
/// copy is gone and nothing is offered again.
#[test]
fn portos_grant_boot_recovers_the_committed_copy_after_an_unanswered_refresh() {
    let root = tempfile::tempdir().unwrap();
    let layout = configured(root.path());
    let live = layout.portos.as_ref().unwrap().path.clone();
    let current = record(Some(3), true);
    let write_ahead = record(Some(3), false);
    copy_committed(&layout, 3, &current).unwrap();
    Guard::blocked(3).save(&layout).unwrap();
    store_io::write_atomic(&live, &write_ahead, 0o600).unwrap();
    assert!(startup::prepare(&layout).unwrap() == (Boot::Confirm, Some(3)));
    assert_eq!(fs::read(&live).unwrap(), current);
    let guard = Guard::read(&layout).unwrap();
    assert!(guard.state == Status::Attempted && guard.generation == 3);

    store_io::write_atomic(&live, &write_ahead, 0o600).unwrap();
    assert!(startup::prepare(&layout).unwrap() == (Boot::Confirm, Some(3)));

    fs::remove_file(layout.current().join(key(&layout).unwrap())).unwrap();
    store_io::write_atomic(&live, &write_ahead, 0o600).unwrap();
    assert!(startup::prepare(&layout).unwrap() == (Boot::Ordinary, Some(3)));
    assert_eq!(fs::read(&live).unwrap(), write_ahead);
}

/// A fence alone never unlinks a grant still on disk: the issuer decides at its
/// next refresh. A staged copy whose attempt left it on disk is confirmed
/// again, since the write-ahead precedes the request; a newer grant serves.
#[test]
fn portos_grant_boot_serves_a_fenced_grant_that_is_still_linked() {
    let root = tempfile::tempdir().unwrap();
    let layout = configured(root.path());
    let live = layout.portos.as_ref().unwrap().path.clone();
    let current = record(Some(3), true);
    copy_committed(&layout, 3, &current).unwrap();
    store_io::write_atomic(&live, &current, 0o600).unwrap();
    Guard::blocked(3).save(&layout).unwrap();
    assert!(startup::prepare(&layout).unwrap() == (Boot::Ordinary, Some(3)));
    let attempted = Guard {
        state: Status::Attempted,
        grant_sha256: Some(digest(&current)),
        ..Guard::blocked(3)
    };
    attempted.save(&layout).unwrap();
    assert!(startup::prepare(&layout).unwrap() == (Boot::Confirm, Some(3)));
    let newer = record(Some(4), true);
    store_io::write_atomic(&live, &newer, 0o600).unwrap();
    assert!(startup::prepare(&layout).unwrap() == (Boot::Ordinary, Some(3)));
    assert_eq!(fs::read(&live).unwrap(), newer);
}
