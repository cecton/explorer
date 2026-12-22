//! Explorer's per-repository directory on the build disk: where the session keeps what is as
//! big and as disposable as a build (nix's scratch directories, the devshell's GC roots). It
//! follows the cargo target directory, so it lands on the disk the user put builds on and goes
//! with `cargo clean`.
//!
//! The daemon picks it before the devshell loads, since the devshell's profile lives in it, and
//! cargo usually comes from the devshell, so the choice is a guess rather than cargo's answer:
//! the target-directory variables of the launch's environment, then `build.target-dir` in the
//! cargo configs of the root, of the directories above it and of `$CARGO_HOME`. A variable a
//! devshell's `shellHook` exports does not move it, nor does an outer workspace. The app runs
//! inside the devshell and asks cargo itself once at startup ([`cargo_target_dir`]), so where
//! the two disagree only Explorer's directory is off, never the builds.

pub const LOCAL: &str = "target/explorer";

/// Cargo reads them in this order, before the config's `build.target-dir`.
pub const TARGET_DIR_VARS: [&str; 2] = ["CARGO_TARGET_DIR", "CARGO_BUILD_TARGET_DIR"];

/// The target directory an environment variable redirects builds to, resolved against the
/// root as cargo resolves it against the current directory, which is the root for a session.
/// Its variables are read from `get`, so a test need not set any.
fn env_target_dir_in(
    root: &camino::Utf8Path,
    get: impl Fn(&str) -> Option<String>,
) -> Option<camino::Utf8PathBuf> {
    TARGET_DIR_VARS.iter().find_map(|var| {
        let value = get(var).filter(|value| !value.is_empty())?;
        Some(root.join(value))
    })
}

/// Cargo's `build.target-dir` as the configs of the root's ancestors and `$CARGO_HOME` give it,
/// without asking cargo, which the daemon cannot do before the devshell loads. Membership in an
/// outer workspace is not guessed.
pub fn config_target_dir(root: &camino::Utf8Path) -> Option<camino::Utf8PathBuf> {
    config_target_dir_in(root, |var| std::env::var(var).ok())
}

/// [`config_target_dir`] with `CARGO_HOME` and `HOME` read from `get`, so a test need not set
/// any.
pub(crate) fn config_target_dir_in(
    root: &camino::Utf8Path,
    get: impl Fn(&str) -> Option<String>,
) -> Option<camino::Utf8PathBuf> {
    let home = get("CARGO_HOME")
        .filter(|value| !value.is_empty())
        .map(|value| root.join(value))
        .or_else(|| {
            get("HOME")
                .filter(|value| !value.is_empty())
                .map(|home| camino::Utf8PathBuf::from(home).join(".cargo"))
        });
    let dirs = root.ancestors().map(|dir| dir.join(".cargo"));
    let mut seen = std::collections::HashSet::new();
    dirs.chain(home)
        .filter(|dir| seen.insert(dir.clone()))
        .find_map(|dir| dir_target_dir(&dir))
}

fn dir_target_dir(dir: &camino::Utf8Path) -> Option<camino::Utf8PathBuf> {
    // Cargo reads only the legacy file when both exist, so it alone decides.
    let legacy = dir.join("config");
    let path = if legacy.is_file() {
        legacy
    } else {
        dir.join("config.toml")
    };
    let value = std::fs::read_to_string(path)
        .ok()?
        .parse::<toml::Value>()
        .ok()?;
    let target = value.get("build")?.get("target-dir")?.as_str()?;
    Some(dir.parent().unwrap_or(dir).join(target))
}

/// Blocking: runs cargo, so never on the UI thread. `None` when cargo gives no answer, such as
/// without a `Cargo.toml` at or above `root`.
pub fn cargo_target_dir(root: &camino::Utf8Path) -> Option<camino::Utf8PathBuf> {
    let output = std::process::Command::new("cargo")
        .args([
            "metadata",
            "--format-version",
            "1",
            "--no-deps",
            "--offline",
        ])
        .current_dir(root)
        .stdin(std::process::Stdio::null())
        .stderr(std::process::Stdio::null())
        .output()
        .ok()?;
    if !output.status.success() {
        return None;
    }
    let metadata: serde_json::Value = serde_json::from_slice(&output.stdout).ok()?;
    metadata
        .get("target_directory")?
        .as_str()
        .map(camino::Utf8PathBuf::from)
}

