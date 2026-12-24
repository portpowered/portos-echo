use super::*;
use echo_screen_contract::settings_v2::{
    CatalogConnectionV2, ConnectionAppRequestV2, ConnectionApprovalV2, ConnectionAuthV2, ConnectionInputV2,
    ConnectionKeyRequestV2, ConnectionOperationV2, ConnectionSigninV2, ConnectionStatusV2, ConnectionsV2,
    SavedConnectionV2, SettingsVersionV2,
};
use serde_json::{Value, from_value, json};

#[test]
fn a_connections_snapshot_round_trips_without_any_secret_field() -> Result<(), Box<dyn Error>> {
    round_trip(
        &ConnectionsV2 {
            version: SettingsVersionV2,
            catalog: vec![CatalogConnectionV2 {
                name: "tracker".into(),
                display_name: "Tracker".into(),
                auth: vec![ConnectionAuthV2::Oauth, ConnectionAuthV2::Key],
                picture: None,
                notice: None,
                setup_url: None,
                redirect_url: None,
            }],
            connections: vec![SavedConnectionV2 {
                name: "docs".into(),
                display_name: "docs".into(),
                auth: ConnectionAuthV2::Key,
                status: ConnectionStatusV2::Pending,
                approval: ConnectionApprovalV2::ReadOnly,
                key_set: true,
                picture: None,
            }],
            signin: Some(ConnectionSigninV2 {
                name: "tracker".into(),
                input: ConnectionInputV2::Signin,
                url: "https://example.invalid/authorize".into(), // lint-rules: allow-literal wire serialization fixture
                expires_at_unix: 1_800_000_300,
            }),
            message: None,
        },
        concat!(
            r#"{"version":2,"catalog":[{"name":"tracker","display_name":"Tracker","auth":["oauth","key"]}],"#,
            r#""connections":[{"name":"docs","display_name":"docs","auth":"key","status":"pending","#,
            r#""approval":"read_only","key_set":true}],"signin":{"name":"tracker","input":"signin","#,
            r#""url":"https://example.invalid/authorize","expires_at_unix":1800000300}}"# // lint-rules: allow-literal wire serialization fixture
        ),
    )
}

#[test]
fn connection_operations_are_strict() -> Result<(), Box<dyn Error>> {
    round_trip(
        &ConnectionOperationV2::Connect {
            version: SettingsVersionV2,
            name: "tracker".into(),
            url: None,
            auth: None,
            header: None,
        },
        r#"{"operation":"connect","version":2,"name":"tracker"}"#,
    )?;
    for wire in [
        json!({"operation":"cancel","version":2}),
        json!({"operation":"disconnect","version":2,"name":"tracker","confirm":true}),
        json!({"operation":"set_approval","version":2,"name":"tracker","approval":"approve"}),
        json!({"operation":"connect","version":2,"name":"docs","url":"https://example.invalid/mcp","auth":"key","header":"X-Api-Key"}), // lint-rules: allow-literal wire serialization fixture
    ] {
        assert_eq!(
            serde_json::to_value(from_value::<ConnectionOperationV2>(wire.clone())?)?,
            wire
        );
    }
    for wire in [
        json!({"operation":"disconnect","version":2,"name":"tracker"}),
        json!({"operation":"disconnect","version":2,"name":"tracker","confirm":false}),
        json!({"operation":"connect","version":1,"name":"tracker"}),
        json!({"operation":"connect","version":2,"name":"tracker","url":Value::Null}),
        json!({"operation":"connect","version":2,"name":"tracker","key":"SYNTHETIC_VALUE"}),
    ] {
        assert!(from_value::<ConnectionOperationV2>(wire.clone()).is_err(), "{wire}");
    }
    Ok(())
}

#[test]
fn connection_secrets_are_write_only_inputs() -> Result<(), Box<dyn Error>> {
    let key: ConnectionKeyRequestV2 = from_value(json!({"version":2,"key":"SYNTHETIC_VALUE"}))?;
    assert_eq!(key.key.into_inner(), "SYNTHETIC_VALUE");
    let app: ConnectionAppRequestV2 =
        from_value(json!({"version":2,"client_id":"synthetic-client","client_secret":"SYNTHETIC_VALUE"}))?;
    assert_eq!(app.client_secret.into_inner(), "SYNTHETIC_VALUE");
    assert!(from_value::<ConnectionKeyRequestV2>(json!({"version":2,"key":"x","name":"docs"})).is_err());
    Ok(())
}
