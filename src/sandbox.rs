//! `explorer sandbox-exec --root <repo> [--workspace <dir>] [--tmp <dir>] [--keep <path>]...
//! [--ro <path>]... [--rw <path>]... -- <cmd> [args]`: runs a command in a user and mount
//! namespace where, given a workspace, the repository path is replaced by it, where, given
//! `--tmp`, `/tmp` is that directory, where the `--ro` paths cannot be written, and where,
//! given a `--rw`, nothing can but those paths, the root, `/tmp`, `/dev`, `/proc` and `/sys`.
//! It guards against accidents: an agent that writes to the repository path writes the
//! workspace, and its edits are thrown away with it; one that writes a read-only path gets
//! `EROFS`. It does not confine the agent, which still reads the whole host, uses the
//! network and can ask a program outside (`systemd-run --user`) to write for it.
//!
//! The private `/tmp` is a mount and not a `TMPDIR` override: agents write the literal
//! `/tmp/...` whatever the variable says, and a socket path under a long directory would
//! pass the 108 bytes a Unix socket address holds. `TMPDIR` is still set to `/tmp`, since an
//! inherited one (a nix shell's `/tmp/nix-shell.*`) names a directory the mount hides. The
//! host's `/tmp/.X11-unix` and `/tmp/.ICE-unix` are bound back in for the clients that
//! connect by path, and so are an `SSH_AUTH_SOCK`, a `unix:path=` D-Bus session socket, an
//! `XAUTHORITY` file and the `--keep` paths (Explorer's tool socket) under `/tmp`; abstract
//! sockets need nothing, as there is no network namespace. A root, a
//! workspace, a `--ro` or a `--rw` path under `/tmp` is refused beside `--tmp`, which would hide it.
//!
//! `unshare` into a user namespace must happen in a single-threaded process, so
//! `sandbox-exec` re-execs itself as `sandbox-child` and that child enters the
//! namespaces, mounts the private `/tmp`, binds the workspace over the root if there is one,
//! remounts what must be read-only and `exec`s the command. The command
//! then runs with the child process's pid, process group and standard streams, so the
//! caller's signal and group handling works as without a sandbox.

/// The exit code of a failed setup, so the caller can tell it from the command's own (126, 127 below).
const SETUP_FAILED: i32 = 125;
/// The exit code when the command exists but cannot be run, as `env` and `timeout` use it.
const NOT_EXECUTABLE: i32 = 126;
/// The exit code when the command is not found.
const NOT_FOUND: i32 = 127;

fn fail(message: &str) -> ! {
    eprintln!("sandbox-exec: {message}");
    std::process::exit(SETUP_FAILED);
}

fn enter_namespaces() {
    use rustix::io::Errno;
    use rustix::thread::UnshareFlags;
    use std::io::ErrorKind;
    // The real ids are read before `unshare`, which makes the kernel report id 65534.
    let (uid, gid) = (
        rustix::process::getuid().as_raw(),
        rustix::process::getgid().as_raw(),
    );
    if let Err(error) = rustix::thread::unshare(UnshareFlags::NEWUSER | UnshareFlags::NEWNS) {
        let hint = match error {
            Errno::PERM | Errno::NOSYS | Errno::NOSPC => {
                " (unprivileged user namespaces are disabled: enable \
                 kernel.unprivileged_userns_clone or user.max_user_namespaces)"
            }
            _ => "",
        };
        fail(&format!("unshare failed: {error}{hint}"));
    }
    // Unmapped ids show as overflow 65534, so a failed setgroups or map write stops the run.
    match std::fs::write("/proc/self/setgroups", "deny") {
        Ok(()) => {}
        Err(error) if error.kind() == ErrorKind::NotFound => {}
        Err(error) => fail(&format!("could not deny setgroups: {error}")),
    }
    // Map each id to itself, not to 0, so the command is not root and its files stay its own.
    for (file, inner) in [("uid_map", uid), ("gid_map", gid)] {
        let line = format!("{inner} {inner} 1");
        let path = format!("/proc/self/{file}");
        if let Err(error) = std::fs::write(&path, line) {
            fail(&format!("could not write {path}: {error}"));
        }
    }
}

fn make_private() {
    use rustix::mount::MountPropagationFlags;
    if let Err(error) = rustix::mount::mount_change(
        "/",
        MountPropagationFlags::REC | MountPropagationFlags::PRIVATE,
    ) {
        fail(&format!("could not make the mounts private: {error}"));
    }
}

fn shadow(root: &camino::Utf8Path, workspace: &camino::Utf8Path) {
    if let Err(error) = rustix::mount::mount_bind(workspace.as_std_path(), root.as_std_path()) {
        fail(&format!("could not bind {workspace} over {root}: {error}"));
    }
}

