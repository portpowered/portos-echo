//! T3: the callback front (`front`), and the connections owner on a fake app
//! server with the real front on ephemeral ports (`connect`, `manage`), and
//! Port OS through the grant owner on the synthetic issuer (`portos`), and
//! `ChatGPT` connectors on a fake directory (`chatgpt`), the one-time page
//! (`typed`) and the Settings page beside a call (`desk`).
mod chatgpt;
mod connect;
mod desk;
mod fake;
mod fixed_name;
mod front;
mod manage;
mod portos;
mod typed;

/// The phone's port in the config crate is the firewall's open port.
#[test]
fn phone_port_constants_agree() {
    assert_eq!(echo_config::PHONE_PORT, echo_boot::firewall::CONNECT_CALLBACK_PORT);
}
