use super::{
    Args,
    launch::{Owners, TOKEN, prepare},
    parse,
};
use sha2::{Digest as _, Sha256};
use std::{
    ffi::OsString,
    fs,
    os::unix::fs::{MetadataExt as _, PermissionsExt as _},
    path::{Path, PathBuf},
};

const EXAMPLE: &str = include_str!("../../../../examples/bridge.example.toml");
const DIGEST: &str = "00112233445566778899aabbccddeeff00112233445566778899aabbccddeeff";

fn args(values: &[&str]) -> impl Iterator<Item = OsString> {
    values.iter().map(OsString::from).collect::<Vec<_>>().into_iter()
}

#[test]
fn parse_takes_a_loopback_listener_a_digest_and_an_absolute_workspace() {
    let parsed = parse(args(&[
        "--listen",
        "127.0.0.1:16910",
        "--token-sha256",
        DIGEST,
        "--workspace",
        "/data/home/workspace",
    ]))
    .unwrap();
    let mut digest = [0; 32];
    for (index, byte) in digest.iter_mut().enumerate() {
        *byte = u8::try_from(index % 16).unwrap() * 0x11;
    }
    assert_eq!(
        parsed,
        Args {
            listen: "127.0.0.1:16910".parse().unwrap(),
            token_sha256: digest,
            workspace: PathBuf::from("/data/home/workspace"),
        }
    );
}

#[test]
fn parse_rejects_wide_listeners_bad_digests_and_relative_workspaces() {
    let usage = "usage: exec --listen ADDR --token-sha256 HEX --workspace DIR";
    for (values, expected) in [
        (
            [
                "--listen",
                "0.0.0.0:16910", // lint-rules: allow-literal exec listener parser rejection fixture; no binding
                "--token-sha256",
                DIGEST,
                "--workspace",
                "/w",
            ],
            "listen address must be loopback with a nonzero port",
        ),
        (
            ["--listen", "127.0.0.1:0", "--token-sha256", DIGEST, "--workspace", "/w"],
            "listen address must be loopback with a nonzero port",
        ),
        (
            ["--listen", "127.0.0.1:1", "--token-sha256", "abc", "--workspace", "/w"],
            "invalid token digest",
        ),
        (
            ["--listen", "127.0.0.1:1", "--token-sha256", DIGEST, "--workspace", "w"],
            "workspace must be absolute",
        ),
        (
            ["--workspace", "/w", "--listen", "127.0.0.1:1", "--token-sha256", DIGEST],
            usage,
        ),
    ] {
        assert_eq!(parse(args(&values)), Err(expected));
    }
    assert_eq!(parse(args(&["--listen", "127.0.0.1:1"])), Err(usage));
}

/// A temporary installed root whose core and exec owners are both this test's uid.
struct Root {
    dir: tempfile::TempDir,
    owners: Owners,
}

impl Root {
    fn new(workspace: Option<&str>) -> std::io::Result<Self> {
        let dir = tempfile::tempdir()?;
        let root = dir.path();
        for name in ["private", "home"] {
            fs::create_dir(root.join(name))?;
            fs::set_permissions(root.join(name), fs::Permissions::from_mode(0o700))?;
        }
        let home = root.join("home");
        let workspace = workspace.map_or_else(|| home.join("workspace"), PathBuf::from);
        let config = format!(
            "{EXAMPLE}\n[home]\ndir = '{}'\n[codex]\nhome = '/absent/codex-home'\n[codex.exec]\nlisten = '127.0.0.1:16910'\ntoken_file = '{}'\nworkspace = '{}'\n",
            home.display(),
            root.join("private").join(TOKEN).display(),
            workspace.display(),
        );
        fs::write(root.join("private/bridge.toml"), config)?;
        let ids = (rustix::process::geteuid().as_raw(), rustix::process::getegid().as_raw());
        Ok(Self {
            dir,
            owners: Owners { core: ids, exec: ids },
        })
    }

    fn path(&self) -> &Path {
        self.dir.path()
    }

    fn mode(&self, path: &str) -> std::io::Result<u32> {
        Ok(fs::symlink_metadata(self.path().join(path))?.mode() & 0o7777)
    }
}

#[test]
fn prepare_creates_a_private_token_and_opens_the_home_to_the_workspace_only() {
    let root = Root::new(None).unwrap();
    let first = prepare(root.path(), root.owners).unwrap();
    let token = fs::read_to_string(root.path().join("private").join(TOKEN)).unwrap();
    let digest = hex::encode(Sha256::digest(token.as_bytes()));
    let workspace = root.path().join("home/workspace");

    assert_eq!(token.len(), 64);
    assert!(token.bytes().all(|byte| byte.is_ascii_hexdigit()), "{token}");
    assert_eq!(
        first,
        [
            "exec",
            "--listen",
            "127.0.0.1:16910",
            "--token-sha256",
            &digest,
            "--workspace",
            workspace.to_str().unwrap()
        ]
    );
    assert_eq!(
        (
            root.mode("private/exec-token.txt").unwrap(),
            root.mode("home").unwrap(),
            root.mode("home/workspace").unwrap()
        ),
        (0o600, 0o710, 0o700)
    );
    assert_eq!(prepare(root.path(), root.owners).unwrap(), first, "the token is stable");
    assert!(!root.path().join("private/.exec-token.txt.tmp").exists());
}

