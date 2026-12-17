use std::io::Write;
use std::path::Path;

use super::*;

/// A zip of `files` (name, content).
fn zip_of(files: &[(&str, &[u8])]) -> Vec<u8> {
    let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (name, data) in files {
        writer
            .start_file(*name, zip::write::SimpleFileOptions::default())
            .unwrap();
        writer.write_all(data).unwrap();
    }
    writer.finish().unwrap().into_inner()
}

/// `files` with the line of each in a `sha256sum` list.
fn sums_of(files: &[(&str, &[u8])]) -> String {
    let line = |(name, data): &(&str, &[u8])| {
        let sum: String = Sha256::digest(data)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect();
        format!("{sum}  {name}\n")
    };
    files.iter().map(line).collect()
}

#[cfg(not(any(windows, target_os = "linux")))]
#[test]
fn elsewhere_an_install_says_that_there_is_no_core() {
    let root = std::env::temp_dir().join("moon-core-local-core-unsupported");
    let refused = install(&root, Package::File(Path::new("core.zip")), None, &[]);
    assert!(matches!(refused, Err(Error::Unsupported)));
    assert!(!root.exists());
}

/// The check `sha256sum --check` makes on a server, file by file, and nothing outside the folder.
#[test]
fn a_package_is_checked_by_the_sums_it_lists() {
    let scratch = tempfile::tempdir().unwrap();
    let dir = scratch.path();
    let files: [(&str, &[u8]); 2] = [("MoonBot", b"core"), ("lib/fonts.conf", b"fonts")];
    for (name, data) in files {
        std::fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
        std::fs::write(dir.join(name), data).unwrap();
    }
    let check = |list: &str| {
        std::fs::write(dir.join("SUMS"), list).unwrap();
        check_sums(dir, "SUMS")
    };
    let good = sums_of(&files);
    check(&good).unwrap();
    // The binary mark of `sha256sum -b` reads the same.
    check(&good.replace("  lib", " *lib")).unwrap();

    std::fs::write(dir.join("MoonBot"), b"cut").unwrap();
    assert!(matches!(check(&good), Err(Error::WrongChecksum)));
    std::fs::remove_file(dir.join("MoonBot")).unwrap();
    assert!(matches!(check(&good), Err(Error::BadPackage(_))));

    let outside = sums_of(&[("../MoonBot", b"core")]);
    assert!(matches!(check(&outside), Err(Error::BadPackage(_))));
    assert!(matches!(check(""), Err(Error::BadPackage(_))));
    assert!(matches!(
        check("not a sum  MoonBot"),
        Err(Error::BadPackage(_))
    ));
    std::fs::remove_file(dir.join("SUMS")).unwrap();
    assert!(matches!(check_sums(dir, "SUMS"), Err(Error::BadPackage(_))));
}

/// The version is two numbers: as text, `2.4` would pass for newer than `2.38`.
#[cfg(target_os = "linux")]
#[test]
fn glibc_is_compared_by_its_numbers() {
    for fit in ["2.38", "2.41", "3.0", "2.38.1"] {
        assert_eq!(glibc_unfit(Some(fit)), None, "{fit}");
    }
    for unfit in ["2.37", "2.4", "2", "glibc", ""] {
        assert_eq!(
            glibc_unfit(Some(unfit)),
            Some(Unfit::Glibc(Some(unfit.to_owned()))),
            "{unfit}"
        );
    }
    assert_eq!(glibc_unfit(None), Some(Unfit::Glibc(None)));
}

/// On Linux the package is the server's, so a package for these tests carries its sums.
#[cfg(any(windows, target_os = "linux"))]
mod here {
    use std::path::PathBuf;

    use super::*;
    use crate::config::target_from_key;

    /// `files` as a package file in `dir`, with the sums of its files where a package lists them.
    fn package(dir: &Path, files: &[(&str, &[u8])]) -> PathBuf {
        let sums = SUMS.map(|name| (name, sums_of(files)));
        let mut all = files.to_vec();
        if let Some((name, list)) = &sums {
            all.push((name, list.as_bytes()));
        }
        let path = dir.join("package.zip");
        std::fs::write(&path, zip_of(&all)).unwrap();
        path
    }

    /// Whether this computer runs the core at all: an install says why not, and nothing more is
    /// to be learnt here.
    fn fit() -> bool {
        match unfit() {
            None => true,
            Some(unfit) => {
                let scratch = tempfile::tempdir().unwrap();
                let refused = install(scratch.path(), Package::File(scratch.path()), None, &[]);
                assert!(matches!(refused, Err(Error::Unfit(found)) if found == unfit));
                false
            }
        }
    }

