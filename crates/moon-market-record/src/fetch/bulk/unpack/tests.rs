use super::*;
use crate::fetch::bulk::tests::{gz, zip};

const TEXT: &str = "a,b\r\n1,2\n\n3,4";

fn read(format: ArchiveFormat, file: &[u8]) -> Result<Vec<String>, Halt> {
    let mut out = Vec::new();
    each_line(format, file, |line| {
        out.push(line.to_owned());
        Ok(())
    })?;
    Ok(out)
}

/// Every line comes, whatever ends it, and the last without an end.
#[test]
fn lines_come_clean_from_either_envelope() {
    let want = Ok(["a,b", "1,2", "3,4"].map(str::to_owned).to_vec());
    assert_eq!(read(ArchiveFormat::ZipCsv, &zip(TEXT)), want);
    assert_eq!(read(ArchiveFormat::GzCsv, &gz(TEXT)), want);
    // Several members in a row are one text.
    let both = [gz("a,b\n1,2\n"), gz("3,4\n")].concat();
    assert_eq!(read(ArchiveFormat::GzCsv, &both), want);
}

/// A file that is short or changed is never taken for whole.
#[test]
fn a_damaged_file_is_noticed() {
    let damaged = |format, file: &[u8]| matches!(read(format, file), Err(Halt::Damaged(_)));
    let whole = zip(TEXT);
    let entry = whole.windows(4).position(|w| w == b"PK\x01\x02").unwrap();
    let mut other_sum = whole.clone();
    other_sum[entry + 16] ^= 1;
    assert!(damaged(ArchiveFormat::ZipCsv, &other_sum));
    assert!(damaged(ArchiveFormat::ZipCsv, &whole[..entry]));
    assert!(damaged(ArchiveFormat::ZipCsv, &whole[..40]));
    assert!(damaged(
        ArchiveFormat::ZipCsv,
        b"<html>no such file here</html>"
    ));
    let whole = gz(TEXT);
    assert!(damaged(ArchiveFormat::GzCsv, &whole[..whole.len() - 4]));
    let mut other_sum = whole.clone();
    other_sum[whole.len() - 8] ^= 1;
    assert!(damaged(ArchiveFormat::GzCsv, &other_sum));
}

/// What stopped the reader comes out as itself, not as a fault of the file.
#[test]
fn a_halt_passes_through_the_unpacking() {
    struct Halted;
    impl Read for Halted {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            Err(std::io::Error::other(Halt::Refused("HTTP 404".into())))
        }
    }
    for (format, file) in [
        (ArchiveFormat::ZipCsv, zip(&TEXT.repeat(9))),
        (ArchiveFormat::GzCsv, gz(&TEXT.repeat(9))),
    ] {
        for cut in [0, 12, file.len() / 2] {
            let halted = each_line(format, file[..cut].chain(Halted), |_| Ok(()));
            assert_eq!(halted, Err(Halt::Refused("HTTP 404".into())), "{cut}");
        }
    }
}
