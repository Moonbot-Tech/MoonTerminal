use super::*;

#[cfg(not(any(windows, target_os = "linux")))]
#[test]
fn elsewhere_an_install_says_that_there_is_no_core() {
    let root = std::env::temp_dir().join("moon-core-local-core-unsupported");
    let refused = install(&root, Package::File(Path::new("core.zip")), None, &[]);
    assert!(matches!(refused, Err(Error::Unsupported)));
    assert!(!root.exists());
}

/// What a run that ended says: the settings refused, the program not run, or just the code.
#[test]
fn an_ended_run_is_told_by_its_code() {
    assert!(matches!(ended(EXIT_CONFIG), Error::ConfigRefused));
    assert!(matches!(ended(1), Error::Exited(1)));
    if let Some(exec) = sys::EXIT_EXEC {
        assert!(matches!(ended(exec), Error::Blocked(_)));
    }
}

/// A port is seen with its owner: the same process, not just the port.
#[cfg(any(windows, target_os = "linux"))]
#[test]
fn a_port_is_seen_with_its_owner() {
    let socket = std::net::UdpSocket::bind((Ipv4Addr::LOCALHOST, 0)).unwrap();
    let port = socket.local_addr().unwrap().port();
    assert!(sys::udp_ports().unwrap().contains(&port));
    let own = Some(std::process::id());
    assert_eq!(sys::port_holder(port, own).unwrap(), Holder::Core);
    assert_eq!(sys::port_holder(port, None).unwrap(), Holder::Other);
    drop(socket);
    assert_eq!(sys::port_holder(port, own).unwrap(), Holder::Free);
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

/// The files of a Windows core, which the administrator's half makes; the service is the system's
/// and is not made here.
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
        assert!(matches!(files::unpack_error(full), Error::DiskFull));
        let cut = anyhow::Error::new(std::io::Error::from(std::io::ErrorKind::InvalidData));
        assert!(matches!(files::unpack_error(cut), Error::BadPackage(_)));
    }

    #[test]
    fn an_installed_core_is_found_again_with_its_key_waiting() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        let package = package(scratch.path(), &[(PROGRAM, b"x")]);
        let settings = zip_of(&[("BotConfig.bcfg", b"settings")]);

        let (first, key) =
            install_files(&root, Package::File(&package), Some(&settings), &[]).unwrap();
        let (second, _) = install_files(&root, Package::File(&package), None, &[]).unwrap();
        assert_eq!(installed(&root), [first.clone(), second.clone()]);
        // Neither runs, so only the record of the first keeps its port from the second.
        assert_ne!(first.port(), second.port());

        let endpoint = target_from_key(&key, None).unwrap();
        assert_eq!(endpoint.port, first.port());
        assert!(!endpoint.localhost_fallback);
        assert_eq!(
            std::fs::read_to_string(first.dir().join(files::KEY_FILE)).unwrap(),
            *key
        );
        assert_eq!(
            std::fs::read(first.dir().join("BotConfig.bcfg")).unwrap(),
            b"settings"
        );
        // No service was made for it: a stopped core, as one whose install was cut off.
        assert_eq!(first.state().unwrap(), State::Stopped);

        let dir = first.dir().to_path_buf();
        remove_files(&dir).unwrap();
        assert!(!dir.exists());
        assert_eq!(installed(&root), [second]);
    }

    #[test]
    fn a_failed_install_leaves_nothing() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path().join("cores");
        // The shape of an archive that was packed with its folder.
        let nested = package(scratch.path(), &[("MoonBot/MoonBot.exe", b"x")]);
        let refused = install_files(&root, Package::File(&nested), None, &[]);
        assert!(matches!(refused, Err(Error::BadPackage(_))));
        assert_eq!(std::fs::read_dir(&root).unwrap().count(), 0);
    }

    /// Nothing would check a download without its SHA-256: it is refused before it is fetched.
    #[test]
    fn a_download_needs_its_checksum() {
        let scratch = tempfile::tempdir().unwrap();
        let unchecked = Package::Url {
            url: "https://example.invalid/MoonBot.zip",
            sha256: None,
        };
        let refused = install_files(scratch.path(), unchecked, None, &[]);
        assert!(matches!(refused, Err(Error::WrongChecksum)));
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

        let package = package(scratch.path(), &[(PROGRAM, b"x")]);
        let (core, _) = install_files(&root, Package::File(&package), None, &[]).unwrap();
        assert_eq!(core.dir(), root.join("core-2"));
        assert!(!core.dir().join("half.dll").exists());
        assert!(root.join("core-1").join("BotConfig.bcfg").exists());
    }

    /// A new key leads to its port, and the core is found there afterwards.
    #[test]
    fn a_new_key_moves_the_core() {
        let scratch = tempfile::tempdir().unwrap();
        let package = package(scratch.path(), &[(PROGRAM, b"x")]);
        let (core, key) =
            install_files(scratch.path(), Package::File(&package), None, &[]).unwrap();
        let packet = ConnectionPacket::parse(&key).unwrap();
        let moved = export(&packet.with_endpoint(Ipv4Addr::LOCALHOST, core.port() + 1)).unwrap();
        write_key(core.dir(), &moved).unwrap();
        assert_eq!(open(core.dir()).unwrap().port(), core.port() + 1);
        assert_eq!(
            std::fs::read_to_string(core.dir().join(files::KEY_FILE)).unwrap(),
            *moved
        );
        assert!(matches!(
            write_key(core.dir(), "not a key"),
            Err(Error::BadKey)
        ));
    }
}

