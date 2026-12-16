#[cfg(not(windows))]
#[test]
fn elsewhere_an_install_says_that_it_needs_windows() {
    use super::Error;
    use std::path::Path;

    let root = std::env::temp_dir().join("moon-core-local-core-unsupported");
    let refused = super::install(
        &root,
        super::Package::File(Path::new("core.zip")),
        None,
        &[],
    );
    assert!(matches!(refused, Err(Error::Unsupported)));
    assert!(!root.exists());
}

#[cfg(windows)]
mod windows {
    use std::io::Write;

    use super::super::*;
    use crate::config::target_from_key;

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

    /// `files` as a package file in `dir`.
    fn package(dir: &Path, files: &[(&str, &[u8])]) -> PathBuf {
        let path = dir.join("package.zip");
        std::fs::write(&path, zip_of(files)).unwrap();
        path
    }

    /// `unpack` wraps the system's refusal in context; the named reasons must still be found.
    #[test]
    fn a_full_disk_is_told_from_a_bad_archive() {
        let full =
            anyhow::Error::new(std::io::Error::from_raw_os_error(112)).context("write a.dll");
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
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        let package = package(scratch.path(), &[("MoonBot.exe", b"x")]);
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

        let dir = first.dir().to_path_buf();
        first.uninstall().unwrap();
        assert!(!dir.exists());
        assert_eq!(installed(&root), [second]);
    }

    #[test]
    fn a_failed_install_leaves_nothing() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        // The shape of an archive that was packed with its folder.
        let nested = package(scratch.path(), &[("MoonBot/MoonBot.exe", b"x")]);
        let refused = install(&root, Package::File(&nested), None, &[]);
        assert!(matches!(refused, Err(Error::BadPackage(_))));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    #[test]
    fn a_cut_off_install_is_replaced_and_a_foreign_folder_is_not() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        std::fs::create_dir_all(root.join("core-1")).unwrap();
        std::fs::write(root.join("core-1").join("BotConfig.bcfg"), b"mine").unwrap();
        std::fs::create_dir_all(root.join("core-2")).unwrap();
        std::fs::write(root.join("core-2").join(MARKER), br#"{"port":null}"#).unwrap();
        std::fs::write(root.join("core-2").join("half.dll"), b"x").unwrap();
        assert!(installed(&root).is_empty());

        let package = package(scratch.path(), &[("MoonBot.exe", b"x")]);
        let (core, _) = install(&root, Package::File(&package), None, &[]).unwrap();
        assert_eq!(core.dir(), root.join("core-2"));
        assert!(!core.dir().join("half.dll").exists());
        assert!(root.join("core-1").join("BotConfig.bcfg").exists());
    }

    #[test]
    fn a_moved_core_keeps_its_key() {
        let scratch = tempfile::tempdir().unwrap();
        let package = package(scratch.path(), &[("MoonBot.exe", b"x")]);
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

    /// The whole life of two real cores side by side. They run on the demo settings, in the
    /// emulator, and are stopped and deleted at the end.
    ///
    /// `MOON_LOCAL_CORE_PACKAGE` is a ZIP of the console core, `MOON_LOCAL_CORE_ROOT` a folder for
    /// the copies:
    ///
    /// ```text
    /// cargo test -p moon-core --target x86_64-pc-windows-msvc -- --ignored --exact --nocapture
    ///     local_core::tests::windows::live_two_cores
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
            let pid = sys::running(&core.exe()).unwrap();
            let ports = sys::udp_ports().unwrap();
            let ports: Vec<u16> = ports.iter().filter(|p| p.1 == pid).map(|p| p.0).collect();
            println!("{} has UDP {ports:?}", core.dir().display());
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