/// Shows `dir` at `/tmp`, with the host's display, ssh-agent, D-Bus and X auth files and the
/// `keep` paths bound back in. Runs before the workspace is bound over the root: `dir` lives
/// under the root, and the copy leaves it out.
fn private_tmp(dir: &camino::Utf8Path, keep: &[camino::Utf8PathBuf]) {
    let host = camino::Utf8Path::new("/tmp");
    // Bound before `/tmp` is covered, which hides the originals.
    for name in kept_in_tmp(keep) {
        let source = host.join(&name);
        let Ok(meta) = std::fs::metadata(&source) else {
            continue;
        };
        let target = dir.join(&name);
        // A bind needs a target of the source's kind; a socket binds onto a plain file.
        let made = if meta.is_dir() {
            std::fs::create_dir_all(&target)
        } else {
            std::fs::OpenOptions::new()
                .write(true)
                .create(true)
                .truncate(false)
                .open(&target)
                .map(drop)
        };
        if let Err(error) = made {
            fail(&format!("could not create {target}: {error}"));
        }
        if let Err(error) = rustix::mount::mount_bind(source.as_std_path(), target.as_std_path()) {
            fail(&format!("could not bind {source} onto {target}: {error}"));
        }
    }
    if let Err(error) = rustix::mount::mount_recursive_bind(dir.as_std_path(), host.as_std_path()) {
        fail(&format!("could not bind {dir} over {host}: {error}"));
    }
}

/// The names under `/tmp` the command still needs from the host: the display socket
/// directories, and the first component of an ssh-agent or D-Bus session socket, an X auth
/// file or a `keep` path under `/tmp`. An abstract D-Bus address needs nothing, as there is
/// no network namespace.
fn kept_in_tmp(keep: &[camino::Utf8PathBuf]) -> Vec<String> {
    let mut names = vec![".X11-unix".to_string(), ".ICE-unix".to_string()];
    let from_env = ["SSH_AUTH_SOCK", "XAUTHORITY"]
        .into_iter()
        .filter_map(|var| std::env::var(var).ok());
    let dbus = std::env::var("DBUS_SESSION_BUS_ADDRESS").unwrap_or_default();
    let dbus_paths = dbus
        .split(';')
        .filter_map(|address| address.strip_prefix("unix:"))
        .flat_map(|options| options.split(','))
        .filter_map(|option| option.strip_prefix("path="))
        .map(str::to_string);
    let kept = keep.iter().map(|path| path.to_string());
    for path in from_env.chain(dbus_paths).chain(kept) {
        let Ok(rest) = camino::Utf8Path::new(&path).strip_prefix("/tmp") else {
            continue;
        };
        if let Some(camino::Utf8Component::Normal(name)) = rest.components().next()
            && !names.iter().any(|known| known == name)
        {
            names.push(name.to_string());
        }
    }
    names
}

/// Makes `path` read-only for this namespace: bound onto itself, then remounted with the
/// flags its mount already has, since an unprivileged remount cannot drop a locked one.
fn read_only(path: &camino::Utf8Path) {
    match std::fs::metadata(path) {
        Ok(meta) if meta.is_dir() => {}
        Ok(_) => fail(&format!("{path} is not a directory")),
        Err(error) => fail(&format!("cannot read {path}: {error}")),
    }
    if let Err(error) = rustix::mount::mount_bind(path.as_std_path(), path.as_std_path()) {
        fail(&format!("could not bind {path} onto itself: {error}"));
    }
    let flags = match read_only_flags(path.as_std_path()) {
        Ok(flags) => flags,
        Err(error) => fail(&format!(
            "could not read the mount flags of {path}: {error}"
        )),
    };
    if let Err(error) = rustix::mount::mount_remount(path.as_std_path(), flags, "") {
        fail(&format!("could not make {path} read-only: {error}"));
    }
}

/// The flags that remount `path` read-only and keep what its mount already has.
fn read_only_flags(path: &std::path::Path) -> rustix::io::Result<rustix::mount::MountFlags> {
    use rustix::fs::StatVfsMountFlags;
    use rustix::mount::MountFlags;
    let have = rustix::fs::statvfs(path)?.f_flag;
    let mut flags = MountFlags::BIND | MountFlags::RDONLY;
    for (from, to) in [
        (StatVfsMountFlags::NOSUID, MountFlags::NOSUID),
        (StatVfsMountFlags::NODEV, MountFlags::NODEV),
        (StatVfsMountFlags::NOEXEC, MountFlags::NOEXEC),
        (StatVfsMountFlags::NOATIME, MountFlags::NOATIME),
        (StatVfsMountFlags::NODIRATIME, MountFlags::NODIRATIME),
        (StatVfsMountFlags::RELATIME, MountFlags::RELATIME),
    ] {
        if have.contains(from) {
            flags |= to;
        }
    }
    Ok(flags)
}