/// Why `<root>/target/explorer` may not be used, if it may not: unignored, it would show in a
/// commit turn's `git status` and a `git add -A` would take it.
pub fn local_unusable(root: &camino::Utf8Path) -> Option<String> {
    if !std::fs::symlink_metadata(root.join("target")).is_ok_and(|meta| meta.is_dir()) {
        return Some("target/ is not a real directory".to_string());
    }
    // A link here would put the directory, and its deletion, outside the repository.
    if std::fs::symlink_metadata(root.join(LOCAL)).is_ok_and(|meta| !meta.is_dir()) {
        return Some(format!("{LOCAL} is not a directory"));
    }
    unignored(root, LOCAL)
}

fn unignored(root: &camino::Utf8Path, relative: &str) -> Option<String> {
    match crate::git::is_ignored(root, &format!("{relative}/")) {
        Ok(true) => None,
        Ok(false) => Some(format!("git does not ignore {relative}/")),
        Err(error) => Some(format!("{relative}/ may not be ignored: {error}")),
    }
}

/// Explorer's directory for `root`, made if it is missing, or why there is none.
///
/// - A redirected target directory (environment first, then the cargo configs) is often
///   shared by every project, so the directory is `<target>/explorer/<root hash>`, the hash the
///   session daemon names the root by.
/// - Otherwise `<root>/target/explorer`, where `target/` is a real directory, or is missing in a
///   Rust repository (a `Cargo.toml`), since cargo makes it at the first build anyway.
pub fn for_root(root: &camino::Utf8Path) -> Result<camino::Utf8PathBuf, String> {
    for_root_in(root, |var| std::env::var(var).ok())
}

/// [`for_root`] with its variables read from `get`, so a test need not set any.
fn for_root_in(
    root: &camino::Utf8Path,
    get: impl Fn(&str) -> Option<String>,
) -> Result<camino::Utf8PathBuf, String> {
    let dir = match env_target_dir_in(root, &get).or_else(|| config_target_dir_in(root, &get)) {
        Some(target) => redirected(root, &target)?,
        None => local(root)?,
    };
    std::fs::create_dir_all(&dir).map_err(|error| format!("cannot make {dir}: {error}"))?;
    Ok(dir)
}

fn redirected(
    root: &camino::Utf8Path,
    target: &camino::Utf8Path,
) -> Result<camino::Utf8PathBuf, String> {
    let hash = crate::util::fs::repo_hash(root)
        .ok_or_else(|| format!("cannot read the repository root {root}"))?;
    let dir = target.join("explorer").join(hash);
    // A target directory inside the repository is the repository's to ignore, like `target/`.
    let inside = lexical(&dir);
    if let Ok(relative) = inside.strip_prefix(lexical(root))
        && let Some(reason) = unignored(root, relative.as_str())
    {
        return Err(reason);
    }
    Ok(dir)
}

/// `path` with its `.` and `..` components resolved as text, since `<root>/../shared` starts
/// with the root without lying inside it.
fn lexical(path: &camino::Utf8Path) -> camino::Utf8PathBuf {
    let mut out = camino::Utf8PathBuf::new();
    for component in path.components() {
        match component {
            camino::Utf8Component::CurDir => {}
            camino::Utf8Component::ParentDir => {
                out.pop();
            }
            component => out.push(component.as_str()),
        }
    }
    out
}

fn local(root: &camino::Utf8Path) -> Result<camino::Utf8PathBuf, String> {
    let missing = std::fs::symlink_metadata(root.join("target")).is_err();
    let reason = if missing && root.join("Cargo.toml").is_file() {
        unignored(root, LOCAL)
    } else {
        local_unusable(root)
    };
    match reason {
        None => Ok(root.join(LOCAL)),
        Some(reason) => Err(reason),
    }
}

pub fn tmp(dir: &camino::Utf8Path) -> camino::Utf8PathBuf {
    dir.join("tmp")
}

