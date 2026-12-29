use std::io::Cursor;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

use ed25519_dalek::{Signer, SigningKey};

use super::*;

/// What Moonbot published on 2026-12-23, byte for byte.
const PUBLISHED: &[u8] = b"MoonBacktest 1 20261223014642\n\
MoonBacktest.dll 6440006 766444688fa0899b04b3b5ae875ceba532d5db7dc9e636d372a9e39de1dc6be8\n\
libMoonBacktest.so 10394128 b972dbe2cc137c2ccf6d168a9e3396e195e1025e74b753488da68a34350f50d4\n\
9bc05078d5911504becb8f8475d38bf3b74788155628213d5caf3dfcb1037c581455e829196f0f0ee571946be1628367aafdeb8c3107c5875df234ab9f74e00e\n";

/// What Moonbot published for Apple silicon on 2026-12-29, byte for byte: one file, not two.
const PUBLISHED_MAC: &[u8] = b"MoonBacktest 1 20261229200218\n\
libMoonBacktest.dylib 6211960 ffb77bbe685303a844f91e3447a5122f81c4f7085c585eb7b8743615af5f661f\n\
93e384f0e496ae296e9708b20acc08708ca684b52c2f426a9e83bd9ad8c4bf6333cfdab40bae26e337acb7bf634c1cc91e42289d8157dec2c2eebbf1860c6a00\n";

/// The signer of the builds these tests publish.
fn signer() -> SigningKey {
    SigningKey::from_bytes(&[7; 32])
}

/// Digits of some bytes.
fn digits(bytes: &[u8]) -> String {
    bytes.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// Sign the lines the way Moonbot does.
fn signed(body: &str) -> Vec<u8> {
    let signature = signer().sign(body.as_bytes());
    format!("{body}{}\n", digits(&signature.to_bytes())).into_bytes()
}

/// The two files of the channel Windows and Linux share.
const PAIR: &[&str] = &["MoonBacktest.dll", "libMoonBacktest.so"];

/// The one file of the channel Apple silicon has to itself.
const MAC: &[&str] = &["libMoonBacktest.dylib"];

/// The files this platform's own channel lists.
fn listed() -> &'static [&'static str] {
    if LIBRARY_FILE == Some(MAC[0]) {
        MAC
    } else {
        PAIR
    }
}

/// A description of one build whose files, all of the same bytes, go by these names.
fn description(build: &str, names: &[&str], file: &[u8]) -> Vec<u8> {
    let (size, sha) = (file.len(), digits(&Sha256::digest(file)));
    let mut body = format!("MoonBacktest 1 {build}\n");
    for name in names {
        body += &format!("{name} {size} {sha}\n");
    }
    signed(&body)
}

/// A server whose answers a test changes, counting the library files it gave out.
#[derive(Default)]
struct Server {
    manifest: Mutex<Vec<u8>>,
    file: Mutex<Vec<u8>>,
    downloads: AtomicUsize,
}

impl Server {
    /// Offer a build; `file` is what is served for it.
    fn offer(&self, build: &str, described: &[u8], file: &[u8]) {
        *self.manifest.lock().unwrap() = description(build, listed(), described);
        *self.file.lock().unwrap() = file.to_vec();
    }

    /// An installer in `dir` fed by this server.
    fn installer(self: &Arc<Self>, dir: &Path) -> Installer {
        let server = Arc::clone(self);
        Installer::with_channel(
            dir,
            signer().verifying_key().to_bytes(),
            Box::new(move |name| {
                let bytes = if name == MANIFEST_FILE {
                    server.manifest.lock().unwrap().clone()
                } else {
                    server.downloads.fetch_add(1, Ordering::Relaxed);
                    server.file.lock().unwrap().clone()
                };
                Ok(Box::new(Cursor::new(bytes)))
            }),
        )
    }
}

/// Every file under a build's directory, by name.
fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(dir)
        .into_iter()
        .flatten()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

const OLD: &str = "20260101000000";
const NEW: &str = "20260202000000";
const NEWER: &str = "20260303000000";

