//! What the Clean up tabs list, picked from a finished disk usage tree: the largest files, the space per kind, and the old files of
//! a folder. Nothing here deletes. A file Windows or a program needs ([`crate::duplicates::is_protected`]) and a cloud file whose
//! content is not on the disk (putting it away frees nothing) are never listed. Blocking work: not for the interface thread.

use std::collections::HashMap;
use std::hash::Hash;
use std::path::{Path, PathBuf};

use crate::diskusage::DiskTree;
use crate::duplicates::{SKIP_ATTRS, is_protected, look};

/// A file as it is on the disk now.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Item {
    pub path: PathBuf,
    pub size: u64,
    /// Last write time (FILETIME), to tell later whether the file is still the one listed.
    pub modified: u64,
}

/// A time as a FILETIME (100 ns since 1601), what [`Item::modified`] is compared with.
pub fn filetime(t: std::time::SystemTime) -> u64 {
    let unix = t.duration_since(std::time::UNIX_EPOCH).unwrap_or_default();
    116_444_736_000_000_000 + (unix.as_nanos() / 100) as u64
}

/// The file as it is now, or `None` when it is gone, needed by Windows or a program, or not really on this disk.
fn listable(path: PathBuf, roots: &[String]) -> Option<Item> {
    let (size, modified, attributes) = look(&path)?;
    (attributes & SKIP_ATTRS == 0 && !is_protected(&path, attributes, roots)).then_some(Item { path, size, modified })
}

/// The files under `under` of `min` bytes or more whose name `keep` takes, biggest first, at most `limit`. `roots` are
/// [`crate::duplicates::protected_roots`]. A folder smaller than `min` in all is not even entered, so a drive costs little, and
/// only the files that end up listed are looked at on the disk (and the ones passed over before them).
pub fn largest(tree: &DiskTree, under: u32, min: u64, limit: usize, roots: &[String], keep: &dyn Fn(&str) -> bool) -> Vec<Item> {
    let mut ids = Vec::new();
    let mut stack = vec![under];
    while let Some(d) = stack.pop() {
        for c in tree.children(d).filter(|&c| tree.size(c) >= min) {
            if !tree.is_dir(c) {
                if keep(tree.name(c)) {
                    ids.push(c);
                }
            } else if !is_protected(&tree.path(c), 0, roots) {
                stack.push(c);
            }
        }
    }
    ids.sort_unstable_by(|&a, &b| tree.size(b).cmp(&tree.size(a)).then_with(|| tree.name(a).cmp(tree.name(b))));
    let mut out: Vec<Item> = ids.into_iter().filter_map(|i| listable(tree.path(i), roots)).filter(|i| i.size >= min).take(limit).collect();
    // (a file may have grown or shrunk since the walk)
    out.sort_by(|a, b| b.size.cmp(&a.size));
    out
}

/// Bytes and number of files per kind under `under`, biggest first. Everything counts here, protected files too: it says where the
/// space is, not what may go.
pub fn by_kind<K: Eq + Hash>(tree: &DiskTree, under: u32, kind: &dyn Fn(&str) -> K) -> Vec<(K, u64, u32)> {
    let mut sums: HashMap<K, (u64, u32)> = HashMap::new();
    let mut stack = vec![under];
    while let Some(d) = stack.pop() {
        for c in tree.children(d) {
            if tree.is_dir(c) {
                stack.push(c);
            } else {
                let s = sums.entry(kind(tree.name(c))).or_default();
                s.0 += tree.size(c);
                s.1 += 1;
            }
        }
    }
    let mut out: Vec<(K, u64, u32)> = sums.into_iter().map(|(k, (bytes, files))| (k, bytes, files)).collect();
    out.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)));
    out
}

