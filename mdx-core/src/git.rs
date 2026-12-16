//! Git integration using gix

use anyhow::Result;
use std::path::{Path, PathBuf};

/// Repository context for a file
#[derive(Debug)]
pub struct RepoContext {
    pub repo: gix::Repository,
    pub workdir: PathBuf,
    pub rel_path: PathBuf,
}

/// Open repository containing the given path
#[cfg(feature = "git")]
pub fn open_repo_for_path(path: &Path) -> Result<Option<RepoContext>> {
    use gix::discover;

    // Get the absolute path of the file
    let abs_path = match path.canonicalize() {
        Ok(p) => p,
        Err(_) => return Ok(None),
    };

    // Try to discover and open repository (use parent directory for discovery)
    let discover_path = abs_path.parent().unwrap_or(&abs_path);
    let repo = match discover(discover_path) {
        Ok(r) => r,
        Err(_) => return Ok(None),
    };

    // Get working directory
    let workdir = match repo.workdir() {
        Some(wd) => wd.to_path_buf(),
        None => return Ok(None), // Bare repo
    };

    // Compute relative path from workdir to file
    let rel_path = match abs_path.strip_prefix(&workdir) {
        Ok(p) => p.to_path_buf(),
        Err(_) => return Ok(None),
    };

    // Check if file is gitignored
    if is_path_ignored(&repo, &rel_path) {
        return Ok(None);
    }

    Ok(Some(RepoContext {
        repo,
        workdir,
        rel_path,
    }))
}

/// Check if a path should be excluded from git diff display
///
/// Returns true if the file should be skipped.
/// For simplicity and reliability, we only show git diff for tracked files (in the index).
/// Untracked files are treated as if they were ignored for diff purposes.
#[cfg(feature = "git")]
fn is_path_ignored(repo: &gix::Repository, rel_path: &Path) -> bool {
    use bstr::ByteSlice;

    // Check if path is in index (tracked files are never ignored)
    if let Ok(index) = repo.index() {
        // Convert Path to BStr for gix API
        let path_str = rel_path.to_string_lossy();
        let path_bytes = path_str.as_bytes();
        if index.entry_by_path(path_bytes.as_bstr()).is_some() {
            // File is tracked in git index - show diff
            return false;
        }
    }

    // File is not tracked - don't show diff for untracked files
    // This is a simple, conservative approach that works reliably without
    // needing complex .gitignore pattern matching
    true
}

#[cfg(not(feature = "git"))]
pub fn open_repo_for_path(_path: &Path) -> Result<Option<RepoContext>> {
    Ok(None)
}

/// Read a bounded diff base from HEAD. None skips the diff, while an
/// empty base marks a newly tracked file as added.
#[cfg(feature = "git")]
pub fn read_head_file_text(repo: &gix::Repository, rel_path: &Path) -> Result<Option<String>> {
    use crate::diff::MAX_DIFF_BYTES;
    use bstr::ByteSlice;

    // Get HEAD reference
    let mut head = match repo.head() {
        Ok(h) => h,
        Err(_) => return Ok(None), // No HEAD (unborn)
    };

    // Try to peel to commit
    let commit = match head.peel_to_commit() {
        Ok(c) => c,
        Err(_) => return Ok(None), // Unborn HEAD or invalid
    };

    // Walk one component at a time. A directory in the worktree may have
    // been a file in HEAD, so don't let path lookup load it as a subtree.
    let Ok(mut id) = commit.tree_id() else {
        return Ok(None);
    };
    for component in rel_path.components() {
        let Ok(header) = id.header() else {
            return Ok(None);
        };
        if !header.kind().is_tree() {
            return Ok(Some(String::new())); // New path in the index
        }
        if header.size() > MAX_DIFF_BYTES as u64 {
            return Ok(None);
        }
        let Ok(tree) = repo.find_tree(id) else {
            return Ok(None);
        };
        id = match tree.lookup_entry_by_path(component.as_os_str()) {
            Ok(Some(entry)) => entry.id(),
            Ok(None) => return Ok(Some(String::new())),
            Err(_) => return Ok(None),
        };
    }

    // Check the uncompressed size before asking gix for the blob contents.
    let Ok(header) = id.header() else {
        return Ok(None);
    };
    if !header.kind().is_blob() || header.size() > MAX_DIFF_BYTES as u64 {
        return Ok(None);
    }
    let Ok(blob) = repo.find_blob(id) else {
        return Ok(None);
    };
    if blob.data.len() as u64 != header.size() {
        return Ok(None);
    }

    // Replacement characters can expand a lossy UTF-8 conversion.
    let text = blob.data.to_str_lossy();
    Ok((text.len() <= MAX_DIFF_BYTES).then(|| text.into_owned()))
}

