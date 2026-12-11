//! The echo-bridge binary's boot, install and exec roles, and the screen APK it carries. The binary dispatches
//! to them from `echo-bridge boot`, `install`, `exec` and `--version`; they never start the voice runtime.
pub mod boot;
pub mod exec_role;
pub mod install;
pub mod screen_apk;
