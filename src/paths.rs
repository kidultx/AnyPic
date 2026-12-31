//! Where screenshots and pasted images are written, and how they are named.
//!
//! Both the screenshot overlay and clipboard paste drop PNG files into `~/Pictures/AnyPic` (the
//! folder is created on the first save). Names carry the local wall-clock time to the second:
//! `shot-YYYYMMDD-HHMMSS.png` and `paste-YYYYMMDD-HHMMSS.png`. Two saves within the same second
//! never overwrite each other: the second becomes `…-2.png`, the third `…-3.png`, and so on.

use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::time::{SystemTime, UNIX_EPOCH};

/// Timestamp prefix for screenshots.
pub const SHOT_PREFIX: &str = "shot";
/// Timestamp prefix for images pasted from the clipboard.
pub const PASTE_PREFIX: &str = "paste";

/// `~/Pictures/AnyPic`, created on first save.
pub fn pictures_dir() -> Result<PathBuf, String> {
    let home = std::env::var_os("HOME").ok_or_else(|| "找不到 HOME 环境变量".to_owned())?;
    Ok(PathBuf::from(home).join("Pictures").join("AnyPic"))
}

/// Local wall-clock timestamp, `YYYYMMDD-HHMMSS`, from `/bin/date`.
pub fn timestamp() -> String {
    if let Ok(output) = Command::new("/bin/date").arg("+%Y%m%d-%H%M%S").output()
        && output.status.success()
    {
        let stamp = String::from_utf8_lossy(&output.stdout).trim().to_owned();
        if is_timestamp(&stamp) {
            return stamp;
        }
    }
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format!("{secs}")
}

/// `YYYYMMDD-HHMMSS`: 15 ASCII characters with the dash in the middle.
pub fn is_timestamp(stamp: &str) -> bool {
    let bytes = stamp.as_bytes();
    bytes.len() == 15
        && bytes[8] == b'-'
        && bytes
            .iter()
            .enumerate()
            .all(|(i, b)| i == 8 || b.is_ascii_digit())
}

/// File name for the `n`-th file of one second: `{prefix}-{stamp}.png`, then `…-2.png`, `…-3.png`.
fn name_for(prefix: &str, stamp: &str, n: u32) -> String {
    if n <= 1 {
        format!("{prefix}-{stamp}.png")
    } else {
        format!("{prefix}-{stamp}-{n}.png")
    }
}

/// Writes `bytes` to a brand-new file `dir / {prefix}-{stamp}.png`, creating `dir` if needed.
///
/// An existing file is never overwritten — even one with the same bytes (two pastes of the same
/// image are two files) — and the name is claimed atomically with `create_new`, so a file that
/// appears between the check and the write still sends the writer to the next number. Returns
/// the path written.
pub fn write_unique_png(
    dir: &Path,
    prefix: &str,
    stamp: &str,
    bytes: &[u8],
) -> Result<PathBuf, String> {
    fs::create_dir_all(dir).map_err(|e| format!("创建目录 {} 失败：{e}", dir.display()))?;
    for n in 1..=9999u32 {
        let path = dir.join(name_for(prefix, stamp, n));
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(e) = file.write_all(bytes) {
                    let _ = fs::remove_file(&path);
                    return Err(format!("写入 {} 失败：{e}", path.display()));
                }
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {}
            Err(e) => return Err(format!("写入 {} 失败：{e}", path.display())),
        }
    }
    Err(format!("同名文件太多：{prefix}-{stamp}.png"))
}

/// `~/Pictures/AnyPic/shot-….png` for display: the home directory is shortened to `~`.
pub fn tilde(path: &Path) -> String {
    if let Some(home) = std::env::var_os("HOME")
        && let Ok(rest) = path.strip_prefix(Path::new(&home))
    {
        return format!("~/{}", rest.display());
    }
    path.display().to_string()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("anypic-paths-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn timestamp_has_the_filename_shape() {
        let stamp = timestamp();
        assert!(is_timestamp(&stamp), "stamp was {stamp:?}");
        assert_eq!(stamp.as_bytes()[8], b'-');
        assert!(is_timestamp("20261227-195959"));
        assert!(!is_timestamp("20261227-19595"));
        assert!(!is_timestamp("20261227x195959"));
        assert!(!is_timestamp(""));
    }

    #[test]
    fn names_are_prefix_stamp_and_a_sequence_number() {
        assert_eq!(
            name_for("shot", "20261227-101500", 1),
            "shot-20261227-101500.png"
        );
        assert_eq!(
            name_for("shot", "20261227-101500", 2),
            "shot-20261227-101500-2.png"
        );
        assert_eq!(
            name_for("paste", "20261227-101500", 3),
            "paste-20261227-101500-3.png"
        );
    }

    #[test]
    fn write_unique_png_creates_the_directory_and_numbers_same_second_writes() {
        let dir = temp_dir("unique").join("nested").join("AnyPic");
        assert!(!dir.exists());
        let a = write_unique_png(&dir, "shot", "20261227-101500", b"first").unwrap();
        let b = write_unique_png(&dir, "shot", "20261227-101500", b"second").unwrap();
        let c = write_unique_png(&dir, "shot", "20261227-101500", b"first").unwrap();
        assert_eq!(a, dir.join("shot-20261227-101500.png"));
        assert_eq!(b, dir.join("shot-20261227-101500-2.png"));
        // Same bytes again still get a new name: a shot is never silently reused.
        assert_eq!(c, dir.join("shot-20261227-101500-3.png"));
        assert_eq!(fs::read(&a).unwrap(), b"first");
        assert_eq!(fs::read(&b).unwrap(), b"second");
        assert_eq!(fs::read(&c).unwrap(), b"first");

        // A different second starts again at the plain name, next to the earlier ones.
        let d = write_unique_png(&dir, "paste", "20261227-101501", b"x").unwrap();
        assert_eq!(d, dir.join("paste-20261227-101501.png"));
        let _ = fs::remove_dir_all(dir.parent().unwrap().parent().unwrap());
    }

    #[test]
    fn write_unique_png_never_overwrites_a_foreign_file() {
        let dir = temp_dir("foreign");
        fs::create_dir_all(&dir).unwrap();
        let existing = dir.join("shot-20261227-101500.png");
        fs::write(&existing, b"user file").unwrap();
        let written = write_unique_png(&dir, "shot", "20261227-101500", b"ours").unwrap();
        assert_eq!(written, dir.join("shot-20261227-101500-2.png"));
        assert_eq!(fs::read(&existing).unwrap(), b"user file");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn tilde_shortens_home_paths_only() {
        let home = std::env::var_os("HOME").map(PathBuf::from);
        let Some(home) = home else {
            return;
        };
        let inside = home
            .join("Pictures")
            .join("AnyPic")
            .join("shot-20261227-101500.png");
        assert_eq!(tilde(&inside), "~/Pictures/AnyPic/shot-20261227-101500.png");
        assert_eq!(
            tilde(Path::new("/definitely/not/home/x.png")),
            "/definitely/not/home/x.png"
        );
        // A sibling whose name merely starts with the home path is not inside it.
        let mut sibling = home.as_os_str().to_owned();
        sibling.push("-other");
        let sibling = PathBuf::from(sibling).join("a.png");
        assert_eq!(tilde(&sibling), sibling.display().to_string());
    }
}
