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
    Guard::blocked(2, binding).save(&layout).unwrap();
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
    let scope = layout.portos.as_ref().unwrap().scope();
    for (state, sha, valid) in [
        ("eligible", json!("1".repeat(64)), true),
        ("staged", json!("a".repeat(64)), true),
        ("attempted", json!("z".repeat(64)), false),
        ("blocked", json!(null), true),
        ("blocked", json!("a".repeat(64)), false),
        ("eligible", json!(null), false),
        ("unknown", json!(null), false),
    ] {
        let row = json!({"version":1, "generation":u64::MAX, "state":state, "grant_sha256":sha, "scope_sha256":scope});
        store_io::write_atomic(&guard_path(&layout), &serde_json::to_vec(&row).unwrap(), 0o600).unwrap();
        assert_eq!(Guard::read(&layout).is_some(), valid, "state: {state}");
    }
    let mut row = json!({"version":1, "generation":0, "state":"blocked", "grant_sha256":null});
    for wrong_scope in [None, Some(json!("z".repeat(64))), Some(json!("1".repeat(64)))] {
        if let Some(wrong_scope) = wrong_scope {
            row["scope_sha256"] = wrong_scope;
        }
        store_io::write_atomic(&guard_path(&layout), &serde_json::to_vec(&row).unwrap(), 0o600).unwrap();
        assert!(Guard::read(&layout).is_none());
    }
}