/// Makes every mount read-only but those at or under a `writable` path and the kernel's own.
/// Each writable path becomes a mount first, so it keeps its flags when the one that held it
/// loses write access.
fn read_only_except(writable: &[camino::Utf8PathBuf]) {
    use rustix::io::Errno;
    use std::path::PathBuf;
    let mut kept: Vec<PathBuf> = ["/dev", "/proc", "/sys"].map(PathBuf::from).to_vec();
    for path in writable {
        // The kernel lists a mount by its real path, whatever links named it.
        let path = match std::fs::canonicalize(path) {
            Ok(path) => path,
            Err(error) => fail(&format!("cannot read {path}: {error}")),
        };
        if let Err(error) = rustix::mount::mount_recursive_bind(&path, &path) {
            fail(&format!(
                "could not bind {} onto itself: {error}",
                path.display()
            ));
        }
        kept.push(path);
    }
    let mounts = match std::fs::read("/proc/self/mountinfo") {
        Ok(text) => mount_points(&text),
        Err(error) => fail(&format!("could not list the mounts: {error}")),
    };
    for mount in mounts {
        if kept.iter().any(|kept| mount.starts_with(kept)) {
            continue;
        }
        let remounted = read_only_flags(&mount)
            .and_then(|flags| rustix::mount::mount_remount(&mount, flags, ""));
        match remounted {
            Ok(()) => {}
            // Out of the command's reach too: no permission, a dead FUSE server, or another
            // mount on top, which is listed itself (`INVAL`: the path is no mount point).
            Err(Errno::ACCESS | Errno::NOENT | Errno::NOTDIR | Errno::NOTCONN | Errno::INVAL) => {}
            Err(error) => fail(&format!(
                "could not make {} read-only: {error}",
                mount.display()
            )),
        }
    }
}

/// The mount points of a `mountinfo` file. An `autofs` one is left out: touching it would
/// mount what it stands for, and what is already mounted there has a line of its own.
fn mount_points(mountinfo: &[u8]) -> Vec<std::path::PathBuf> {
    use std::os::unix::ffi::OsStringExt;
    mountinfo
        .split(|byte| *byte == b'\n')
        .filter_map(|line| {
            let mut fields = line.split(|byte| *byte == b' ');
            let path = fields.nth(4)?;
            let kind = fields.skip_while(|field| *field != b"-").nth(1)?;
            (kind != b"autofs").then(|| std::ffi::OsString::from_vec(unescape(path)).into())
        })
        .collect()
}

/// Undoes the `\ooo` octal escapes the kernel writes a space, tab, newline or backslash as.
fn unescape(path: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(path.len());
    let mut rest = path;
    while let Some((&byte, after)) = rest.split_first() {
        let escaped = (byte == b'\\')
            .then(|| after.get(..3))
            .flatten()
            .and_then(|digits| std::str::from_utf8(digits).ok())
            .and_then(|digits| u8::from_str_radix(digits, 8).ok());
        out.push(escaped.unwrap_or(byte));
        rest = if escaped.is_some() {
            &after[3..]
        } else {
            after
        };
    }
    out
}

pub(crate) fn run(arguments: &[std::ffi::OsString]) -> ! {
    use std::ffi::OsString;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    let mut rest = vec![OsString::from("sandbox-child")];
    rest.extend_from_slice(arguments);
    let error = Command::new("/proc/self/exe").args(&rest).exec();
    fail(&format!("could not re-exec: {error}"));
}

