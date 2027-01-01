//! Queue bookkeeping that has nothing to do with the UI: which files can be added, how folders
//! expand, de-duplication, the per-batch cap, and export file naming without clobbering.

use std::collections::HashSet;
use std::fs;
use std::io::{self, Write};
use std::path::{Path, PathBuf};

/// Most images one batch may hold.
pub const MAX_BATCH: usize = 500;
/// Suffix added to exported file names.
pub const SUFFIX: &str = "-anypic";
/// Extensions AnyPic accepts as input (JPEG / PNG). Content is sniffed again when compressing.
pub const SUPPORTED_EXTENSIONS: &[&str] = &["jpg", "jpeg", "png"];

/// True when the path has a `.jpg` / `.jpeg` / `.png` extension (case-insensitive).
pub fn is_supported_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .map(|e| e.to_ascii_lowercase())
        .is_some_and(|e| SUPPORTED_EXTENSIONS.contains(&e.as_str()))
}

/// What happened when paths (files and/or folders) were added to the queue.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct AddReport {
    /// Files to append to the queue, in the order they were discovered.
    pub added: Vec<PathBuf>,
    /// Files ignored because they are not JPEG / PNG (or could not be read).
    pub skipped_unsupported: usize,
    /// Files already in the queue (or repeated in this batch).
    pub skipped_duplicates: usize,
    /// Supported files that did not fit under `limit`.
    pub skipped_over_limit: usize,
}

/// Expands `inputs` into candidate files, de-duplicates against `existing` and within the batch,
/// and keeps at most `limit` items in total. Folders are walked recursively (symlinks skipped).
pub fn collect_paths(inputs: &[PathBuf], existing: &[PathBuf], limit: usize) -> AddReport {
    let mut report = AddReport::default();
    let mut seen: HashSet<PathBuf> = existing.iter().map(|p| normalize(p)).collect();
    let mut candidates: Vec<PathBuf> = Vec::new();

    for input in inputs {
        match fs::metadata(input) {
            Ok(meta) if meta.is_dir() => {
                let mut files = Vec::new();
                walk_dir(input, &mut files, &mut report);
                files.sort();
                candidates.extend(files);
            }
            Ok(meta) if meta.is_file() => {
                if is_supported_file(input) {
                    candidates.push(input.clone());
                } else {
                    report.skipped_unsupported += 1;
                }
            }
            _ => report.skipped_unsupported += 1,
        }
    }

    for path in candidates {
        if !seen.insert(normalize(&path)) {
            report.skipped_duplicates += 1;
        } else if existing.len() + report.added.len() >= limit {
            report.skipped_over_limit += 1;
        } else {
            report.added.push(path);
        }
    }
    report
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>, report: &mut AddReport) {
    let Ok(entries) = fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let Ok(kind) = entry.file_type() else {
            continue;
        };
        if kind.is_dir() {
            walk_dir(&path, out, report);
        } else if kind.is_file() {
            if is_supported_file(&path) {
                out.push(path);
            } else {
                report.skipped_unsupported += 1;
            }
        }
        // Symlinks are ignored: `DirEntry::file_type` does not follow them, which avoids loops.
    }
}