/// The files directly in `dir` last changed before `before` (a FILETIME), biggest first, at most `limit`.
pub fn old_files(dir: &Path, before: u64, limit: usize, roots: &[String]) -> Vec<Item> {
    let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
    let mut out: Vec<Item> = entries.flatten().filter_map(|e| listable(e.path(), roots)).filter(|i| i.modified < before).collect();
    out.sort_by(|a, b| b.size.cmp(&a.size).then_with(|| a.path.cmp(&b.path)));
    out.truncate(limit);
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diskusage::Progress;
    use std::fs;
    use std::sync::atomic::AtomicBool;

    struct Temp(PathBuf);
    impl Drop for Temp {
        fn drop(&mut self) {
            let _ = fs::remove_dir_all(&self.0);
        }
    }

    fn temp(tag: &str) -> Temp {
        let root = std::env::temp_dir().join(format!("rf-cleanup-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&root);
        fs::create_dir_all(root.join("a/deep")).unwrap();
        fs::create_dir_all(root.join("sys")).unwrap();
        for (name, size) in [("top.txt", 100), ("a/one.mp4", 1000), ("a/deep/two.mp4", 5000), ("a/deep/small.txt", 20), ("sys/driver.bin", 9000)] {
            fs::write(root.join(name), vec![1u8; size]).unwrap();
        }
        Temp(root)
    }

    fn tree(root: &Path) -> DiskTree {
        DiskTree::build(root, &AtomicBool::new(false), &Progress::default())
    }

    fn names(items: &[Item]) -> Vec<String> {
        items.iter().map(|i| i.path.file_name().unwrap().to_string_lossy().into_owned()).collect()
    }

    fn sys_root(root: &Path) -> Vec<String> {
        vec![format!("{}\\", root.join("sys").to_string_lossy().to_lowercase())]
    }

    #[test]
    fn the_largest_files_come_first_and_only_as_many_as_asked() {
        let d = temp("largest");
        let t = tree(&d.0);
        let all = largest(&t, 0, 100, 10, &[], &|_| true);
        assert_eq!(names(&all), ["driver.bin", "two.mp4", "one.mp4", "top.txt"], "a file of exactly the least size counts, one below does not");
        assert_eq!(all[1].size, 5000);
        assert!(crate::duplicates::unchanged(&all[1].path, all[1].size, all[1].modified));
        assert_eq!(names(&largest(&t, 0, 100, 2, &[], &|_| true)), ["driver.bin", "two.mp4"]);
        let deep = t.find(&d.0.join("a").join("deep")).unwrap();
        assert_eq!(names(&largest(&t, deep, 0, 10, &[], &|_| true)), ["two.mp4", "small.txt"]);
    }

    #[test]
    fn protected_files_are_not_listed_and_do_not_use_up_the_rows() {
        let d = temp("protected");
        let t = tree(&d.0);
        assert_eq!(names(&largest(&t, 0, 100, 2, &sys_root(&d.0), &|_| true)), ["two.mp4", "one.mp4"]);
        let _ = std::process::Command::new("attrib").arg("+s").arg(d.0.join("a/one.mp4")).status();
        assert_eq!(names(&largest(&t, 0, 100, 9, &sys_root(&d.0), &|_| true)), ["two.mp4", "top.txt"], "marked System");
    }

    #[test]
    fn a_kind_filter_and_a_file_that_went_away() {
        let d = temp("filter");
        let t = tree(&d.0);
        let mp4 = |n: &str| n.ends_with(".mp4");
        assert_eq!(names(&largest(&t, 0, 0, 10, &[], &mp4)), ["two.mp4", "one.mp4"]);
        fs::remove_file(d.0.join("a/deep/two.mp4")).unwrap();
        assert_eq!(names(&largest(&t, 0, 0, 1, &[], &mp4)), ["one.mp4"]);
    }

    #[test]
    fn kinds_add_up_biggest_first() {
        let d = temp("kinds");
        let mut t = tree(&d.0);
        let ext = |n: &str| n.rsplit('.').next().unwrap().to_string();
        assert_eq!(by_kind(&t, 0, &ext), [("bin".to_string(), 9000, 1), ("mp4".to_string(), 6000, 2), ("txt".to_string(), 120, 2)]);
        t.remove(t.find(&d.0.join("sys")).unwrap());
        assert_eq!(by_kind(&t, 0, &ext)[0].0, "mp4", "what was deleted no longer counts");
    }

    #[test]
    fn old_files_are_only_those_right_in_the_folder() {
        let d = temp("old");
        for n in ["old.zip", "bigger.zip"] {
            fs::write(d.0.join(n), vec![1u8; if n == "old.zip" { 50 } else { 70 }]).unwrap();
        }
        let year_ago = std::time::SystemTime::now() - std::time::Duration::from_secs(365 * 86400);
        for n in ["old.zip", "bigger.zip", "a/one.mp4"] {
            fs::File::options().write(true).open(d.0.join(n)).unwrap().set_modified(year_ago).unwrap();
        }
        let before = filetime(std::time::SystemTime::now() - std::time::Duration::from_secs(90 * 86400));
        assert_eq!(names(&old_files(&d.0, before, 10, &[])), ["bigger.zip", "old.zip"]);
        assert_eq!(names(&old_files(&d.0, before, 1, &[])), ["bigger.zip"]);
        assert!(old_files(&d.0.join("none"), before, 10, &[]).is_empty());
    }
}
