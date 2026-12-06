//! 録画を置く場所の空き。

use std::path::{Path, PathBuf};

use splitfeed_core::record::DiskSpace;
use sysinfo::Disks;

/// このPCのディスクに聞く。
pub struct SystemDisk;

/// Windows の長い書き方（`\\?\C:\…`）を、ふつうの書き方に直す。ディスクの一覧はふつうの書き方で出る。
fn plain(path: PathBuf) -> PathBuf {
    match path.to_str().and_then(|text| text.strip_prefix(r"\\?\")) {
        Some(rest) if !rest.starts_with("UNC") => PathBuf::from(rest),
        _ => path,
    }
}

impl DiskSpace for SystemDisk {
    fn free_bytes(&self, dir: &Path) -> Option<u64> {
        // 近道（リンク）をたどった本当の場所で調べる。
        let dir = plain(dir.canonicalize().ok()?);
        let disks = Disks::new_with_refreshed_list().ok()?;
        // そのフォルダを含むディスクのうち、置き場がいちばん深いもの。
        disks
            .iter()
            .filter(|disk| dir.starts_with(disk.mount_point()))
            .max_by_key(|disk| disk.mount_point().components().count())
            .map(|disk| disk.available_space())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reads_the_free_space_of_a_real_folder() {
        let dir = tempfile::tempdir().unwrap();
        let free = SystemDisk.free_bytes(dir.path());
        assert!(free.is_some_and(|bytes| bytes > 0), "{free:?}");
        // 無いフォルダは「分からない」。
        assert_eq!(SystemDisk.free_bytes(&dir.path().join("missing")), None);
    }

    #[test]
    fn long_windows_paths_are_made_plain() {
        assert_eq!(
            plain(PathBuf::from(r"\\?\C:\Users\x\Videos")),
            PathBuf::from(r"C:\Users\x\Videos")
        );
        assert_eq!(
            plain(PathBuf::from(r"\\?\UNC\server\share")),
            PathBuf::from(r"\\?\UNC\server\share")
        );
        assert_eq!(plain(PathBuf::from("/home/x")), PathBuf::from("/home/x"));
    }
}