#[test]
fn prepare_refuses_other_paths_and_unsafe_directories() {
    let elsewhere = Root::new(Some("/absent/workspace")).unwrap();
    assert_eq!(
        prepare(elsewhere.path(), elsewhere.owners),
        Err("exec paths differ from the installed layout")
    );

    let open_home = Root::new(None).unwrap();
    fs::set_permissions(open_home.path().join("home"), fs::Permissions::from_mode(0o750)).unwrap();
    assert_eq!(
        prepare(open_home.path(), open_home.owners),
        Err("unsafe home directory")
    );

    let shared = Root::new(None).unwrap();
    fs::create_dir(shared.path().join("home/workspace")).unwrap();
    fs::set_permissions(shared.path().join("home/workspace"), fs::Permissions::from_mode(0o770)).unwrap();
    assert_eq!(prepare(shared.path(), shared.owners), Err("unsafe workspace directory"));

    let linked = Root::new(None).unwrap();
    std::os::unix::fs::symlink(linked.path().join("private"), linked.path().join("home/workspace")).unwrap();
    assert_eq!(prepare(linked.path(), linked.owners), Err("unsafe workspace directory"));

    let bad_token = Root::new(None).unwrap();
    fs::write(bad_token.path().join("private").join(TOKEN), "short").unwrap();
    assert_eq!(prepare(bad_token.path(), bad_token.owners), Err("invalid exec token"));
}

#[test]
fn prepare_copies_the_notes_into_the_workspace_once_without_following_links() {
    let root = Root::new(None).unwrap();
    let notes = plant_notes(&root).unwrap();
    // An interrupted earlier copy, with a link that must be unlinked, not followed.
    let staged = root.path().join("home/workspace/.notes-migration");
    fs::create_dir_all(&staged).unwrap();
    std::os::unix::fs::symlink(root.path().join("private"), staged.join("private")).unwrap();
    fs::set_permissions(root.path().join("home/workspace"), fs::Permissions::from_mode(0o700)).unwrap();

    prepare(root.path(), root.owners).unwrap();

    let copy = root.path().join("home/workspace/notes");
    let mut copied = walk(&copy).unwrap();
    copied.sort();
    assert_eq!(
        copied,
        [
            "shopping.md",
            "trips",
            "trips/2026",
            "trips/2026/june",
            "trips/2026/june/day.md"
        ]
    );
    for (path, text) in [("shopping.md", "milk"), ("trips/2026/june/day.md", "beach")] {
        assert_eq!(fs::read_to_string(copy.join(path)).unwrap(), text);
    }
    assert_eq!(
        (
            root.mode("home/workspace/notes").unwrap(),
            root.mode("home/workspace/notes/trips/2026").unwrap(),
            root.mode("home/workspace/notes/shopping.md").unwrap(),
        ),
        (0o700, 0o700, 0o600)
    );
    assert!(!staged.exists());
    assert!(root.path().join("private/bridge.toml").exists());
    assert_eq!(
        fs::read_to_string(notes.join("shopping.md")).unwrap(),
        "milk",
        "the original stays"
    );

    fs::write(copy.join("shopping.md"), "eggs").unwrap();
    fs::write(notes.join("later.md"), "after").unwrap();
    prepare(root.path(), root.owners).unwrap();
    assert_eq!(
        fs::read_to_string(copy.join("shopping.md")).unwrap(),
        "eggs",
        "a copy is never redone"
    );
    assert!(!copy.join("later.md").exists());
}

#[test]
fn prepare_without_notes_leaves_the_workspace_empty() {
    let root = Root::new(None).unwrap();
    prepare(root.path(), root.owners).unwrap();
    assert_eq!(walk(&root.path().join("home/workspace")).unwrap(), Vec::<String>::new());

    let linked = Root::new(None).unwrap();
    std::os::unix::fs::symlink(linked.path().join("private"), linked.path().join("home/notes")).unwrap();
    prepare(linked.path(), linked.owners).unwrap();
    assert_eq!(
        walk(&linked.path().join("home/workspace")).unwrap(),
        Vec::<String>::new()
    );
}

/// Two notes to copy, then what the copy must skip: a fourth directory level, a
/// staging draft, an oversized note, a symlink and a hard link to a secret.
fn plant_notes(root: &Root) -> std::io::Result<PathBuf> {
    let notes = root.path().join("home/notes");
    let secret = root.path().join("private/bridge.toml");
    fs::create_dir_all(notes.join("trips/2026/june/deeper"))?;
    fs::write(notes.join("shopping.md"), "milk")?;
    fs::write(notes.join("trips/2026/june/day.md"), "beach")?;
    fs::write(notes.join("trips/2026/june/deeper/lost.md"), "too deep")?;
    fs::write(notes.join(".note-tmp-1-0"), "draft")?;
    fs::write(notes.join("big.md"), vec![b'x'; 65_537])?;
    std::os::unix::fs::symlink(&secret, notes.join("secret.md"))?;
    fs::hard_link(&secret, notes.join("linked.md"))?;
    Ok(notes)
}

/// Every entry below `dir`, relative and without following links.
fn walk(dir: &Path) -> std::io::Result<Vec<String>> {
    let mut found = Vec::new();
    let mut pending = vec![dir.to_path_buf()];
    while let Some(next) = pending.pop() {
        for entry in fs::read_dir(&next)? {
            let path = entry?.path();
            found.push(path.strip_prefix(dir).unwrap_or(&path).to_string_lossy().into_owned());
            if fs::symlink_metadata(&path)?.is_dir() {
                pending.push(path);
            }
        }
    }
    Ok(found)
}
