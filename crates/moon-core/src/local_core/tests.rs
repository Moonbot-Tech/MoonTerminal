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
    let socket = std::net::UdpSocket::bind((std::net::Ipv4Addr::LOCALHOST, 0)).unwrap();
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

/// What Windows gives a core: Moonbot's installer, whose signature decides whether it runs, and
/// the system's tools, whose command lines hold nothing of the terminal's but the port.
#[cfg(windows)]
mod windows {
    use super::super::*;

    /// A core is found by its folder's name, and only by the name the installer gives it: a folder
    /// a user named alike is not taken for one, and neither is port 0.
    #[test]
    fn a_core_folder_is_named_by_its_port() {
        let port = |name: &str| sys::port_of(std::ffi::OsStr::new(name));
        assert_eq!(port("MoonBotCore-5101"), Some(5101));
        for other in [
            "MoonBotCore-05101",
            "MoonBotCore-0",
            "MoonBotCore-70000",
            "MoonBotCore-5101 (2)",
            "moonbotcore-5101x",
            "MoonBot",
        ] {
            assert_eq!(port(other), None, "{other}");
        }
    }

    /// The deletion runs as an administrator: its script is fixed text and the port. Mutation:
    /// interpolate anything else (a folder from a record) and the check below fails.
    #[test]
    fn the_deletion_names_nothing_but_the_port() {
        let (a, b) = (sys::removal_script(5123), sys::removal_script(5177));
        assert_eq!(a.replace("5123", "PORT"), b.replace("5177", "PORT"));
        assert!(a.contains("'MoonBotCore-5123'"));
    }

    /// `-EncodedCommand` takes standard base64 of UTF-16LE: a wrong padding is a script PowerShell
    /// refuses, and the core stays.
    #[test]
    fn the_deletion_is_encoded_as_powershell_reads_it() {
        assert_eq!(sys::base64(b""), "");
        assert_eq!(sys::base64(b"f"), "Zg==");
        assert_eq!(sys::base64(b"fo"), "Zm8=");
        assert_eq!(sys::base64(b"foo"), "Zm9v");
        assert_eq!(sys::base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(sys::base64(&[0xfb, 0xff]), "+/8=");
    }

    /// Only Moonbot's own signature in the file lets the installer run: a system tool, whose
    /// signature sits in the system's catalog rather than in the file, is refused, and so is a
    /// file with no signature.
    #[test]
    fn only_moonbots_signature_lets_the_installer_run() {
        let tool = std::path::PathBuf::from(std::env::var_os("SystemRoot").unwrap())
            .join("System32")
            .join("sc.exe");
        assert!(!trust::signed_by_moonbot(&tool));
        let scratch = tempfile::tempdir().unwrap();
        let plain = scratch.path().join("CoreSetup.exe");
        std::fs::write(&plain, b"MZ not a program").unwrap();
        assert!(!trust::signed_by_moonbot(&plain));
    }

    /// Moonbot's own installer, where a copy of the published package was unpacked on this
    /// machine; nothing is run. Skipped where there is none.
    #[test]
    fn moonbots_installer_is_recognised_by_its_signature() {
        let Some(setup) = std::env::var_os("MOON_TEST_CORESETUP").map(std::path::PathBuf::from)
        else {
            return;
        };
        assert!(trust::signed_by_moonbot(&setup), "{}", setup.display());
    }

    /// A development package that is not there is told with the step and its path: the live
    /// failure of 18.12 said only "os error 2", and nothing named the call. Nothing is downloaded
    /// or run: the install stops at the package.
    #[test]
    fn a_missing_package_is_told_with_its_path() {
        let scratch = tempfile::tempdir().unwrap();
        let missing = scratch.path().join("MoonBot.zip");
        let refused = install(scratch.path(), Package::File(&missing), None, &[]);
        let Err(Error::Local(said)) = refused else {
            panic!("not a refusal of the system: {refused:?}");
        };
        assert!(said.contains("read the package file"), "{said}");
        assert!(said.contains(&missing.display().to_string()), "{said}");
    }

    /// A small in-memory core ZIP, optionally missing the installer like an incomplete release.
    fn core_zip(with_setup: bool) -> Vec<u8> {
        use std::io::Write;
        let mut writer = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
        let options = zip::write::SimpleFileOptions::default();
        writer.start_file("MoonBot.exe", options).unwrap();
        writer.write_all(b"core").unwrap();
        if with_setup {
            writer.start_file("CoreSetup.exe", options).unwrap();
            writer.write_all(b"setup").unwrap();
        }
        writer.finish().unwrap().into_inner()
    }

    /// The package must carry the installer; nothing else is taken out of it.
    #[test]
    fn the_installer_is_taken_out_of_the_package() {
        let zip = core_zip(true);
        assert_eq!(sys::setup_of(&zip).unwrap(), b"setup");
        let without = core_zip(false);
        assert!(matches!(sys::setup_of(&without), Err(Error::BadPackage(_))));
    }

    /// Retrying only HTTP errors would accept a page or a ZIP without the installer.
    #[test]
    fn the_test_zip_and_installer_come_from_the_first_usable_mirror() {
        let zip = core_zip(true);
        for failed in [
            Err(Error::Download("timed out".into())),
            Ok(b"<html>unavailable</html>".to_vec()),
            Ok(core_zip(false)),
        ] {
            let mut first = Some(failed);
            let result = sys::download_release_with("MoonBot-A6.zip", |url| match url {
                "https://api.moonbot.pro/files/win-core/MoonBot-A6.zip" => first.take().unwrap(),
                "https://api.moonbot.eu/files/win-core/MoonBot-A6.zip" => Ok(zip.clone()),
                _ => panic!("unexpected download: {url}"),
            });
            assert!(first.is_none());
            assert_eq!(result.unwrap(), (zip.clone(), b"setup".to_vec()));
        }
    }

    /// Exhaustion must return the download error without trying the stable archive.
    #[test]
    fn a_failed_test_download_never_substitutes_stable() {
        let mut attempts = 0;
        let result = sys::download_release_with("A7.zip", |url| {
            assert!(url.ends_with("/files/win-core/A7.zip"));
            attempts += 1;
            Err(Error::Download(format!("failure {attempts}")))
        });
        assert!(matches!(result, Err(Error::Download(reason)) if reason == "failure 4"));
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
            &["autostart", "off"][..],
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