pub(crate) fn child(arguments: &[std::ffi::OsString]) -> ! {
    use camino::Utf8PathBuf;
    use std::ffi::OsStr;
    use std::os::unix::process::CommandExt;
    use std::process::Command;
    // The command after `--` is not an option, so pico-args only sees what comes before it.
    let (options, command) = match arguments.iter().position(|arg| arg == "--") {
        Some(at) => (&arguments[..at], arguments[at + 1..].to_vec()),
        None => (arguments, Vec::new()),
    };
    let mut args = pico_args::Arguments::from_vec(options.to_vec());
    let path = |arg: &OsStr| {
        Utf8PathBuf::from_path_buf(arg.into())
            .map_err(|path| format!("{} is not valid UTF-8", path.display()))
    };
    let root = args
        .opt_value_from_os_str("--root", path)
        .unwrap_or_else(|error| fail(&error.to_string()));
    let workspace = args
        .opt_value_from_os_str("--workspace", path)
        .unwrap_or_else(|error| fail(&error.to_string()));
    let tmp = args
        .opt_value_from_os_str("--tmp", path)
        .unwrap_or_else(|error| fail(&error.to_string()));
    let mut keep = Vec::new();
    while let Some(path) = args
        .opt_value_from_os_str("--keep", path)
        .unwrap_or_else(|error| fail(&error.to_string()))
    {
        keep.push(path);
    }
    let mut read_only_paths = Vec::new();
    while let Some(ro) = args
        .opt_value_from_os_str("--ro", path)
        .unwrap_or_else(|error| fail(&error.to_string()))
    {
        read_only_paths.push(ro);
    }
    let mut writable = Vec::new();
    while let Some(rw) = args
        .opt_value_from_os_str("--rw", path)
        .unwrap_or_else(|error| fail(&error.to_string()))
    {
        writable.push(rw);
    }
    let check = args.contains("--check");
    if let Some(other) = args.finish().first() {
        fail(&format!("unknown option {}", other.to_string_lossy()));
    }
    let Some(root) = root else {
        fail(
            "usage: sandbox-exec --root <repo> [--workspace <dir>] [--tmp <dir>] \
             [--keep <path>]... [--ro <path>]... [--rw <path>]... [--check] -- <cmd> [args]",
        );
    };
    if !root.is_absolute()
        || !workspace
            .iter()
            .chain(&tmp)
            .chain(&keep)
            .chain(&read_only_paths)
            .chain(&writable)
            .all(|p| p.is_absolute())
    {
        fail(
            "the root, the workspace, the tmp, the kept, the read-only and the writable paths must \
             be absolute paths",
        );
    }
    // The mount over `/tmp` would hide any of these under it.
    if tmp.is_some()
        && std::iter::once(&root)
            .chain(&workspace)
            .chain(&read_only_paths)
            .chain(&writable)
            .any(|p| p.starts_with("/tmp"))
    {
        fail(
            "a private /tmp would hide the root, the workspace, a read-only path or a writable \
             path under /tmp",
        );
    }
    // A workspace inside the root is bound over it; the other way round would shadow the root.
    if workspace
        .as_ref()
        .is_some_and(|workspace| root.starts_with(workspace))
    {
        fail("the root must not be inside the workspace");
    }
    if !check && command.is_empty() {
        fail("no command after --");
    }
    enter_namespaces();
    make_private();
    if let Some(tmp) = &tmp {
        private_tmp(tmp, &keep);
    }
    if let Some(workspace) = &workspace {
        shadow(&root, workspace);
    }
    if !writable.is_empty() {
        writable.extend([root.clone(), Utf8PathBuf::from("/tmp")]);
        read_only_except(&writable);
    }
    for path in &read_only_paths {
        read_only(path);
    }
    if check {
        std::process::exit(0);
    }
    // The cwd is set by path after the bind: an earlier descriptor would point under the mount.
    if let Err(error) = rustix::process::chdir(root.as_std_path()) {
        fail(&format!("could not chdir to {root}: {error}"));
    }
    // The inherited PWD names the caller's directory, not the root the cwd was just set to.
    let mut exec = Command::new(&command[0]);
    exec.args(&command[1..]).env("PWD", root.as_str());
    if tmp.is_some() {
        exec.env("TMPDIR", "/tmp");
    }
    let error = exec.exec();
    eprintln!(
        "sandbox-exec: could not exec {}: {error}",
        command[0].to_string_lossy()
    );
    let code = if error.kind() == std::io::ErrorKind::NotFound {
        NOT_FOUND
    } else {
        NOT_EXECUTABLE
    };
    std::process::exit(code);
}