#[test]
fn moonbots_own_description_verifies_with_the_built_in_key() {
    let manifest = Manifest::verified(PUBLISHED, &PUBLISHER_KEY).expect("signed by Moonbot");
    assert_eq!(manifest.build.to_string(), "20261223014642");
    assert_eq!(manifest.file("MoonBacktest.dll").unwrap().size, 6_440_006);
    assert!(manifest.file("libMoonBacktest.dylib").is_none());

    let manifest = Manifest::verified(PUBLISHED_MAC, &PUBLISHER_KEY).expect("signed by Moonbot");
    assert_eq!(manifest.build.to_string(), "20261229200218");
    assert_eq!(
        manifest.file("libMoonBacktest.dylib").unwrap().size,
        6_211_960
    );

    // Blank lines after the signature are not signed and change nothing.
    let blank = [PUBLISHED_MAC, b"\n"].concat();
    assert_eq!(
        Manifest::verified(&blank, &PUBLISHER_KEY).unwrap(),
        manifest
    );
}

/// No CI job runs these tests on a Mac, so the one-file shape goes through an install here.
#[test]
fn a_channel_with_one_file_installs_like_the_one_with_two() {
    let Some(name) = LIBRARY_FILE else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::default());
    let installer = server.installer(dir.path());
    server.offer(NEW, b"library", b"library");
    *server.manifest.lock().unwrap() = description(NEW, &[name], b"library");
    let build = Build::parse(NEW).unwrap();
    assert!(matches!(installer.update(&|_| {}), Ok(Update::Installed(b)) if b == build));
    assert_eq!(installer.newest(), Some(build));
    assert!(matches!(installer.update(&|_| {}), Ok(Update::Current(b)) if b == build));
    assert_eq!(server.downloads.load(Ordering::Relaxed), 1);
}

#[test]
fn a_description_changed_anywhere_is_refused() {
    let other = signer().verifying_key().to_bytes();
    for (published, sha, forged) in [
        (PUBLISHED, "7664446", "7664447"),
        (PUBLISHED_MAC, "ffb77bb", "ffb77bc"),
    ] {
        let text = String::from_utf8(published.to_vec()).unwrap();
        // One digit of the hash; the line endings; a file line added; another key.
        let changed = text.replace(sha, forged);
        let crlf = text.replace('\n', "\r\n");
        let signature = text.trim_end().rfind('\n').unwrap() + 1;
        let mut longer = text.clone();
        longer.insert_str(signature, &format!("extra 1 {}\n", "0".repeat(64)));
        for raw in [&changed, &crlf, &longer] {
            assert_ne!(*raw, text);
            assert!(matches!(
                Manifest::verified(raw.as_bytes(), &PUBLISHER_KEY),
                Err(InstallError::Signature)
            ));
        }
        assert!(matches!(
            Manifest::verified(published, &other),
            Err(InstallError::Signature)
        ));
    }
}

#[test]
fn a_signed_description_of_another_shape_is_refused() {
    let key = signer().verifying_key().to_bytes();
    for body in [
        "MoonBacktest 2 20260101000000\na 1 00\nb 1 00\n",
        "MoonBacktest 1 2026\na 1 00\nb 1 00\n",
        "MoonBacktest 1 20260101000000\na 1 00\nb 1 00\n",
    ] {
        assert!(
            matches!(
                Manifest::verified(&signed(body), &key),
                Err(InstallError::Format(_))
            ),
            "{body}"
        );
    }
    for raw in [&b""[..], b"\n\n", b"\n\n\nnot a signature\n"] {
        assert!(matches!(
            Manifest::verified(raw, &key),
            Err(InstallError::Format(_))
        ));
    }
}

/// The platforms with a library run the rest; the others answer `Unsupported` to all of it.
#[test]
fn a_platform_without_a_library_says_so() {
    if LIBRARY_FILE.is_some() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let installer = Arc::new(Server::default()).installer(dir.path());
    assert!(matches!(
        installer.update(&|_| {}),
        Err(InstallError::Unsupported)
    ));
    assert!(matches!(installer.open(), Err(InstallError::Unsupported)));
}