    /// `unpack` wraps the system's refusal in context; the named reasons must still be found.
    #[test]
    fn a_full_disk_is_told_from_a_bad_archive() {
        #[cfg(windows)]
        let full = std::io::Error::from_raw_os_error(112);
        #[cfg(not(windows))]
        let full = std::io::Error::from_raw_os_error(libc::ENOSPC);
        let full = anyhow::Error::new(full).context("write a.dll");
        assert!(matches!(unpack_error(full), Error::DiskFull));
        let cut = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::InvalidData));
        assert!(matches!(unpack_error(cut), Error::BadPackage(_)));
    }

    /// What keeps the user's own Moonbot out of reach: the same name in another folder is another
    /// program.
    #[test]
    fn a_program_is_known_by_its_folder() {
        let own = std::env::current_exe().unwrap();
        // Any process of this binary: the suite may run one for every test.
        assert!(sys::running(&own).is_some());
        let scratch = tempfile::tempdir().unwrap();
        let namesake = scratch.path().join(own.file_name().unwrap());
        std::fs::write(&namesake, b"x").unwrap();
        assert_eq!(sys::running(&namesake), None);
    }

    #[test]
    fn an_installed_core_is_found_again_with_its_key_waiting() {
        if !fit() {
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        let package = package(scratch.path(), &[(PROGRAM, b"x")]);
        let settings = zip_of(&[("BotConfig.bcfg", b"settings")]);

        let (first, key) = install(&root, Package::File(&package), Some(&settings), &[]).unwrap();
        let (second, _) = install(&root, Package::File(&package), None, &[]).unwrap();
        assert_eq!(installed(&root), [first.clone(), second.clone()]);
        // Both are stopped, so only the record of the first keeps its port from the second.
        assert_ne!(first.port(), second.port());

        let endpoint = target_from_key(&key, None).unwrap();
        assert_eq!(endpoint.port, first.port());
        assert!(!endpoint.localhost_fallback);
        assert_eq!(
            std::fs::read_to_string(first.dir().join(KEY_FILE)).unwrap(),
            *key
        );
        assert_eq!(
            std::fs::read(first.dir().join("BotConfig.bcfg")).unwrap(),
            b"settings"
        );
        assert_eq!(first.state().unwrap(), State::Stopped);
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let mode = |path: &Path| std::fs::metadata(path).unwrap().permissions().mode() & 0o777;
            // The folder holds exchange keys; the program has to run.
            assert_eq!(mode(first.dir()), 0o700);
            assert_eq!(mode(&first.exe()), 0o700);
        }

        let dir = first.dir().to_path_buf();
        first.uninstall().unwrap();
        assert!(!dir.exists());
        assert_eq!(installed(&root), [second]);
    }

    #[test]
    fn a_failed_install_leaves_nothing() {
        if !fit() {
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        // The shape of an archive that was packed with its folder.
        let nested = package(scratch.path(), &[(&format!("MoonBot/{PROGRAM}"), b"x")]);
        let refused = install(&root, Package::File(&nested), None, &[]);
        assert!(matches!(refused, Err(Error::BadPackage(_))));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_cut_off_install_is_replaced_and_a_foreign_folder_is_not() {
        if !fit() {
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        std::fs::create_dir_all(root.join("core-1")).unwrap();
        std::fs::write(root.join("core-1").join("BotConfig.bcfg"), b"mine").unwrap();
        std::fs::create_dir_all(root.join("core-2")).unwrap();
        std::fs::write(root.join("core-2").join(MARKER), br#"{"port":null}"#).unwrap();
        std::fs::write(root.join("core-2").join("half.dll"), b"x").unwrap();
        assert!(installed(&root).is_empty());

        let package = package(scratch.path(), &[(PROGRAM, b"x")]);
        let (core, _) = install(&root, Package::File(&package), None, &[]).unwrap();
        assert_eq!(core.dir(), root.join("core-2"));
        assert!(!core.dir().join("half.dll").exists());
        assert!(root.join("core-1").join("BotConfig.bcfg").exists());
    }

    #[test]
    fn a_moved_core_keeps_its_key() {
        if !fit() {
            return;
        }
        let scratch = tempfile::tempdir().unwrap();
        let package = package(scratch.path(), &[(PROGRAM, b"x")]);
        let (mut core, key) = install(scratch.path(), Package::File(&package), None, &[]).unwrap();
        let old_port = core.port();

        assert!(matches!(
            core.move_port("not a key", &[]),
            Err(Error::BadKey)
        ));
        let moved = core.move_port(&key, &[old_port + 1]).unwrap();
        // Neither its old port nor one the caller keeps for another core.
        assert!(core.port() != old_port && core.port() != old_port + 1);
        assert_eq!(open(core.dir()).unwrap(), core);
        assert_eq!(target_from_key(&moved, None).unwrap().port, core.port());
        let (before, after) = (
            ConnectionPacket::parse(&key).unwrap(),
            ConnectionPacket::parse(&moved).unwrap(),
        );
        assert!(before.same_key(&after));
        assert_eq!(
            std::fs::read_to_string(core.dir().join(KEY_FILE)).unwrap(),
            *moved
        );

        // The terminal could not save the new key: the old one leads to the core again.
        core.take_key(&key).unwrap();
        assert_eq!(open(core.dir()).unwrap().port(), old_port);
        let waiting = std::fs::read_to_string(core.dir().join(KEY_FILE)).unwrap();
        assert_eq!(ConnectionPacket::parse(&waiting).unwrap().port, old_port);
    }

    /// A port is seen with its owner, and a free one is offered elsewhere.
    #[test]
    fn a_port_is_seen_with_its_owner() {
        let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
        let port = socket.local_addr().unwrap().port();
        assert!(sys::udp_ports().unwrap().contains(&port));
        assert_eq!(port_owners(port).unwrap(), [std::process::id()]);
        drop(socket);
        assert!(port_owners(port).unwrap().is_empty());
    }

    /// The whole life of two real cores side by side. They run on the demo settings, in the
    /// emulator, and are stopped and deleted at the end.
    ///
    /// `MOON_LOCAL_CORE_PACKAGE` is a ZIP of the console core, `MOON_LOCAL_CORE_ROOT` a folder for
    /// the copies:
    ///
    /// ```text
    /// cargo test -p moon-core --target x86_64-pc-windows-msvc -- --ignored --exact --nocapture
    ///     local_core::tests::here::live_two_cores
    /// ```
    #[test]
    #[ignore = "starts two real cores"]
    fn live_two_cores() {
        let var = |name| PathBuf::from(std::env::var_os(name).expect(name));
        let (package, root) = (
            var("MOON_LOCAL_CORE_PACKAGE"),
            var("MOON_LOCAL_CORE_ROOT").join("live"),
        );
        let settings = std::fs::read("../moon-remote/remote/demo-settings.zip").unwrap();
        let step = |name: &str, began: Instant| println!("{name}: {:.1?}", began.elapsed());

        let began = Instant::now();
        let (mut a, key_a) = install(&root, Package::File(&package), Some(&settings), &[]).unwrap();
        step("install", began);
        let (b, key_b) = install(&root, Package::File(&package), Some(&settings), &[]).unwrap();
        let began = Instant::now();
        a.start().unwrap();
        step("a listens", began);
        assert!(!a.dir().join(KEY_FILE).exists());
        let began = Instant::now();
        b.start().unwrap();
        step("b listens", began);
        assert_eq!(a.state().unwrap(), State::Listening);
        // Another handle on the same folder starts no second process.
        open(a.dir()).unwrap().start().unwrap();

        for (core, key) in [(&a, &key_a), (&b, &key_b)] {
            let began = Instant::now();
            ready(core, key);
            step("a terminal is served", began);
            let owners = sys::udp_owners(core.port()).unwrap();
            println!(
                "{} has UDP {} by {owners:?}",
                core.dir().display(),
                core.port()
            );
        }
        let deletion = b.clone().uninstall();
        assert!(matches!(deletion, Err(Error::StillRunning)));

        let began = Instant::now();
        a.stop().unwrap();
        step("a stopped", began);
        assert_eq!(a.state().unwrap(), State::Stopped);
        assert_eq!(b.state().unwrap(), State::Listening);

        // The port goes to somebody else while the core is down.
        let squatter = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, a.port())).unwrap();
        assert!(matches!(a.start(), Err(Error::PortTaken(_))));
        let moved = a.move_port(&key_a, &[]).unwrap();
        a.start().unwrap();
        ready(&a, &moved);
        drop(squatter);

        for core in [a, b] {
            core.stop().unwrap();
            core.uninstall().unwrap();
        }
        assert!(installed(&root).is_empty());
    }

    /// Connect as the terminal does and wait until the core serves a client.
    fn ready(core: &LocalCore, key: &str) {
        use crate::core_move::strategies::client_config;
        use moon_strategy_ops::snapshot::connect;
        let config = client_config(key, "127.0.0.1", core.port(), None).unwrap();
        let client = connect(config, Duration::from_secs(90)).unwrap();
        let _ = client.disconnect();
        let _ = client.wait_finished();
    }
}

/// What Linux gives a core: its own session and folder, a stop it obeys, and no zombie after it.
#[cfg(target_os = "linux")]
mod linux {
    use std::os::fd::AsRawFd;
    use std::os::unix::fs::PermissionsExt;
    use std::path::PathBuf;

    use super::*;

    /// A shell script `body` at `dir/name`, ready to run.
    fn script(dir: &Path, name: &str, body: &str) -> PathBuf {
        let path = dir.join(name);
        std::fs::write(&path, format!("#!/bin/sh\n{body}\n")).unwrap();
        std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o700)).unwrap();
        path
    }

    #[test]
    fn a_core_starts_in_its_folder_and_session_and_is_reaped() {
        let scratch = tempfile::tempdir().unwrap();
        let dir = scratch.path();
        let exe = script(
            dir,
            PROGRAM,
            "pwd > cwd; umask > umask; echo \"$FONTCONFIG_FILE\" > fonts; \
             cut -d' ' -f6 /proc/$$/stat > session; echo $$ > pid; exit 7",
        );
        let process = sys::spawn(&exe).unwrap();
        assert_eq!(process.wait(Duration::from_secs(10)).unwrap(), Some(7));
        // Waited again, the same end.
        assert_eq!(process.wait(Duration::ZERO).unwrap(), Some(7));
        let read = |name: &str| std::fs::read_to_string(dir.join(name)).unwrap();
        assert_eq!(
            Path::new(read("cwd").trim()),
            std::fs::canonicalize(dir).unwrap()
        );
        assert_eq!(read("umask").trim(), "0077");
        assert_eq!(
            read("fonts").trim(),
            dir.join("lib/fonts.conf").to_str().unwrap()
        );
        // The leader of a session of its own.
        assert_eq!(read("session").trim(), process.pid().to_string());
        assert_eq!(read("pid").trim(), process.pid().to_string());
        // The reaping thread has taken it out of the process table.
        let gone = Instant::now() + Duration::from_secs(5);
        while Path::new(&format!("/proc/{}", process.pid())).exists() && Instant::now() < gone {
            std::thread::sleep(Duration::from_millis(10));
        }
        assert!(!Path::new(&format!("/proc/{}", process.pid())).exists());
    }

    /// A process this one did not start, as a core left by an earlier run, is stopped and seen
    /// ending all the same.
    #[test]
    fn a_stranger_is_asked_to_stop_and_seen_ending() {
        let mut sleeper = std::process::Command::new("sleep")
            .arg("30")
            .spawn()
            .unwrap();
        let process = sys::Process::open(sleeper.id()).unwrap();
        assert_eq!(process.wait(Duration::from_millis(50)).unwrap(), None);
        sys::ask_to_stop(process.pid()).unwrap();
        // Only its parent, here the test, learns its code.
        assert_eq!(process.wait(Duration::from_secs(10)).unwrap(), Some(0));
        assert!(sleeper.wait().unwrap().code().is_none());
        // Ended and reaped: nothing to open, nothing to signal.
        assert_eq!(
            sys::Process::open(sleeper.id()).err().map(|e| e.kind()),
            Some(std::io::ErrorKind::InvalidInput)
        );
        sys::ask_to_stop(sleeper.id()).unwrap();
    }

    /// What says that a core runs though the terminal cannot see its process: its lock.
    #[test]
    fn a_locked_file_is_held() {
        let scratch = tempfile::tempdir().unwrap();
        let path = scratch.path().join("lock.dat");
        assert!(!sys::held(&path));
        let file = std::fs::File::create(&path).unwrap();
        assert!(!sys::held(&path));
        // SAFETY: the descriptor is open while `file` lives.
        assert_eq!(
            unsafe { libc::flock(file.as_raw_fd(), libc::LOCK_EX | libc::LOCK_NB) },
            0
        );
        assert!(sys::held(&path));
        drop(file);
        assert!(!sys::held(&path));
    }
}