/// Empties [`tmp`] when a session starts: nothing else deletes the scratch directories nix
/// leaves there. The old directory is renamed out of the way first, so the session starts at
/// once on an empty one, and is deleted in the background with the leftovers of earlier starts.
pub fn renew_tmp(dir: &camino::Utf8Path) -> std::io::Result<camino::Utf8PathBuf> {
    const STALE: &str = ".tmp-stale-";
    let tmp = tmp(dir);
    let stale = dir.join(format!("{STALE}{}", std::process::id()));
    match std::fs::rename(&tmp, &stale) {
        Ok(()) => {}
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => {}
        Err(error) => return Err(error),
    }
    std::fs::create_dir_all(&tmp)?;
    let leftovers: Vec<camino::Utf8PathBuf> = std::fs::read_dir(dir)?
        .filter_map(Result::ok)
        .filter(|entry| entry.file_name().to_string_lossy().starts_with(STALE))
        .filter_map(|entry| camino::Utf8PathBuf::from_path_buf(entry.path()).ok())
        .collect();
    if !leftovers.is_empty() {
        std::thread::spawn(move || {
            for path in leftovers {
                let _ = std::fs::remove_dir_all(path);
            }
        });
    }
    Ok(tmp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn repo() -> (tempfile::TempDir, camino::Utf8PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        let root = camino::Utf8PathBuf::from_path_buf(dir.path().canonicalize().unwrap()).unwrap();
        crate::util::test_support::init_repo(&root);
        (dir, root)
    }

    #[test]
    fn a_local_target_qualifies_only_when_git_ignores_it() {
        let (_dir, root) = repo();
        assert_eq!(
            local(&root),
            Err("target/ is not a real directory".to_string())
        );
        std::fs::create_dir(root.join("target")).unwrap();
        assert_eq!(
            local(&root),
            Err("git does not ignore target/explorer/".to_string())
        );
        std::fs::write(root.join(".gitignore"), "/target\n").unwrap();
        assert_eq!(local(&root), Ok(root.join(LOCAL)));
    }

    #[test]
    fn a_rust_repository_without_target_gets_one() {
        let (_dir, root) = repo();
        std::fs::write(root.join(".gitignore"), "/target\n").unwrap();
        assert!(local(&root).is_err(), "no Cargo.toml, nothing is made");
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(local(&root), Ok(root.join(LOCAL)));
        std::fs::remove_file(root.join(".gitignore")).unwrap();
        assert_eq!(
            local(&root),
            Err("git does not ignore target/explorer/".to_string())
        );
    }

    #[test]
    fn for_root_makes_the_local_directory_only_when_it_qualifies() {
        let (_dir, root) = repo();
        let no_env = |_: &str| None;
        std::fs::write(root.join(".gitignore"), "/target\n").unwrap();
        assert!(for_root_in(&root, no_env).is_err(), "no Cargo.toml");
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(for_root_in(&root, no_env), Ok(root.join(LOCAL)));
        assert!(root.join(LOCAL).is_dir());
    }

    #[test]
    fn a_linked_target_does_not_qualify() {
        let (_dir, root) = repo();
        let elsewhere = tempfile::tempdir().unwrap();
        std::os::unix::fs::symlink(elsewhere.path(), root.join("target")).unwrap();
        std::fs::write(root.join(".gitignore"), "/target\n").unwrap();
        std::fs::write(root.join("Cargo.toml"), "").unwrap();
        assert_eq!(
            local(&root),
            Err("target/ is not a real directory".to_string())
        );
    }

    #[test]
    fn a_redirected_target_holds_one_directory_per_repository() {
        let (_dir, root) = repo();
        let shared = tempfile::tempdir().unwrap();
        let shared = camino::Utf8Path::from_path(shared.path()).unwrap();
        let hash = crate::util::fs::repo_hash(&root).unwrap();
        assert_eq!(
            redirected(&root, shared),
            Ok(shared.join("explorer").join(&hash))
        );
        // Inside the repository, git has to ignore it.
        let inside = root.join("build");
        assert!(redirected(&root, &inside).is_err());
        std::fs::write(root.join(".gitignore"), "/build\n").unwrap();
        assert_eq!(
            redirected(&root, &inside),
            Ok(inside.join("explorer").join(hash))
        );
    }

    #[test]
    fn a_redirected_target_outside_the_repository_needs_no_ignore() {
        let (_dir, root) = repo();
        // `..` is cargo's own spelling of a shared target directory: it starts with the root
        // without being inside it.
        let shared = root.join("../shared-target");
        assert_eq!(
            redirected(&root, &shared),
            Ok(shared
                .join("explorer")
                .join(crate::util::fs::repo_hash(&root).unwrap()))
        );
    }

    #[test]
    fn the_environment_redirects_builds_in_cargo_s_order() {
        fn vars(pairs: &'static [(&'static str, &'static str)]) -> impl Fn(&str) -> Option<String> {
            move |var| {
                pairs
                    .iter()
                    .find(|(name, _)| *name == var)
                    .map(|(_, value)| value.to_string())
            }
        }
        let root = camino::Utf8Path::new("/repo");
        assert_eq!(env_target_dir_in(root, vars(&[])), None);
        assert_eq!(
            env_target_dir_in(root, vars(&[("CARGO_BUILD_TARGET_DIR", "out")])),
            Some(camino::Utf8PathBuf::from("/repo/out"))
        );
        assert_eq!(
            env_target_dir_in(
                root,
                vars(&[("CARGO_TARGET_DIR", "a"), ("CARGO_BUILD_TARGET_DIR", "b")])
            ),
            Some(camino::Utf8PathBuf::from("/repo/a"))
        );
        // An empty value is no redirection, and an absolute one is kept as it is.
        assert_eq!(
            env_target_dir_in(
                root,
                vars(&[("CARGO_TARGET_DIR", ""), ("CARGO_BUILD_TARGET_DIR", "b")])
            ),
            Some(camino::Utf8PathBuf::from("/repo/b"))
        );
        assert_eq!(
            env_target_dir_in(root, vars(&[("CARGO_TARGET_DIR", "/shared")])),
            Some(camino::Utf8PathBuf::from("/shared"))
        );
    }

    #[test]
    fn for_root_takes_the_environment_then_the_config_then_the_local_target() {
        let (_dir, root) = repo();
        let config_shared = tempfile::tempdir().unwrap();
        let config_shared = camino::Utf8Path::from_path(config_shared.path()).unwrap();
        let env_shared = tempfile::tempdir().unwrap();
        let env_shared = camino::Utf8Path::from_path(env_shared.path()).unwrap();
        let hash = crate::util::fs::repo_hash(&root).unwrap();
        let no_env = |_: &str| None;
        let env = |var: &str| (var == "CARGO_TARGET_DIR").then(|| env_shared.to_string());
        // Neither: the local directory, which needs a target/ that git ignores.
        assert_eq!(
            for_root_in(&root, no_env),
            Err("target/ is not a real directory".to_string())
        );
        std::fs::create_dir(root.join(".cargo")).unwrap();
        std::fs::write(
            root.join(".cargo/config.toml"),
            format!("[build]\ntarget-dir = \"{config_shared}\"\n"),
        )
        .unwrap();
        assert_eq!(
            for_root_in(&root, no_env),
            Ok(config_shared.join("explorer").join(&hash))
        );
        assert!(config_shared.join("explorer").join(&hash).is_dir());
        // The environment wins over the config, as it does for cargo.
        assert_eq!(
            for_root_in(&root, env),
            Ok(env_shared.join("explorer").join(&hash))
        );
        assert!(env_shared.join("explorer").join(&hash).is_dir());
    }

    #[test]
    fn the_cargo_config_target_dir_is_relative_to_the_root() {
        let (_dir, root) = repo();
        let config_target_dir = |root: &camino::Utf8Path| config_target_dir_in(root, |_| None);
        assert_eq!(config_target_dir(&root), None);
        std::fs::create_dir(root.join(".cargo")).unwrap();
        std::fs::write(root.join(".cargo/config.toml"), "[build]\njobs = 2\n").unwrap();
        assert_eq!(config_target_dir(&root), None);
        std::fs::write(
            root.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"out\"\n",
        )
        .unwrap();
        assert_eq!(config_target_dir(&root), Some(root.join("out")));
        std::fs::write(
            root.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"/elsewhere\"\n",
        )
        .unwrap();
        assert_eq!(
            config_target_dir(&root),
            Some(camino::Utf8PathBuf::from("/elsewhere"))
        );
        // Cargo reads only the legacy file when both exist, so it alone decides.
        std::fs::write(root.join(".cargo/config"), "[build]\njobs = 2\n").unwrap();
        assert_eq!(config_target_dir(&root), None);
        std::fs::write(
            root.join(".cargo/config"),
            "[build]\ntarget-dir = \"legacy\"\n",
        )
        .unwrap();
        assert_eq!(config_target_dir(&root), Some(root.join("legacy")));
        std::fs::remove_file(root.join(".cargo/config")).unwrap();
        assert_eq!(
            config_target_dir(&root),
            Some(camino::Utf8PathBuf::from("/elsewhere"))
        );
    }

    #[test]
    fn a_parent_config_redirects_builds_unless_a_nearer_one_does() {
        let (_dir, parent) = repo();
        let root = parent.join("repo");
        std::fs::create_dir_all(parent.join(".cargo")).unwrap();
        std::fs::create_dir_all(root.join(".cargo")).unwrap();
        std::fs::write(
            parent.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"shared\"\n",
        )
        .unwrap();
        // Relative to the directory that holds the parent's `.cargo/`, not to the root.
        assert_eq!(
            config_target_dir_in(&root, |_| None),
            Some(parent.join("shared"))
        );
        std::fs::write(root.join(".cargo/config.toml"), "[build]\njobs = 2\n").unwrap();
        assert_eq!(
            config_target_dir_in(&root, |_| None),
            Some(parent.join("shared"))
        );
        std::fs::write(
            root.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"near\"\n",
        )
        .unwrap();
        assert_eq!(
            config_target_dir_in(&root, |_| None),
            Some(root.join("near"))
        );
    }

    #[test]
    fn the_cargo_home_config_comes_after_the_repository_s() {
        let (_dir, root) = repo();
        let home = tempfile::tempdir().unwrap();
        let home = camino::Utf8PathBuf::from_path_buf(home.path().canonicalize().unwrap()).unwrap();
        std::fs::create_dir_all(home.join(".cargo")).unwrap();
        std::fs::write(
            home.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"/home-wide\"\n",
        )
        .unwrap();
        let home_var = home.to_string();
        let via_home = |var: &str| (var == "HOME").then(|| home_var.clone());
        assert_eq!(
            config_target_dir_in(&root, via_home),
            Some(camino::Utf8PathBuf::from("/home-wide"))
        );
        // `CARGO_HOME` names the directory itself, and wins over `HOME`.
        let cargo_home = home.join("elsewhere");
        std::fs::create_dir_all(&cargo_home).unwrap();
        std::fs::write(
            cargo_home.join("config.toml"),
            "[build]\ntarget-dir = \"out\"\n",
        )
        .unwrap();
        let cargo_home_var = cargo_home.to_string();
        let via_cargo_home = |var: &str| match var {
            "CARGO_HOME" => Some(cargo_home_var.clone()),
            "HOME" => Some(home_var.clone()),
            _ => None,
        };
        assert_eq!(
            config_target_dir_in(&root, via_cargo_home),
            Some(home.join("out"))
        );
        std::fs::create_dir(root.join(".cargo")).unwrap();
        std::fs::write(
            root.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"local\"\n",
        )
        .unwrap();
        assert_eq!(
            config_target_dir_in(&root, via_home),
            Some(root.join("local"))
        );
    }

    #[test]
    fn cargo_names_the_target_directory_a_parent_config_sets() {
        if cargo_target_dir(camino::Utf8Path::new(env!("CARGO_MANIFEST_DIR"))).is_none() {
            eprintln!("skipped: cargo cannot run here");
            return;
        }
        if TARGET_DIR_VARS
            .iter()
            .any(|var| std::env::var_os(var).is_some())
        {
            eprintln!("skipped: the environment redirects builds");
            return;
        }
        let (_dir, parent) = repo();
        let root = parent.join("repo");
        std::fs::create_dir_all(root.join("src")).unwrap();
        std::fs::write(
            root.join("Cargo.toml"),
            "[package]\nname = \"probe\"\nversion = \"0.0.0\"\nedition = \"2021\"\n",
        )
        .unwrap();
        std::fs::write(root.join("src/lib.rs"), "").unwrap();
        assert_eq!(cargo_target_dir(&root), Some(root.join("target")));
        std::fs::create_dir_all(parent.join(".cargo")).unwrap();
        std::fs::write(
            parent.join(".cargo/config.toml"),
            "[build]\ntarget-dir = \"shared\"\n",
        )
        .unwrap();
        assert_eq!(cargo_target_dir(&root), Some(parent.join("shared")));
        assert_eq!(cargo_target_dir(&parent), None, "no Cargo.toml");
    }

    #[test]
    fn renewing_tmp_empties_it_and_keeps_nothing_stale() {
        let dir = tempfile::tempdir().unwrap();
        let dir = camino::Utf8Path::from_path(dir.path()).unwrap();
        let tmp = renew_tmp(dir).unwrap();
        std::fs::write(tmp.join("left"), "").unwrap();
        assert_eq!(renew_tmp(dir).unwrap(), tmp);
        assert!(!tmp.join("left").exists());
        for _ in 0..500 {
            let names: Vec<String> = std::fs::read_dir(dir)
                .unwrap()
                .map(|entry| entry.unwrap().file_name().to_string_lossy().into_owned())
                .collect();
            if names == ["tmp"] {
                return;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the stale directory was not deleted");
    }
}
