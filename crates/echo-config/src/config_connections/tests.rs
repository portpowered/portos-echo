//! T1: the catalog, `[connections]` and the overlay list, offline.
use super::*;
use crate::{BridgeConfig, ConnectionsConfig};

const EXAMPLE: &str = include_str!("../../../../examples/bridge.example.toml");
const USER_URL: &str = "https://mcp.example.test/mcp"; // lint-rules: allow-literal synthetic connection fixture, never contacted

fn base_error(section: &str) -> String {
    BridgeConfig::from_toml_str(&format!("{EXAMPLE}\n[connections]\n{section}\n"))
        .unwrap_err()
        .to_string()
}

#[test]
fn connections_section_defaults_and_bounds() {
    let config = BridgeConfig::from_toml_str(EXAMPLE).unwrap();
    assert_eq!(
        config.connections,
        ConnectionsConfig {
            codex_callback_port: 8766,
            login_timeout_secs: 300,
        }
    );
    let tuned = BridgeConfig::from_toml_str(&format!(
        "{EXAMPLE}\n[connections]\ncodex_callback_port = 18766\nlogin_timeout_secs = 30\n"
    ))
    .unwrap();
    assert_eq!(tuned.connections.codex_callback_port, 18766);
    assert_eq!(tuned.connections.login_timeout_secs, 30);
    for value in [29, 601] {
        assert_eq!(
            base_error(&format!("login_timeout_secs = {value}")),
            "connections.login_timeout_secs: must be within 30..=600"
        );
    }
    for port in [8765, 1023, 0] {
        assert_eq!(
            base_error(&format!("codex_callback_port = {port}")),
            "connections.codex_callback_port: expected 1024..=65535, not the phone-facing port"
        );
    }
    assert_eq!(base_error("SYNTHETIC_VALUE = 1"), "connections: unknown field");
    assert_eq!(
        base_error("codex_callback_port = 'SYNTHETIC_VALUE'"),
        "connections.codex_callback_port: invalid type or value"
    );
}

#[test]
fn catalog_has_notion_with_dcr() {
    let notion = &connection_catalog()[0];
    assert_eq!(notion.name, "notion");
    assert_eq!(notion.display_name, "Notion");
    assert_eq!(notion.url, "https://mcp.notion.com/mcp"); // lint-rules: allow-literal shipped catalog assertion, never contacted
    assert_eq!(notion.client_id, None);
    assert_eq!(notion.approval, ApprovalMode::Approve);
    assert_eq!(notion.scopes, Vec::<String>::new());
    assert_eq!(notion.enabled_tools, None);
    assert_eq!(notion.auth, [ConnectionAuth::Oauth]);
}

/// `connection_catalog` is empty when the file does not parse, so parse it here.
#[test]
fn every_catalog_entry_is_usable_by_name() {
    let parsed = toml::from_str::<Catalog>(CATALOG).unwrap().entry;
    assert_eq!(parsed, connection_catalog());
    let mut spoken = BTreeSet::new();
    let mut urls = BTreeSet::new();
    for entry in &parsed {
        let name = &entry.name;
        validate_connection_name(name, None).unwrap();
        validate_connection_url(&entry.url).unwrap();
        assert!(urls.insert(&entry.url), "{name}");
        // A spoken name means one entry: its name, display name and aliases.
        let own: BTreeSet<String> = [name, &entry.display_name]
            .into_iter()
            .chain(&entry.aliases)
            .map(|text| text.to_lowercase())
            .collect();
        for text in own {
            assert!(spoken.insert(text), "{name}");
        }
        assert!(!entry.auth.is_empty(), "{name}");
        // The user must be told where to make a key or their own app.
        let needs_setup = entry.auth.iter().any(|auth| *auth != ConnectionAuth::Oauth);
        assert_eq!(entry.setup_url.is_some(), needs_setup, "{name}");
        if let Some(url) = &entry.setup_url {
            validate_connection_url(url).unwrap();
        }
        validate_header(entry.header.as_deref(), ConnectionAuth::Key).unwrap();
        assert!(
            entry.notice.as_ref().is_none_or(|text| text.chars().count() <= 80),
            "{name}"
        );
    }
}

/// Notion works with the IP address today, and Google takes only loopback.
#[test]
fn catalog_names_the_sign_ins_that_use_the_fixed_name() {
    let named: Vec<&str> = connection_catalog()
        .iter()
        .filter(|entry| entry.fixed_name)
        .map(|entry| entry.name.as_str())
        .collect();
    assert_eq!(named, ["linear", "zapier", "stripe", "monday", "slack", "asana"]);
}

