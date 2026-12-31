//! What a connection's sign-in needs beyond Codex's own login: stored keys and
//! own apps (`keys`), the one-time page the phone types them into (`one_time`,
//! `inputs`), and the board (`board`) that the Settings page (`desk`), a call's
//! owner and the sign-in without a call (`runner`) share.
pub(crate) mod attempt;
mod board;
mod desk;
pub(crate) mod inputs;
pub(crate) mod keys;
pub(crate) mod one_time;
pub(crate) mod runner;
pub(crate) mod standing;

pub(crate) use board::BoardWatch;
pub use board::ConnectionBoard;
pub use desk::{ConnectionDesk, Due, Refusal};
pub use keys::connection_env;
pub use runner::sign_in;
