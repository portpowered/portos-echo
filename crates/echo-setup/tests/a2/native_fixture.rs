//! Temporary rooted-device and release inputs for the C1 setup witness.
use super::*;

pub(super) const BINARY_MEMBER: &[u8] = b"AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA\x1a\r\nB\r\n";
pub(super) const BINARY_SHA: &str = "ba5b789a246ee1da04e195c2407f8e57b9650685b2be6b0e67180a484debe879";

pub(super) fn seed_device(root: &Scratch, driver: &std::path::Path) -> Test {
    let driver = driver.to_str().ok_or("driver path is not UTF-8")?;
    for (path, bytes) in [
        ("native-driver", driver.as_bytes()),
        ("boot-count", b"0"),
        ("vendor/etc/selinux/precompiled_sepolicy", b"original policy"),
        (
            "system/local/models/keyword/en-US/COMPUTER/pryon.manifest",
            b"stock model manifest",
        ),
    ] {
        let path = root.0.join(path);
        fs::create_dir_all(path.parent().ok_or("fixture path missing parent")?)?;
        fs::write(path, bytes)?;
    }
    fs::create_dir_all(root.0.join("system/etc/init"))?;
    fs::create_dir_all(root.0.join("data/local"))?;
    Ok(())
}

pub(super) fn make_native(root: &Scratch) -> Test {
    make_native_with(root, b"")
}

pub(super) fn make_native_with(root: &Scratch, capability: &[u8]) -> Test {
    use sha2::{Digest as _, Sha256};

    let source = root.0.join("bundle");
    let path = source.join("MANIFEST");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path)?)?;
    let members = manifest["files"].as_object_mut().ok_or("missing files")?;
    for name in integrity::LEGACY_MEMBERS {
        fs::remove_file(source.join(name))?;
        members.remove(*name);
    }
    let apk = b"fixture-apk:native-c1";
    let tag = b"PORTOS_ECHO_APK_PAYLOAD_1!".map(|byte| byte ^ 0xa5);
    let bridge = [
        tag.as_slice(),
        Sha256::digest(apk).as_slice(),
        &u32::try_from(apk.len())?.to_le_bytes(),
        apk,
        capability,
    ]
    .concat();
    fs::write(source.join("bin/echo-bridge"), &bridge)?;
    members.insert("bin/echo-bridge".to_owned(), integrity::digest(&bridge).into());
    let name = "bin/codex-app-server";
    fs::write(source.join(name), BINARY_MEMBER)?;
    members.insert(name.to_owned(), integrity::digest(BINARY_MEMBER).into());
    let name = "examples/bridge.echo.toml";
    let config = include_bytes!("../../../../examples/bridge.echo.toml");
    fs::write(source.join(name), config)?;
    members.insert(name.to_owned(), integrity::digest(config).into());
    manifest["format"] = 2.into();
    manifest["components"] = serde_json::json!({"echo_screen":{"sha256":integrity::digest(apk)}});
    let mut encoded = serde_json::to_vec(&manifest)?;
    // Match the published v0.1.1 manifest's full attribution inventory size.
    encoded.resize(451_429, b' ');
    fs::write(path, encoded)?;
    fs::write(root.0.join("native-release"), "")?;
    Ok(())
}