/// Every picture is a small, inert file with a row in `NOTICE.md`, and no file
/// lies unused.
#[test]
fn catalog_pictures_match_their_files_and_notices() {
    let folder = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../web/screen/assets/connections");
    let page = std::fs::read_to_string(folder.join("NOTICE.md")).unwrap();
    let noticed: BTreeSet<String> = page
        .lines()
        .filter_map(|line| line.strip_prefix("| `")?.split_once(".svg`"))
        .map(|(name, _)| name.to_owned())
        .collect();
    let files: BTreeSet<String> = std::fs::read_dir(&folder)
        .unwrap()
        .map(|file| file.unwrap().file_name().into_string().unwrap())
        .filter(|name| name != "NOTICE.md")
        .map(|name| name.strip_suffix(".svg").unwrap().to_owned())
        .collect();
    let named: BTreeSet<String> = connection_catalog()
        .iter()
        .filter_map(|entry| entry.picture.clone())
        .collect();
    assert_eq!(named, files);
    assert_eq!(named, noticed);
    for name in &named {
        let svg = std::fs::read_to_string(folder.join(format!("{name}.svg"))).unwrap();
        assert!(svg.len() <= 8 * 1024, "{name}");
        assert!(svg.starts_with("<svg "), "{name}");
        let inert = svg.to_lowercase();
        for banned in [
            "<script",
            "<style",
            "<text",
            "<image",
            "<foreignobject",
            "href",
            "font",
            "url(",
            " on",
        ] {
            assert!(!inert.contains(banned), "{name}: {banned}");
        }
    }
}

#[test]
fn approval_modes_map_to_codex() {
    assert_eq!(ApprovalMode::Approve.codex_mode(), "approve");
    assert_eq!(ApprovalMode::ReadOnly.codex_mode(), "writes");
}

#[test]
fn overlay_round_trips_connections() {
    let text = format!(
        "[[connections]]\nname = \"notion\"\n\n[[connections]]\nname = \"docs\"\nurl = \"{USER_URL}\"\napproval = \"read_only\"\n"
    );
    let overlay = SettingsOverlay::from_toml_str(&text).unwrap();
    let expected = vec![
        SettingsConnection {
            name: "notion".into(),
            url: None,
            approval: None,
            ..Default::default()
        },
        SettingsConnection {
            name: "docs".into(),
            url: Some(USER_URL.into()),
            approval: Some(ApprovalMode::ReadOnly),
            ..Default::default()
        },
    ];
    assert_eq!(overlay.connections(), expected);
    // Key order inside an entry follows toml's map: sorted for this crate alone,
    // insertion order once the workspace turns on `preserve_order`.
    let encoded = overlay.to_toml_string().unwrap();
    assert_eq!(
        encoded.parse::<toml::Table>().unwrap(),
        text.parse::<toml::Table>().unwrap()
    );
    let again = SettingsOverlay::from_toml_str(&encoded).unwrap();
    assert_eq!(again, overlay);
    assert_eq!(again.to_toml_string().unwrap(), encoded);
    // A patch without the list keeps it; a patch with one replaces it whole.
    let cap = SettingsOverlay::from_toml_str("[agent]\ndaily_request_cap = 4\n").unwrap();
    let merged = overlay.merge(&cap);
    assert_eq!(merged.connections(), expected);
    assert_eq!(
        SettingsOverlay::from_toml_str(&merged.to_toml_string().unwrap()).unwrap(),
        merged
    );
    assert_eq!(merged.without_connections(), cap);
    let cleared = merged.merge(&SettingsOverlay::default().with_connections(Vec::new()));
    assert_eq!(cleared.connections(), []);
    let reloaded = SettingsOverlay::from_toml_str(&cleared.to_toml_string().unwrap()).unwrap();
    assert_eq!(reloaded, cleared);
    assert_eq!(reloaded.merge(&cap).connections(), []);
    let config = BridgeConfig::from_toml_str(EXAMPLE).unwrap();
    assert_eq!(overlay.apply_to(&config).unwrap(), config);
}

#[test]
fn overlay_refuses_unknown_connection_keys_safely() {
    for text in [
        "[[connections]]\nname = 'notion'\nSYNTHETIC_VALUE = 1\n",
        "[[connections]]\nname = 'notion'\napproval = 'SYNTHETIC_VALUE'\n",
        "connections = 'SYNTHETIC_VALUE'\n",
    ] {
        let error = SettingsOverlay::from_toml_str(text).unwrap_err().to_string();
        assert_eq!(error, "connections: invalid type or value");
    }
}

