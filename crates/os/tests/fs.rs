// SPDX-License-Identifier: AGPL-3.0-only
// Copyright 2026 Ervins Strauhmanis

use std::{fs, io, path::PathBuf};

use tectrun_os::fs::{
    RenameError, ResolveError, create_exclusive, create_private_temp, identity, open_regular,
    read_regular, rename_noreplace, rename_replace, resolve_install_dir, write_exclusive,
};

struct Scratch(PathBuf);

impl Scratch {
    fn new() -> io::Result<Self> {
        create_private_temp(&std::env::temp_dir(), "tectrun-fs-test-").map(Self)
    }
}

impl Drop for Scratch {
    fn drop(&mut self) {
        let _ = fs::remove_dir_all(&self.0);
    }
}

#[test]
fn exclusive_create_never_truncates_an_existing_file() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let path = scratch.0.join("candidate");
    write_exclusive(&path, b"owned bytes", 0o644)?;
    assert!(
        matches!(create_exclusive(&path, 0o644), Err(error) if error.kind() == io::ErrorKind::AlreadyExists)
    );
    assert_eq!(read_regular(&path, 11)?, b"owned bytes");
    assert!(
        matches!(read_regular(&path, 10), Err(error) if error.kind() == io::ErrorKind::InvalidData)
    );
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        assert_eq!(fs::metadata(&path)?.permissions().mode() & 0o777, 0o644);
        assert_eq!(
            fs::metadata(&scratch.0)?.permissions().mode() & 0o777,
            0o700
        );
    }
    Ok(())
}

#[test]
fn no_replace_rename_distinguishes_collision_and_preserves_both_files() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let source_dir = scratch.0.join("source");
    let destination_dir = scratch.0.join("destination");
    fs::create_dir(&source_dir)?;
    fs::create_dir(&destination_dir)?;
    let source = source_dir.join("file");
    let destination = destination_dir.join("file");
    write_exclusive(&source, b"new", 0o644)?;
    let original_source = identity(&source)?;
    write_exclusive(&destination, b"old", 0o644)?;
    assert!(matches!(
        rename_noreplace(&source, &destination),
        Err(RenameError::DestinationExists)
    ));
    assert_eq!(read_regular(&source, 3)?, b"new");
    assert_eq!(read_regular(&destination, 3)?, b"old");
    fs::remove_file(&destination)?;
    assert!(rename_noreplace(&source, &destination).is_ok());
    assert_eq!(identity(&destination)?, original_source);
    assert!(!source.exists());
    write_exclusive(&source, b"last", 0o644)?;
    assert!(rename_replace(&source, &destination).is_ok());
    assert_eq!(read_regular(&destination, 4)?, b"last");
    Ok(())
}

#[test]
fn invalid_install_paths_never_create_anything() -> io::Result<()> {
    let scratch = Scratch::new()?;
    assert!(matches!(
        resolve_install_dir("relative".as_ref()),
        Err(ResolveError::NotAbsolute)
    ));
    assert!(matches!(
        resolve_install_dir(&scratch.0.join("bad\nname")),
        Err(ResolveError::LineBreak)
    ));
    let plain_file = scratch.0.join("file");
    write_exclusive(&plain_file, b"file", 0o644)?;
    assert!(matches!(
        resolve_install_dir(&plain_file),
        Err(ResolveError::NotDirectory)
    ));
    let future = scratch.0.join("absent").join("not-created");
    assert!(resolve_install_dir(&future).is_ok());
    assert!(!scratch.0.join("absent").exists());
    assert!(open_regular(&scratch.0).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn resolves_alias_after_a_missing_ancestor_without_creating_it() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new()?;
    let target = scratch.0.join("target");
    fs::create_dir(&target)?;
    let alias = scratch.0.join("alias");
    symlink("target", &alias)?;
    let future = scratch.0.join("missing/../alias/bin");
    let expected = fs::canonicalize(&target)?.join("bin");
    assert!(matches!(resolve_install_dir(&future), Ok(resolved) if resolved == expected));
    assert!(!scratch.0.join("missing").exists());
    assert!(!expected.exists());
    let payload = target.join("tool");
    write_exclusive(&payload, b"tool", 0o755)?;
    let link = scratch.0.join("linked-tool");
    symlink(&payload, &link)?;
    assert_ne!(identity(&link)?, identity(&payload)?);
    assert!(open_regular(&link).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn refuses_aliases_with_a_loop_or_line_break() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    let scratch = Scratch::new()?;
    let unacceptable = scratch.0.join("bad\npath");
    fs::create_dir(&unacceptable)?;
    let line_alias = scratch.0.join("newline-alias");
    symlink(&unacceptable, &line_alias)?;
    assert!(matches!(
        resolve_install_dir(&line_alias),
        Err(ResolveError::LineBreak)
    ));
    let loop_alias = scratch.0.join("loop");
    symlink("loop", &loop_alias)?;
    assert!(resolve_install_dir(&loop_alias).is_err());
    Ok(())
}

#[cfg(unix)]
#[test]
fn startup_resolver_preserves_links_and_accepts_a_missing_fish_leaf() -> io::Result<()> {
    use std::os::unix::fs::symlink;
    use tectrun_os::fs::resolve_startup_file;

    let scratch = Scratch::new()?;
    let target = scratch.0.join("profile");
    write_exclusive(&target, b"user input", 0o644)?;
    let alias = scratch.0.join(".profile");
    symlink("profile", &alias)?;
    assert!(matches!(resolve_startup_file(&alias), Ok(path) if path == target));
    let fish = scratch.0.join("config/fish/conf.d/tool.fish");
    assert!(matches!(resolve_startup_file(&fish), Ok(path) if path == fish));
    assert!(matches!(
        resolve_startup_file(&scratch.0),
        Err(ResolveError::InvalidComponent)
    ));
    assert!(fs::symlink_metadata(&alias)?.is_symlink());
    assert!(!scratch.0.join("config").exists());
    Ok(())
}

#[cfg(unix)]
#[test]
fn a_symlink_ancestor_for_a_private_stage_resolves_without_following_the_leaf() -> io::Result<()> {
    use std::os::unix::fs::symlink;

    let scratch = Scratch::new()?;
    let parent = scratch.0.join("real-parent");
    fs::create_dir(&parent)?;
    let alias = scratch.0.join("alias");
    symlink(&parent, &alias)?;
    let stage = create_private_temp(&alias, "stage-")?;
    assert_eq!(stage.parent(), Some(parent.as_path()));
    assert!(fs::symlink_metadata(&alias)?.is_symlink());
    Ok(())
}

#[cfg(windows)]
#[test]
fn long_local_paths_reach_the_win32_adapter() -> io::Result<()> {
    let scratch = Scratch::new()?;
    let relative = ["0123456789abcdef".repeat(4); 1]
        .into_iter()
        .cycle()
        .take(6)
        .collect::<PathBuf>();
    let dir = scratch.0.join(relative);
    tectrun_os::fs::create_dirs(&dir, 0o755)?;
    let source = dir.join("source");
    let destination = dir.join("destination");
    write_exclusive(&source, b"new", 0o644)?;
    assert!(rename_noreplace(&source, &destination).is_ok());
    assert_eq!(read_regular(&destination, 3)?, b"new");
    assert!(resolve_install_dir(&dir).is_ok());
    Ok(())
}