#[cfg(not(feature = "git"))]
pub fn read_head_file_text(_repo: &gix::Repository, _rel_path: &Path) -> Result<Option<String>> {
    Ok(None)
}

/// Get base text from git HEAD using gix
#[cfg(feature = "git")]
pub fn get_base_text_gix(file_path: &Path) -> Result<Option<String>> {
    // Open repository
    let repo_ctx = match open_repo_for_path(file_path)? {
        Some(ctx) => ctx,
        None => return Ok(None),
    };

    // Read file from HEAD
    read_head_file_text(&repo_ctx.repo, &repo_ctx.rel_path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::diff::{diff_gutter_from_text, DiffMark, MAX_DIFF_BYTES};
    use gix::object::tree::EntryKind;

    #[test]
    fn diff_skips_oversized_head_but_keeps_normal_changes() -> Result<()> {
        let dir = tempfile::tempdir()?;
        let repo = gix::init(dir.path())?;
        let mut tree = gix::objs::Tree::empty();
        for (filename, oid) in [
            ("large.md", repo.write_blob(vec![b'x'; MAX_DIFF_BYTES + 1])?),
            ("lossy.md", repo.write_blob(vec![0xff; MAX_DIFF_BYTES / 2])?),
            ("small.md", repo.write_blob("old\n")?),
        ] {
            tree.entries.push(gix::objs::tree::Entry {
                mode: EntryKind::Blob.into(),
                filename: filename.into(),
                oid: oid.detach(),
            });
        }
        let id = repo.write_object(tree)?;
        let author = gix::actor::SignatureRef {
            name: "Test".into(),
            email: "test@example.com".into(),
            time: "1000000000 +0000",
        };
        repo.commit_as(author, author, "HEAD", "base", id, None::<gix::ObjectId>)?;
        repo.index_from_tree(&id)?.write(Default::default())?;

        let large_path = dir.path().join("large.md");
        let small_path = dir.path().join("small.md");
        let current = "new\n";
        std::fs::write(&large_path, current)?;
        std::fs::write(&small_path, current)?;

        let base = get_base_text_gix(&small_path)?.expect("tracked base");
        assert_eq!(base, "old\n");
        assert_eq!(
            diff_gutter_from_text(&base, current).get(0),
            DiffMark::Modified
        );
        let mut ctx = open_repo_for_path(&large_path)?.expect("tracked large base");
        // gix returns buffers for loaded objects to this repository's free list.
        ctx.repo.set_freelist(Some(Vec::new()));
        assert!(read_head_file_text(&ctx.repo, &ctx.rel_path)?.is_none());
        assert_eq!(
            read_head_file_text(&ctx.repo, Path::new("large.md/new.md"))?,
            Some(String::new())
        );
        let buffers = ctx.repo.set_freelist(None).unwrap();
        assert!(buffers.iter().all(|buf| buf.capacity() <= MAX_DIFF_BYTES));
        assert!(read_head_file_text(&repo, Path::new("lossy.md"))?.is_none());
        Ok(())
    }
}