#[test]
fn resolve_merges_catalog_and_user() {
    let overlay = SettingsOverlay::default().with_connections(vec![
        SettingsConnection {
            name: "notion".into(),
            url: None,
            approval: Some(ApprovalMode::ReadOnly),
            ..Default::default()
        },
        SettingsConnection {
            name: "docs".into(),
            url: Some(USER_URL.into()),
            approval: None,
            ..Default::default()
        },
    ]);
    let resolved = resolve_connections(&overlay, Some("portos_live")).unwrap();
    assert_eq!(
        resolved,
        [
            Connection {
                name: "notion".into(),
                display_name: "Notion".into(),
                url: connection_catalog()[0].url.clone(),
                client_id: None,
                scopes: Vec::new(),
                enabled_tools: None,
                approval: ApprovalMode::ReadOnly,
                source: ConnectionSource::Catalog,
                auth: ConnectionAuth::Oauth,
                header: None,
            },
            Connection {
                name: "docs".into(),
                display_name: "docs".into(),
                url: USER_URL.into(),
                client_id: None,
                scopes: Vec::new(),
                enabled_tools: None,
                approval: ApprovalMode::Approve,
                source: ConnectionSource::User,
                auth: ConnectionAuth::Oauth,
                header: None,
            },
        ]
    );
}

#[test]
fn resolve_defaults_approval_and_refuses_url_mixups() {
    let catalog_default = SettingsOverlay::default().with_connections(vec![SettingsConnection {
        name: "notion".into(),
        url: None,
        approval: None,
        ..Default::default()
    }]);
    assert_eq!(
        resolve_connections(&catalog_default, None).unwrap()[0].approval,
        ApprovalMode::Approve
    );
    let refused = |name: &str, url: Option<&str>| {
        let overlay = SettingsOverlay::default().with_connections(vec![SettingsConnection {
            name: name.into(),
            url: url.map(Into::into),
            approval: None,
            ..Default::default()
        }]);
        resolve_connections(&overlay, None).unwrap_err().to_string()
    };
    // An address of the user's own wins over a catalog entry of the same name.
    let own = SettingsOverlay::default().with_connections(vec![SettingsConnection {
        name: "notion".into(),
        url: Some(USER_URL.into()),
        ..Default::default()
    }]);
    let own = &resolve_connections(&own, None).unwrap()[0];
    assert_eq!((own.source, own.url.as_str()), (ConnectionSource::User, USER_URL));
    assert_eq!(refused("docs", None), "connections.url: missing required field");
    assert_eq!(resolve_connections(&SettingsOverlay::default(), None).unwrap(), []);
}

#[test]
fn overlay_refuses_duplicates_and_the_port_os_name() {
    let entry = |name: &str| SettingsConnection {
        name: name.into(),
        url: Some("http://127.0.0.1:18080/mcp".into()),
        approval: None,
        ..Default::default()
    };
    let twice = SettingsOverlay::default().with_connections(vec![entry("docs"), entry("docs")]);
    let duplicate = SettingsOverlay::from_toml_str(&twice.to_toml_string().unwrap()).unwrap_err();
    assert_eq!(duplicate.to_string(), "connections.name: duplicate connection name");
    let input = EXAMPLE
        .replace("name = \"local-test\"", "name = \"portos_live\"")
        .replace("auth = \"none\"", "auth = \"portos_device_code\"");
    let base = BridgeConfig::from_toml_str(&input).unwrap();
    assert_eq!(base.mcp.server[0].auth, crate::McpAuth::PortosDeviceCode);
    for taken in ["portos", "portos_live"] {
        let overlay = SettingsOverlay::default().with_connections(vec![entry(taken)]);
        let text = overlay.apply_to(&base).unwrap_err().to_string();
        assert_eq!(text, "connections.name: reserved for Port OS");
    }
    let docs = SettingsOverlay::default().with_connections(vec![entry("docs")]);
    assert_eq!(docs.apply_to(&base).unwrap(), base);
}

fn chatgpt(id: &str, display: Option<&str>) -> SettingsConnection {
    SettingsConnection {
        name: id.into(),
        source: Some(EntrySource::Chatgpt),
        display_name: display.map(Into::into),
        ..Default::default()
    }
}