#[test]
fn a_build_is_downloaded_once_and_repaired_when_damaged() {
    let Some(name) = LIBRARY_FILE else { return };
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::default());
    let installer = server.installer(dir.path());
    assert!(matches!(
        installer.newest_working(|_, _| Ok(())),
        Err(InstallError::NotInstalled)
    ));

    let library = vec![3; 200_000];
    server.offer(NEW, &library, &library);
    let seen = Mutex::new(Vec::new());
    let update = installer.update(&|step| seen.lock().unwrap().push(step));
    let build = Build::parse(NEW).unwrap();
    assert!(matches!(update, Ok(Update::Installed(b)) if b == build));
    let last = *seen.lock().unwrap().last().unwrap();
    assert_eq!((last.received, last.total), (200_000, 200_000));
    // The library's name stands on either side of the description's, by platform.
    let mut both = [name, MANIFEST_FILE];
    both.sort_unstable();
    assert_eq!(files(&dir.path().join(NEW)), both);

    assert!(matches!(
        installer.update(&|_| {}),
        Ok(Update::Current(b)) if b == build
    ));
    assert_eq!(server.downloads.load(Ordering::Relaxed), 1);

    // The same length, one byte off: only the hash tells.
    let path = dir.path().join(NEW).join(name);
    let mut damaged = library.clone();
    damaged[100_000] ^= 1;
    fs::write(&path, damaged).unwrap();
    assert!(matches!(
        installer.newest_working(|_, _| Ok(())),
        Err(InstallError::Damaged(_))
    ));
    assert!(matches!(
        installer.update(&|_| {}),
        Ok(Update::Installed(b)) if b == build
    ));
    assert_eq!(fs::read(&path).unwrap(), library);
}

#[test]
fn a_file_that_is_not_the_described_one_never_gets_its_name() {
    if LIBRARY_FILE.is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::default());
    let installer = server.installer(dir.path());
    // Too short, too long, and as long but different.
    for served in [&b"abc"[..], b"abcdef", b"abcdX"] {
        server.offer(NEW, b"abcde", served);
        assert!(matches!(
            installer.update(&|_| {}),
            Err(InstallError::Damaged(_))
        ));
        assert_eq!(files(&dir.path().join(NEW)), Vec::<String>::new());
    }
    // What a failed download leaves behind is not a build that failed to load.
    assert_eq!(installer.newest(), None);
    assert!(matches!(
        installer.newest_working(|_, _| Ok(())),
        Err(InstallError::NotInstalled)
    ));
}

#[test]
fn an_older_offer_leaves_the_newer_build_alone() {
    if LIBRARY_FILE.is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::default());
    let installer = server.installer(dir.path());
    server.offer(NEW, b"new", b"new");
    installer.update(&|_| {}).unwrap();
    server.offer(OLD, b"old", b"old");
    assert!(matches!(
        installer.update(&|_| {}),
        Err(InstallError::Older { .. })
    ));
    assert_eq!(installer.newest(), Build::parse(NEW));
}

#[test]
fn a_build_that_does_not_load_gives_way_to_the_one_before() {
    if LIBRARY_FILE.is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::default());
    let installer = server.installer(dir.path());
    for build in [OLD, NEW] {
        server.offer(build, build.as_bytes(), build.as_bytes());
        installer.update(&|_| {}).unwrap();
    }
    let newest = Build::parse(NEW).unwrap();
    let loaded = installer.newest_working(|path, build| {
        assert!(path.is_absolute(), "{}", path.display());
        if build == newest {
            return Err(InstallError::Load("refused".into()));
        }
        Ok(build)
    });
    assert_eq!(loaded.unwrap(), Build::parse(OLD).unwrap());
    // Nothing works: the newest build's own failure is the one to show.
    let failure =
        installer.newest_working::<()>(|_, build| Err(InstallError::Load(build.to_string())));
    assert!(matches!(failure, Err(InstallError::Load(build)) if build == NEW));
}

#[test]
fn the_build_that_worked_before_is_kept_and_the_others_go() {
    if LIBRARY_FILE.is_none() {
        return;
    }
    let dir = tempfile::tempdir().unwrap();
    let server = Arc::new(Server::default());
    let installer = server.installer(dir.path());
    let install = |build: &str| {
        server.offer(build, build.as_bytes(), build.as_bytes());
        installer.update(&|_| {}).unwrap();
    };
    install(OLD);
    installer.settle(Build::parse(OLD).unwrap());
    // Downloaded in the same session, so never loaded; then a newer one, and a restart.
    install(NEW);
    install(NEWER);
    installer.settle(Build::parse(NEWER).unwrap());
    assert_eq!(files(dir.path()), [OLD, NEWER, WORKING_FILE]);
    // Another start on the same build changes nothing.
    installer.settle(Build::parse(NEWER).unwrap());
    assert_eq!(files(dir.path()), [OLD, NEWER, WORKING_FILE]);
}
