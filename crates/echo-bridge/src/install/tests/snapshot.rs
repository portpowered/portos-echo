use std::{
    collections::BTreeMap,
    fs,
    os::unix::fs::MetadataExt,
    path::{Path, PathBuf},
};

use super::files;

pub(in crate::install) type Snapshot = BTreeMap<PathBuf, (u32, u32, u32, Option<Vec<u8>>)>;

pub(in crate::install) fn snapshot(root: &Path) -> Snapshot {
    fn walk(directory: &Path, result: &mut Snapshot) {
        for path in fs::read_dir(directory).unwrap().map(|entry| entry.unwrap().path()) {
            let meta = fs::symlink_metadata(&path).unwrap();
            let content = if meta.is_dir() {
                walk(&path, result);
                None
            } else {
                Some(fs::read(&path).unwrap())
            };
            result.insert(path, (meta.uid(), meta.gid(), files::mode(&meta), content));
        }
    }
    let mut paths = BTreeMap::new();
    walk(root, &mut paths);
    paths
}