/// Canonical path when possible, so `./a/../b.jpg` and `/abs/b.jpg` count as the same file.
fn normalize(path: &Path) -> PathBuf {
    fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

/// Export name next to nothing: `photo.jpg` -> `photo-anypic.jpg` (extension follows the codec).
pub fn output_file_name(input: &Path, extension: &str) -> String {
    let stem = input
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .unwrap_or("image");
    format!("{stem}{SUFFIX}.{extension}")
}

/// Writes `bytes` to `dir / file_name` without clobbering an unrelated file.
///
/// - No file there: created.
/// - Same bytes already there (re-exporting the same result): reused, returns that path.
/// - Different file there: tries `-anypic-2.ext`, `-anypic-3.ext`, …
pub fn write_unique(dir: &Path, file_name: &str, bytes: &[u8]) -> io::Result<PathBuf> {
    write_unique_with(dir, file_name, bytes, |file, bytes| file.write_all(bytes))
}

/// The writer is passed in so tests can fail a partial write without filling a real disk.
fn write_unique_with(
    dir: &Path,
    file_name: &str,
    bytes: &[u8],
    mut write: impl FnMut(&mut fs::File, &[u8]) -> io::Result<()>,
) -> io::Result<PathBuf> {
    let (stem, extension) = match file_name.rsplit_once('.') {
        Some((stem, ext)) => (stem, ext),
        None => (file_name, ""),
    };
    for n in 1..=9999u32 {
        let name = if n == 1 {
            file_name.to_owned()
        } else if extension.is_empty() {
            format!("{stem}-{n}")
        } else {
            format!("{stem}-{n}.{extension}")
        };
        let path = dir.join(name);
        match fs::OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
        {
            Ok(mut file) => {
                if let Err(error) = write(&mut file, bytes) {
                    // Only this create_new branch owns the file. Never remove an existing or
                    // reused output, and close our handle before removing it (also on Windows).
                    drop(file);
                    if let Err(cleanup) = fs::remove_file(&path) {
                        return Err(io::Error::new(
                            error.kind(),
                            format!(
                                "写入失败：{error}；清理未完成的文件 {} 失败：{cleanup}",
                                path.display()
                            ),
                        ));
                    }
                    return Err(error);
                }
                return Ok(path);
            }
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => {
                if fs::read(&path).is_ok_and(|existing| existing == bytes) {
                    return Ok(path);
                }
            }
            Err(e) => return Err(e),
        }
    }
    Err(io::Error::new(
        io::ErrorKind::AlreadyExists,
        "too many files with the same name",
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(tag: &str) -> PathBuf {
        let dir =
            std::env::temp_dir().join(format!("anypic-queue-test-{tag}-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn supported_extensions() {
        for name in [
            "a.jpg", "a.JPG", "a.jpeg", "a.JPEG", "a.png", "a.PNG", "a.JpEg",
        ] {
            assert!(is_supported_file(Path::new(name)), "{name}");
        }
        for name in [
            "a.webp", "a.gif", "a.heic", "a.bmp", "a.tiff", "a.txt", "noext", "jpg",
        ] {
            assert!(!is_supported_file(Path::new(name)), "{name}");
        }
    }

    #[test]
    fn collect_expands_folders_dedupes_and_counts_skips() {
        let dir = temp_dir("collect");
        fs::write(dir.join("a.jpg"), b"x").unwrap();
        fs::write(dir.join("b.PNG"), b"x").unwrap();
        fs::write(dir.join("c.gif"), b"x").unwrap();
        fs::create_dir_all(dir.join("sub/deeper")).unwrap();
        fs::write(dir.join("sub/d.jpeg"), b"x").unwrap();
        fs::write(dir.join("sub/e.txt"), b"x").unwrap();
        fs::write(dir.join("sub/deeper/f.png"), b"x").unwrap();

        let first = collect_paths(std::slice::from_ref(&dir), &[], MAX_BATCH);
        let names: Vec<PathBuf> = first
            .added
            .iter()
            .map(|p| p.strip_prefix(&dir).unwrap().to_path_buf())
            .collect();
        assert_eq!(
            names,
            [
                PathBuf::from("a.jpg"),
                PathBuf::from("b.PNG"),
                PathBuf::from("sub").join("d.jpeg"),
                PathBuf::from("sub").join("deeper").join("f.png"),
            ]
        );
        assert_eq!(first.skipped_unsupported, 2);
        assert_eq!(first.skipped_duplicates, 0);
        assert_eq!(first.skipped_over_limit, 0);

        // Same folder again, plus one explicit file and one explicit unsupported file.
        let again = collect_paths(
            &[dir.clone(), dir.join("a.jpg"), dir.join("c.gif")],
            &first.added,
            MAX_BATCH,
        );
        assert!(again.added.is_empty());
        assert_eq!(again.skipped_duplicates, 5); // 4 from the folder + explicit a.jpg
        assert_eq!(again.skipped_unsupported, 2 + 1); // c.gif + sub/e.txt from the folder, explicit c.gif

        // A nonexistent path is reported, not added.
        let missing = collect_paths(&[dir.join("nope.jpg")], &[], MAX_BATCH);
        assert!(missing.added.is_empty());
        assert_eq!(missing.skipped_unsupported, 1);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_dedupes_same_file_given_twice_in_one_batch() {
        let dir = temp_dir("twice");
        fs::write(dir.join("one.jpg"), b"x").unwrap();
        let report = collect_paths(
            &[dir.join("one.jpg"), dir.join(".").join("one.jpg")],
            &[],
            MAX_BATCH,
        );
        assert_eq!(report.added.len(), 1);
        assert_eq!(report.skipped_duplicates, 1);
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn collect_caps_at_limit_and_reports_overflow() {
        let dir = temp_dir("cap");
        for i in 0..5 {
            fs::write(dir.join(format!("{i}.png")), b"x").unwrap();
        }
        let report = collect_paths(std::slice::from_ref(&dir), &[], 3);
        assert_eq!(report.added.len(), 3);
        assert_eq!(report.skipped_over_limit, 2);

        // The queue already holds 2 items: only 1 more fits under a limit of 3.
        let existing = report.added[..2].to_vec();
        let second = collect_paths(std::slice::from_ref(&dir), &existing, 3);
        assert_eq!(second.added.len(), 1);
        assert_eq!(second.added[0], dir.join("2.png"));
        assert_eq!(second.skipped_duplicates, 2);
        assert_eq!(second.skipped_over_limit, 2);

        // Full queue: nothing more is added.
        let mut queued = existing;
        queued.extend(second.added.clone());
        assert_eq!(queued.len(), 3);
        let third = collect_paths(std::slice::from_ref(&dir), &queued, 3);
        assert!(third.added.is_empty());
        assert_eq!(third.skipped_duplicates, 3);
        assert_eq!(third.skipped_over_limit, 2);

        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn output_names_use_suffix_and_output_extension() {
        assert_eq!(
            output_file_name(Path::new("/a/b/photo.JPG"), "jpg"),
            "photo-anypic.jpg"
        );
        assert_eq!(
            output_file_name(Path::new("my.photo.png"), "png"),
            "my.photo-anypic.png"
        );
        assert_eq!(
            output_file_name(Path::new("/x/旅行 2026.jpeg"), "png"),
            "旅行 2026-anypic.png"
        );
        assert_eq!(output_file_name(Path::new("/"), "jpg"), "image-anypic.jpg");
    }

    #[test]
    fn a_partial_export_is_removed_without_touching_an_existing_file() {
        let dir = temp_dir("partial-write");
        let existing = dir.join("photo-anypic.jpg");
        fs::write(&existing, b"user file").unwrap();
        let error = write_unique_with(&dir, "photo-anypic.jpg", b"our output", |file, bytes| {
            file.write_all(&bytes[..3])?;
            Err(io::Error::new(
                io::ErrorKind::WriteZero,
                "injected write failure",
            ))
        })
        .unwrap_err();
        assert_eq!(error.kind(), io::ErrorKind::WriteZero);
        assert_eq!(error.to_string(), "injected write failure");
        assert_eq!(fs::read(&existing).unwrap(), b"user file");
        assert!(!dir.join("photo-anypic-2.jpg").exists());
        // A retry claims the same free name, rather than leaving a broken output behind.
        let retry = write_unique(&dir, "photo-anypic.jpg", b"our output").unwrap();
        assert_eq!(retry, dir.join("photo-anypic-2.jpg"));
        assert_eq!(fs::read(retry).unwrap(), b"our output");
        let _ = fs::remove_dir_all(&dir);
    }

    #[test]
    fn write_unique_avoids_clobbering_but_reuses_identical_output() {
        let dir = temp_dir("write");
        let p1 = write_unique(&dir, "photo-anypic.jpg", b"first").unwrap();
        assert_eq!(p1, dir.join("photo-anypic.jpg"));

        // Same bytes again (re-export) reuses the file instead of piling up -2, -3.
        let p2 = write_unique(&dir, "photo-anypic.jpg", b"first").unwrap();
        assert_eq!(p2, p1);

        // Different bytes must not overwrite the earlier export.
        let p3 = write_unique(&dir, "photo-anypic.jpg", b"second").unwrap();
        assert_eq!(p3, dir.join("photo-anypic-2.jpg"));
        assert_eq!(fs::read(dir.join("photo-anypic.jpg")).unwrap(), b"first");
        assert_eq!(fs::read(&p3).unwrap(), b"second");

        let p4 = write_unique(&dir, "photo-anypic.jpg", b"third").unwrap();
        assert_eq!(p4, dir.join("photo-anypic-3.jpg"));

        // A file that already existed before AnyPic ran is also left alone.
        fs::write(dir.join("other-anypic.png"), b"user file").unwrap();
        let p5 = write_unique(&dir, "other-anypic.png", b"ours").unwrap();
        assert_eq!(p5, dir.join("other-anypic-2.png"));
        assert_eq!(
            fs::read(dir.join("other-anypic.png")).unwrap(),
            b"user file"
        );

        let _ = fs::remove_dir_all(&dir);
    }
}