#[cfg(test)]
/// The test binary is not `explorer`, so the tests that run it build the real one first.
pub(crate) fn built_explorer() -> std::path::PathBuf {
    use serde_json::Value;
    use std::path::PathBuf;
    use std::process::{Command, Stdio};
    use std::sync::OnceLock;
    static BUILT: OnceLock<PathBuf> = OnceLock::new();
    BUILT
        .get_or_init(|| {
            let output = Command::new(env!("CARGO"))
                .args(["build", "--bin", "explorer", "--message-format=json"])
                .args(cfg!(not(debug_assertions)).then_some("--release"))
                .stderr(Stdio::inherit())
                .output()
                .unwrap();
            assert!(
                output.status.success(),
                "could not build the explorer binary"
            );
            String::from_utf8_lossy(&output.stdout)
                .lines()
                .filter_map(|line| serde_json::from_str::<Value>(line).ok())
                .find_map(|message| message["executable"].as_str().map(PathBuf::from))
                .expect("cargo reported no executable")
        })
        .clone()
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::util::test_support::{temp_root, temp_root_in_target};

    /// Whether namespaces work here; the namespace tests skip without them, the setup check does not.
    fn usable() -> bool {
        use std::process::Stdio;
        let (_dirs, root, workspace) = dirs();
        check(&root, &workspace)
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            .is_ok_and(|status| status.success())
    }

    fn dirs() -> (tempfile::TempDir, camino::Utf8PathBuf, camino::Utf8PathBuf) {
        let (tmp, base) = temp_root();
        let (root, workspace) = (base.join("repo"), base.join("workspace"));
        std::fs::create_dir_all(&root).unwrap();
        std::fs::create_dir_all(&workspace).unwrap();
        std::fs::write(root.join("real"), "real").unwrap();
        std::fs::write(workspace.join("copy"), "copy").unwrap();
        (tmp, root, workspace)
    }

    /// Kills and reaps the child when dropped, so a failed assertion leaves nothing running.
    struct Reaped(std::process::Child);

    impl Drop for Reaped {
        fn drop(&mut self) {
            let _ = self.0.kill();
            let _ = self.0.wait();
        }
    }

    fn exec(
        root: &camino::Utf8Path,
        workspace: &camino::Utf8Path,
        command: &[&str],
    ) -> std::process::Command {
        use std::process::Command;
        let mut cmd = Command::new(built_explorer());
        cmd.arg("sandbox-exec")
            .arg("--root")
            .arg(root)
            .arg("--workspace")
            .arg(workspace)
            .arg("--")
            .args(command);
        cmd
    }

    fn check(root: &camino::Utf8Path, workspace: &camino::Utf8Path) -> std::process::Command {
        use std::process::Command;
        let mut cmd = Command::new(built_explorer());
        cmd.arg("sandbox-exec")
            .arg("--root")
            .arg(root)
            .arg("--workspace")
            .arg(workspace)
            .arg("--check");
        cmd
    }

    #[test]
    fn a_file_written_inside_lands_in_the_workspace() {
        if !usable() {
            return;
        }
        let (_dirs, root, workspace) = dirs();
        let touched = root.join("made");
        let output = exec(
            &root,
            &workspace,
            &["sh", "-c", &format!("echo hi > {touched}")],
        )
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            workspace.join("made").exists(),
            "the write reached the workspace"
        );
        assert!(!touched.exists(), "the real root was untouched");
    }

    #[test]
    fn the_command_sees_the_workspace_at_the_root_path() {
        if !usable() {
            return;
        }
        let (_dirs, root, workspace) = dirs();
        let output = exec(
            &root,
            &workspace,
            &["sh", "-c", "pwd -P; echo \"$PWD\"; ls"],
        )
        .output()
        .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines, [root.as_str(), root.as_str(), "copy"], "{stdout}");
    }

    #[test]
    fn sigterm_reaches_the_command() {
        use rustix::process::{Pid, Signal};
        use std::io::{BufRead, BufReader};
        use std::os::unix::process::ExitStatusExt;
        use std::process::Stdio;
        if !usable() {
            return;
        }
        let (_dirs, root, workspace) = dirs();
        let mut child = Reaped(
            exec(&root, &workspace, &["sh", "-c", "echo $$; exec sleep 30"])
                .stdout(Stdio::piped())
                .stderr(Stdio::null())
                .spawn()
                .unwrap(),
        );
        // The shell's pid is the command's pid only if the exec kept the spawned process.
        let mut line = String::new();
        BufReader::new(child.0.stdout.take().unwrap())
            .read_line(&mut line)
            .unwrap();
        let pid = child.0.id();
        assert_eq!(line.trim().parse::<u32>().unwrap(), pid);
        rustix::process::kill_process(Pid::from_raw(pid as i32).unwrap(), Signal::Term).unwrap();
        let status = child.0.wait().unwrap();
        // The exec'd command dies of the signal, so there is no exit code to check.
        assert_eq!(
            status.signal().and_then(Signal::from_raw),
            Some(Signal::Term),
            "{status}"
        );
    }

    #[test]
    fn check_reports_a_working_setup() {
        let (_dirs, root, workspace) = dirs();
        let status = check(&root, &workspace).status().unwrap();
        assert!(status.success(), "{status}");
    }

    #[test]
    fn a_missing_command_after_dash_dash_is_refused() {
        let (_dirs, root, workspace) = dirs();
        let output = exec(&root, &workspace, &[]).output().unwrap();
        assert_eq!(output.status.code(), Some(SETUP_FAILED));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("no command"), "{stderr}");
    }

    #[test]
    fn a_command_that_does_not_exist_exits_127() {
        if !usable() {
            return;
        }
        let (_dirs, root, workspace) = dirs();
        let output = exec(&root, &workspace, &["/nonexistent/command"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(NOT_FOUND));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("could not exec"), "{stderr}");
    }

    fn exec_read_only(
        root: &camino::Utf8Path,
        read_only: &[&camino::Utf8Path],
        command: &[&str],
    ) -> std::process::Command {
        use std::process::Command;
        let mut cmd = Command::new(built_explorer());
        cmd.arg("sandbox-exec").arg("--root").arg(root);
        for path in read_only {
            cmd.arg("--ro").arg(path);
        }
        cmd.arg("--").args(command);
        cmd
    }

    #[test]
    fn a_read_only_path_refuses_writes_while_the_rest_of_the_root_takes_them() {
        if !usable() {
            return;
        }
        let (_dirs, root, _workspace) = dirs();
        let knowledge = root.join("docs").join("knowledge");
        std::fs::create_dir_all(&knowledge).unwrap();
        let script = format!(
            "{{ echo x > {knowledge}/entry.md; }} 2>&1; echo \"write=$?\"; \
             echo x > {root}/free && echo \"other=$?\""
        );
        let output = exec_read_only(&root, &[&knowledge], &["sh", "-c", &script])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        assert!(stdout.contains("Read-only file system"), "{stdout}");
        assert!(stdout.contains("write=1"), "{stdout}");
        assert!(stdout.contains("other=0"), "{stdout}");
        assert!(!knowledge.join("entry.md").exists());
        assert!(root.join("free").exists());
    }

    #[test]
    fn a_read_only_path_is_read_only_beside_a_workspace_too() {
        if !usable() {
            return;
        }
        let (_dirs, root, workspace) = dirs();
        std::fs::create_dir_all(workspace.join("docs")).unwrap();
        let mut cmd = std::process::Command::new(built_explorer());
        cmd.arg("sandbox-exec")
            .arg("--root")
            .arg(&root)
            .arg("--workspace")
            .arg(&workspace)
            .arg("--ro")
            .arg(root.join("docs"))
            .args(["--", "sh", "-c", "{ echo x > docs/f; } 2>&1; echo $?"]);
        let stdout = String::from_utf8_lossy(&cmd.output().unwrap().stdout).into_owned();
        assert!(stdout.contains("Read-only file system"), "{stdout}");
        assert!(!workspace.join("docs").join("f").exists());
    }

    #[test]
    fn a_missing_read_only_path_is_a_setup_failure() {
        if !usable() {
            return;
        }
        let (_dirs, root, _workspace) = dirs();
        let missing = root.join("nothing");
        let output = exec_read_only(&root, &[&missing], &["true"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(SETUP_FAILED));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("cannot read"), "{stderr}");
    }

    #[test]
    fn check_works_without_a_workspace() {
        let (_dirs, root, _workspace) = dirs();
        let status = std::process::Command::new(built_explorer())
            .args(["sandbox-exec", "--root"])
            .arg(&root)
            .arg("--ro")
            .arg(&root)
            .arg("--check")
            .status()
            .unwrap();
        assert!(status.success(), "{status}");
    }

    #[test]
    fn a_root_inside_the_workspace_is_refused() {
        let (_dirs, root, _workspace) = dirs();
        let parent = root.parent().unwrap();
        let output = exec(&root, parent, &["true"]).output().unwrap();
        assert_eq!(output.status.code(), Some(SETUP_FAILED));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("inside the workspace"), "{stderr}");
    }

    #[test]
    fn a_workspace_inside_the_root_is_mounted_over_it() {
        if !usable() {
            return;
        }
        let (_dirs, root, _workspace) = dirs();
        let inner = root.join("target").join("explorer").join("copy");
        std::fs::create_dir_all(&inner).unwrap();
        std::fs::write(inner.join("copy"), "copy").unwrap();
        let output = exec(&root, &inner, &["cat", "copy"]).output().unwrap();
        assert_eq!(String::from_utf8_lossy(&output.stdout), "copy");
    }

    /// A root, a copy and a private `/tmp` outside `/tmp`, which the mount would hide.
    fn dirs_with_tmp() -> (
        tempfile::TempDir,
        camino::Utf8PathBuf,
        camino::Utf8PathBuf,
        camino::Utf8PathBuf,
    ) {
        let (tmp, base) = temp_root_in_target("sandbox-tmp-");
        let (root, workspace, private) =
            (base.join("repo"), base.join("workspace"), base.join("tmp"));
        for dir in [&root, &workspace, &private] {
            std::fs::create_dir_all(dir).unwrap();
        }
        (tmp, root, workspace, private)
    }

    fn exec_with_tmp(
        root: &camino::Utf8Path,
        workspace: &camino::Utf8Path,
        private: &camino::Utf8Path,
        command: &[&str],
    ) -> std::process::Command {
        let mut cmd = std::process::Command::new(built_explorer());
        cmd.arg("sandbox-exec")
            .arg("--root")
            .arg(root)
            .arg("--workspace")
            .arg(workspace)
            .arg("--tmp")
            .arg(private)
            .arg("--")
            .args(command);
        cmd
    }

    #[test]
    fn a_file_written_to_tmp_lands_in_the_private_tmp() {
        if !usable() {
            return;
        }
        let (_dirs, root, workspace, private) = dirs_with_tmp();
        let name = format!("explorer-sandbox-{}", std::process::id());
        let output = exec_with_tmp(
            &root,
            &workspace,
            &private,
            &["sh", "-c", &format!("echo hi > /tmp/{name}")],
        )
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert!(
            private.join(&name).exists(),
            "the write reached the private tmp"
        );
        assert!(
            !std::path::Path::new("/tmp").join(&name).exists(),
            "the host /tmp was untouched"
        );
    }

    #[test]
    fn the_host_x11_sockets_are_visible_in_the_private_tmp() {
        if !usable() {
            return;
        }
        let Ok(entries) = std::fs::read_dir("/tmp/.X11-unix") else {
            return;
        };
        let mut host: Vec<String> = entries
            .filter_map(Result::ok)
            .map(|entry| entry.file_name().to_string_lossy().into_owned())
            .collect();
        host.sort();
        let (_dirs, root, workspace, private) = dirs_with_tmp();
        let output = exec_with_tmp(&root, &workspace, &private, &["ls", "-A", "/tmp/.X11-unix"])
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let mut inside: Vec<&str> = stdout.lines().collect();
        inside.sort_unstable();
        assert_eq!(inside, host);
    }

    #[test]
    fn tmpdir_is_tmp_inside_even_when_the_caller_s_points_under_tmp() {
        if !usable() {
            return;
        }
        let (_dirs, root, workspace, private) = dirs_with_tmp();
        let output = exec_with_tmp(
            &root,
            &workspace,
            &private,
            &["sh", "-c", "echo \"$TMPDIR\"; mktemp"],
        )
        .env("TMPDIR", "/tmp/nix-shell.gone")
        .output()
        .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        let stdout = String::from_utf8_lossy(&output.stdout);
        let lines: Vec<&str> = stdout.lines().collect();
        assert_eq!(lines.first(), Some(&"/tmp"), "{stdout}");
        let made = lines[1].strip_prefix("/tmp/").unwrap();
        assert!(private.join(made).exists(), "{stdout}");
    }

    #[test]
    fn a_private_tmp_with_a_root_under_tmp_is_refused() {
        let (_dirs, _root, _workspace, private) = dirs_with_tmp();
        let output = std::process::Command::new(built_explorer())
            .args(["sandbox-exec", "--root", "/tmp/repo", "--tmp"])
            .arg(&private)
            .args(["--", "true"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(SETUP_FAILED));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("under /tmp"), "{stderr}");
    }

    #[test]
    fn a_private_tmp_with_a_read_only_path_under_tmp_is_refused() {
        let (_dirs, root, _workspace, private) = dirs_with_tmp();
        let output = std::process::Command::new(built_explorer())
            .arg("sandbox-exec")
            .arg("--root")
            .arg(&root)
            .arg("--tmp")
            .arg(&private)
            .args(["--ro", "/tmp/knowledge", "--", "true"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(SETUP_FAILED));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("under /tmp"), "{stderr}");
    }

    #[test]
    fn a_private_tmp_with_a_writable_path_under_tmp_is_refused() {
        let (_dirs, root, _workspace, private) = dirs_with_tmp();
        let output = std::process::Command::new(built_explorer())
            .arg("sandbox-exec")
            .arg("--root")
            .arg(&root)
            .arg("--tmp")
            .arg(&private)
            .args(["--rw", "/tmp/other", "--", "true"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(SETUP_FAILED));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("under /tmp"), "{stderr}");
    }

    /// Runs `script` with the host read-only but for `writable`; what it printed.
    fn limited(
        root: &camino::Utf8Path,
        workspace: Option<&camino::Utf8Path>,
        private: &camino::Utf8Path,
        writable: &[&camino::Utf8Path],
        script: &str,
    ) -> String {
        let mut cmd = std::process::Command::new(built_explorer());
        cmd.arg("sandbox-exec").arg("--root").arg(root);
        if let Some(workspace) = workspace {
            cmd.arg("--workspace").arg(workspace);
        }
        cmd.arg("--tmp").arg(private);
        for path in writable {
            cmd.arg("--rw").arg(path);
        }
        let output = cmd.args(["--", "sh", "-c", script]).output().unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        String::from_utf8_lossy(&output.stdout).into_owned()
    }

    #[test]
    fn only_the_root_the_tmp_and_the_writable_paths_take_writes_once_one_is_given() {
        if !usable() {
            return;
        }
        let (_dirs, root, _workspace, private) = dirs_with_tmp();
        let base = root.parent().unwrap();
        let (listed, other) = (base.join("listed dir"), base.join("other"));
        std::fs::create_dir_all(&listed).unwrap();
        std::fs::create_dir_all(&other).unwrap();
        let log = base.join("log");
        std::fs::write(&log, "").unwrap();
        let link = base.join("link");
        std::os::unix::fs::symlink(&listed, &link).unwrap();
        let script = format!(
            "for path in '{root}/f' '{listed}/f' '{log}' /tmp/f /dev/null '{other}/f' \
             '{base}/f' /var/tmp/explorer-denied; do \
             (echo x > \"$path\") 2>/dev/null; echo $?; done; \
             (echo x > '{other}/f') 2>&1"
        );
        let script = format!("{script}; true");
        let out = limited(&root, None, &private, &[&link, &log], &script);
        let lines: Vec<&str> = out.lines().collect();
        assert_eq!(lines[..5], ["0"; 5], "{out}");
        assert!(lines[5..8].iter().all(|code| *code != "0"), "{out}");
        assert!(lines[8].contains("Read-only file system"), "{out}");
        assert!(listed.join("f").exists());
        assert!(!other.join("f").exists());
    }

    #[test]
    fn a_workspace_stays_the_writable_root_below_a_writable_directory() {
        if !usable() {
            return;
        }
        let (_dirs, root, workspace, private) = dirs_with_tmp();
        let base = root.parent().unwrap();
        let script = format!("echo x > {root}/f; echo x > {base}/sibling");
        limited(&root, Some(&workspace), &private, &[base], &script);
        assert!(workspace.join("f").exists());
        assert!(!root.join("f").exists());
        assert!(base.join("sibling").exists());
    }

    #[test]
    fn a_mount_below_a_read_only_directory_is_read_only_and_one_below_a_writable_one_is_not() {
        if !usable() {
            return;
        }
        let (_dirs, root, _workspace, private) = dirs_with_tmp();
        let base = root.parent().unwrap();
        let (listed, other) = (base.join("listed"), base.join("other"));
        for dir in [&listed, &other] {
            std::fs::create_dir_all(dir.join("mount")).unwrap();
            std::fs::create_dir_all(dir.join("source")).unwrap();
        }
        // An outer sandbox makes the nested mounts: its `--workspace` binds one directory.
        let explorer = built_explorer();
        let explorer = explorer.display();
        let inner = format!(
            "{explorer} sandbox-exec --root {root} --tmp {private} --rw {listed} -- sh -c \
             '(echo x > {other}/mount/f) 2>&1; echo x > {listed}/mount/f'"
        );
        let output = std::process::Command::new(built_explorer())
            .arg("sandbox-exec")
            .arg("--root")
            .arg(other.join("mount"))
            .arg("--workspace")
            .arg(other.join("source"))
            .args(["--", &explorer.to_string(), "sandbox-exec", "--root"])
            .arg(listed.join("mount"))
            .arg("--workspace")
            .arg(listed.join("source"))
            .args(["--", "sh", "-c", &inner])
            .output()
            .unwrap();
        let stdout = String::from_utf8_lossy(&output.stdout);
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(output.status.success(), "{stdout}{stderr}");
        assert!(stdout.contains("Read-only file system"), "{stdout}{stderr}");
        assert!(!other.join("source").join("f").exists());
        assert!(listed.join("source").join("f").exists());
    }

    #[test]
    fn a_missing_writable_path_is_a_setup_failure() {
        if !usable() {
            return;
        }
        let (_dirs, root, _workspace) = dirs();
        let output = std::process::Command::new(built_explorer())
            .arg("sandbox-exec")
            .arg("--root")
            .arg(&root)
            .arg("--rw")
            .arg(root.join("nothing"))
            .args(["--", "true"])
            .output()
            .unwrap();
        assert_eq!(output.status.code(), Some(SETUP_FAILED));
        let stderr = String::from_utf8_lossy(&output.stderr);
        assert!(stderr.contains("cannot read"), "{stderr}");
    }

    #[test]
    fn mount_points_are_unescaped_and_leave_autofs_out() {
        let text = b"1 0 0:1 / / rw,relatime - ext4 /dev/a rw\n\
            2 1 0:2 / /mnt/a\\040b\\134c rw shared:1 master:2 - tmpfs tmpfs rw\n\
            3 1 0:3 / /boot rw - autofs systemd-1 rw\n\
            4 3 0:4 / /boot rw - vfat /dev/b rw\n";
        assert_eq!(
            mount_points(text),
            ["/", "/mnt/a b\\c", "/boot"].map(std::path::PathBuf::from)
        );
    }

    #[test]
    fn ssh_agent_d_bus_and_x_auth_files_under_tmp_stay_in_the_private_tmp() {
        if !usable() {
            return;
        }
        let agent_dir = tempfile::Builder::new()
            .prefix("explorer-ssh-")
            .tempdir_in("/tmp")
            .unwrap();
        let agent = agent_dir.path().join("agent.sock");
        let _agent = std::os::unix::net::UnixListener::bind(&agent).unwrap();
        let bus =
            std::path::PathBuf::from(format!("/tmp/explorer-bus-{}.sock", std::process::id()));
        let _ = std::fs::remove_file(&bus);
        let _bus = std::os::unix::net::UnixListener::bind(&bus).unwrap();
        let xauth = tempfile::Builder::new()
            .prefix("explorer-xauth-")
            .tempfile_in("/tmp")
            .unwrap();
        std::fs::write(xauth.path(), "cookie").unwrap();
        let (_dirs, root, workspace, private) = dirs_with_tmp();
        let output = exec_with_tmp(
            &root,
            &workspace,
            &private,
            &[
                "sh",
                "-c",
                "test -S \"$SSH_AUTH_SOCK\" && test -S \"$BUS\" && cat \"$XAUTHORITY\"",
            ],
        )
        .env("SSH_AUTH_SOCK", &agent)
        .env("XAUTHORITY", xauth.path())
        .env(
            "DBUS_SESSION_BUS_ADDRESS",
            format!("unix:guid=x,path={};unix:abstract=/tmp/gone", bus.display()),
        )
        .env("BUS", &bus)
        .output()
        .unwrap();
        let _ = std::fs::remove_file(&bus);
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "cookie");
    }

    #[test]
    fn a_kept_socket_under_tmp_stays_a_socket_in_the_private_tmp() {
        if !usable() {
            return;
        }
        let socket_dir = tempfile::Builder::new()
            .prefix("explorer-turn-")
            .tempdir_in("/tmp")
            .unwrap();
        let socket = socket_dir.path().join("tools.sock");
        let _socket = std::os::unix::net::UnixListener::bind(&socket).unwrap();
        let (_dirs, root, workspace, private) = dirs_with_tmp();
        let output = std::process::Command::new(built_explorer())
            .arg("sandbox-exec")
            .arg("--root")
            .arg(&root)
            .arg("--workspace")
            .arg(&workspace)
            .arg("--tmp")
            .arg(&private)
            .arg("--keep")
            .arg(&socket)
            .args(["--", "sh", "-c", "test -S \"$SOCK\" && echo kept"])
            .env("SOCK", &socket)
            .env_remove("SSH_AUTH_SOCK")
            .output()
            .unwrap();
        assert!(
            output.status.success(),
            "{}",
            String::from_utf8_lossy(&output.stderr)
        );
        assert_eq!(String::from_utf8_lossy(&output.stdout), "kept\n");
    }
}