/// What Linux gives a core: the unit the server's script makes for its folder, and the terminal's
/// own record of it.
#[cfg(target_os = "linux")]
mod linux {
    use super::super::*;

    /// As `systemd-escape --path --template=moonbot@.service` names them, which the server's script
    /// uses: a unit named otherwise would be another, never-started one.
    #[test]
    fn a_folder_has_the_unit_the_script_gives_it() {
        let unit = |dir: &str| sys::unit(Path::new(dir)).unwrap();
        assert_eq!(unit("/root/mbcore"), "moonbot@root-mbcore.service");
        assert_eq!(unit("/root/mbcore-2"), "moonbot@root-mbcore\\x2d2.service");
        assert_eq!(
            unit("/opt/my core/x.y"),
            "moonbot@opt-my\\x20core-x.y.service"
        );
        assert_eq!(unit("/.hidden/a"), "moonbot@\\x2ehidden-a.service");
    }

    /// The record names the folder, and the record is the user's: root acts on nothing outside its
    /// own home, where no other user can lay a link. Refused before anything else happens, so the
    /// shell runs here without root.
    #[test]
    fn the_root_half_refuses_a_folder_of_the_user() {
        let scratch = tempfile::tempdir().unwrap();
        let planted = scratch.path().join("core");
        std::fs::create_dir(&planted).unwrap();
        std::fs::write(planted.join(".moonterminal-move"), "5101\n").unwrap();
        for step in [
            &["key", "5102"][..],
            &["autostart", "on"][..],
            &["uninstall"][..],
        ] {
            let output = std::process::Command::new("/bin/sh")
                .args(["-c", sys::ADMIN, "moonterminal-core", sys::SCRIPT, step[0]])
                .arg(&planted)
                .args(&step[1..])
                .stdin(std::process::Stdio::null())
                .output()
                .unwrap();
            assert_eq!(output.status.code(), Some(1), "{step:?}");
            let said = String::from_utf8_lossy(&output.stderr);
            assert!(
                said.contains("is not a core of the terminal"),
                "{step:?}: {said}"
            );
        }
        assert!(planted.join(".moonterminal-move").exists());
    }

    /// The core's folder is root's: the terminal finds its cores by its own records.
    #[test]
    fn a_recorded_core_is_found_again() {
        let scratch = tempfile::tempdir().unwrap();
        let root = scratch.path();
        let core = LocalCore {
            dir: PathBuf::from("/root/mbcore"),
            port: 5101,
        };
        sys::record(root, &core).unwrap();
        assert_eq!(installed(root), std::slice::from_ref(&core));
        let moved = LocalCore { port: 5102, ..core };
        sys::record(root, &moved).unwrap();
        assert_eq!(installed(root), [moved]);
    }
}