#[test]
fn chatgpt_entries_round_trip_apart_from_the_device_list() {
    let mut off = chatgpt("connector_spoof-mail", Some("Spoof Mail"));
    off.enabled = Some(false);
    off.approval = Some(ApprovalMode::ReadOnly);
    let overlay = SettingsOverlay::default().with_connections(vec![
        chatgpt("connector_gmail", Some("Gmail")),
        off,
        SettingsConnection {
            name: "notion".into(),
            source: Some(EntrySource::Device),
            ..Default::default()
        },
    ]);
    let text = overlay.to_toml_string().unwrap();
    assert!(text.contains("source = \"chatgpt\""), "{text}");
    let parsed = SettingsOverlay::from_toml_str(&text).unwrap();
    assert_eq!(parsed, overlay);
    let device: Vec<_> = resolve_connections(&parsed, None)
        .unwrap()
        .into_iter()
        .map(|c| c.name)
        .collect();
    assert_eq!(device, ["notion"]);
    assert_eq!(
        chatgpt_apps(&parsed).unwrap(),
        [
            ChatGptApp {
                id: "connector_gmail".into(),
                display_name: "Gmail".into(),
                enabled: true,
                approval: ApprovalMode::Approve,
            },
            ChatGptApp {
                id: "connector_spoof-mail".into(),
                display_name: "Spoof Mail".into(),
                enabled: false,
                approval: ApprovalMode::ReadOnly,
            },
        ]
    );
}

#[test]
fn chatgpt_entries_refuse_bad_shapes_without_echoing_them() {
    let refused = |entry: SettingsConnection| {
        let overlay = SettingsOverlay::default().with_connections(vec![entry]);
        resolve_connections(&overlay, None).unwrap_err().to_string()
    };
    let id = "connections.name: expected an app id of up to 128 letters, digits, underscores or hyphens";
    assert_eq!(refused(chatgpt("bad id!", Some("Gmail"))), id);
    assert_eq!(refused(chatgpt(&"a".repeat(129), Some("Gmail"))), id);
    let name = "connections.display_name: expected 1 to 64 characters without control characters";
    assert_eq!(refused(chatgpt("connector_gmail", None)), name);
    assert_eq!(refused(chatgpt("connector_gmail", Some("Gm\nail"))), name);
    let mut url = chatgpt("connector_gmail", Some("Gmail"));
    url.url = Some(USER_URL.into());
    assert_eq!(refused(url), "connections.url: chatgpt connection takes no url");
    let device = SettingsConnection {
        name: "notion".into(),
        enabled: Some(false),
        ..Default::default()
    };
    assert_eq!(refused(device), "connections.source: field is for chatgpt entries only");
    let twice = SettingsOverlay::default().with_connections(vec![
        chatgpt("connector_gmail", Some("Gmail")),
        chatgpt("connector_gmail", Some("Gmail")),
    ]);
    assert_eq!(
        resolve_connections(&twice, None).unwrap_err().to_string(),
        "connections.name: duplicate connection name"
    );
}

#[test]
fn a_connection_signs_in_the_way_its_entry_says() {
    let resolve = |lines: &str| {
        let text = format!("[[connections]]\nname = \"docs\"\nurl = \"{USER_URL}\"\n{lines}\n");
        SettingsOverlay::from_toml_str(&text)
            .and_then(|overlay| resolve_connections(&overlay, None))
            .map(|list| (list[0].auth, list[0].header.clone()))
            .map_err(|error| error.to_string())
    };
    assert_eq!(resolve(""), Ok((ConnectionAuth::Oauth, None)));
    assert_eq!(resolve("auth = \"key\""), Ok((ConnectionAuth::Key, None)));
    assert_eq!(
        resolve("auth = \"key\"\nheader = \"X-Api-Key\""),
        Ok((ConnectionAuth::Key, Some("X-Api-Key".into())))
    );
    let refused = "connections.header: expected a header name, on a connection that uses a key";
    assert_eq!(resolve("header = \"X-Api-Key\""), Err(refused.into()));
    assert_eq!(
        resolve("auth = \"key\"\nheader = \"SYNTHETIC VALUE\""),
        Err(refused.into())
    );
    let notion = SettingsOverlay::from_toml_str("[[connections]]\nname = \"notion\"\nauth = \"key\"\n");
    assert_eq!(
        notion
            .and_then(|overlay| resolve_connections(&overlay, None))
            .unwrap_err()
            .to_string(),
        "connections.auth: the catalog service does not take this sign-in"
    );
}
