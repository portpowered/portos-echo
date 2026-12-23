//! T1 durable publication: repair, adoption, streamed media and the sweep.
use super::super::tests::{archive, prepare, valid_files};
use super::super::{Error, jobs};
use std::{
    fs,
    path::Path,
    sync::{Arc, atomic::AtomicBool},
};

const ID: &str = "template@0.1.0";

/// The pack template with a clip large enough to span many copy buffers.
fn large_files() -> Vec<(&'static str, Vec<u8>)> {
    let mut files = valid_files();
    files[2].1 = (0..300_000_u32).map(|n| n.to_le_bytes()[0]).collect();
    files
}

fn install(root: &Path, bytes: &[u8]) -> Result<(String, bool), Error> {
    prepare(root, bytes, None)?.publish(root, &AtomicBool::new(false))
}

fn names(root: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(root)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn pack_install_repairs_a_truncated_same_pin_copy_and_keeps_a_whole_one() {
    let root = tempfile::tempdir().unwrap();
    let files = large_files();
    let bytes = archive(&files);
    assert_eq!(install(root.path(), &bytes), Ok((ID.into(), true)));
    let marker = root.path().join(format!(".{ID}.sha256"));
    let pin = fs::read(&marker).unwrap();
    assert_eq!(pin.len(), 64);

    // A power cut kept the tree and its marker but lost the clip's tail.
    let clip = root.path().join(ID).join("idle.webm");
    fs::write(&clip, &files[2].1[..1000]).unwrap();
    assert_eq!(install(root.path(), &bytes), Ok((ID.into(), true)));
    assert_eq!(fs::read(&clip).unwrap(), files[2].1);
    assert_eq!(fs::read(&marker).unwrap(), pin);

    // Same size, wrong bytes: the compare reads past the sizes.
    let mut flipped = files[2].1.clone();
    flipped[250_000] ^= 0xff;
    fs::write(&clip, &flipped).unwrap();
    assert_eq!(install(root.path(), &bytes), Ok((ID.into(), true)));
    assert_eq!(fs::read(&clip).unwrap(), files[2].1);

    // A whole copy stays as it is, and nothing temporary is left behind.
    assert_eq!(install(root.path(), &bytes), Ok((ID.into(), false)));
    assert_eq!(names(root.path()), [format!(".{ID}.sha256"), ID.to_owned()]);
}

#[test]
fn pack_install_adopts_an_unmarked_identical_tree_and_refuses_a_different_one() {
    let root = tempfile::tempdir().unwrap();
    let bytes = archive(&valid_files());
    assert_eq!(install(root.path(), &bytes), Ok((ID.into(), true)));
    // A cut after the rename but before the marker leaves an unmarked tree.
    let marker = root.path().join(format!(".{ID}.sha256"));
    let pin = fs::read(&marker).unwrap();
    fs::remove_file(&marker).unwrap();
    assert_eq!(install(root.path(), &bytes), Ok((ID.into(), false)));
    assert_eq!(fs::read(&marker).unwrap(), pin);

    // An unmarked tree with other bytes is not ours to replace.
    fs::remove_file(&marker).unwrap();
    fs::write(root.path().join(ID).join("rest.png"), b"hand-edited").unwrap();
    assert_eq!(install(root.path(), &bytes), Err(Error::Conflict));
    assert_eq!(fs::read(root.path().join(ID).join("rest.png")).unwrap(), b"hand-edited");
    assert_eq!(names(root.path()), [ID.to_owned()]);
}

#[test]
fn pack_install_streams_a_model_to_disk_and_still_checks_its_magic() {
    let pack = br#"{"format":1,"name":"template","version":"0.1.0","character":{"rest":"rest.png","vrm":"model.vrm"}}"#;
    let mut model = b"glTF".to_vec();
    model.extend((0..200_000_u32).map(|n| n.to_le_bytes()[1]));
    let root = tempfile::tempdir().unwrap();
    let files = [
        ("pack.json", pack.to_vec()),
        ("rest.png", b"generated-rest".to_vec()),
        ("model.vrm", model.clone()),
    ];
    assert_eq!(install(root.path(), &archive(&files)), Ok((ID.into(), true)));
    assert_eq!(fs::read(root.path().join(ID).join("model.vrm")).unwrap(), model);

    let other = tempfile::tempdir().unwrap();
    let mut files = files;
    files[2].1[..4].copy_from_slice(b"PK\x03\x04");
    assert_eq!(
        prepare(other.path(), &archive(&files), None).err(),
        Some(Error::Reference)
    );
    assert_eq!(fs::read_dir(other.path()).unwrap().count(), 0);
}

#[tokio::test]
async fn pack_worker_start_sweeps_install_leftovers_and_keeps_packs_and_markers() {
    let home = tempfile::tempdir().unwrap();
    let root = home.path().join("screens");
    fs::create_dir_all(root.join(".pack-stage-Ab12Cd/template@0.1.0")).unwrap();
    fs::write(root.join(".pack-stage-Ab12Cd/template@0.1.0/rest.png"), b"x").unwrap();
    fs::write(root.join(".pack-download-Zz9yX8"), b"partial").unwrap();
    fs::write(root.join(".pack-pin-Qq7Ww6"), b"0").unwrap();
    let kept = [
        ".pack-stage-x@1.0.0.sha256",
        ".template@0.1.0.sha256",
        "pack-stage-x@1.0.0",
        "template@0.1.0",
    ];
    for name in kept {
        if name.ends_with(".sha256") {
            fs::write(root.join(name), "0".repeat(64)).unwrap();
        } else {
            fs::create_dir(root.join(name)).unwrap();
        }
    }
    let core = crate::screen_core::Core::new(&echo_contracts::secret::Secret::new("synthetic-pair".into()));
    // A stopped worker sweeps, then every loop returns at once.
    let (_stop, stop) = tokio::sync::watch::channel(true);
    let (_drain, drain) = tokio::sync::watch::channel(None);
    let (results, _received) = tokio::sync::mpsc::channel(1);
    let (_requests, requests) = tokio::sync::mpsc::channel::<jobs::Request>(1);
    let downloads = super::super::Downloads {
        home: home.path().to_owned(),
        ca: None,
        pins: Vec::new(),
    };
    let files = Arc::new(super::super::Files::default());
    super::super::start(
        downloads,
        Arc::new(tokio::sync::Mutex::new(core)),
        stop,
        drain,
        results,
        files,
        requests,
    )
    .await;
    assert_eq!(names(&root), kept);
}
