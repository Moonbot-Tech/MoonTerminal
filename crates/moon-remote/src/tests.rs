use super::{Args, removals};

#[test]
fn cores_accepts_removals_but_never_sends_a_list() {
    let parse = |args: &str| {
        removals(&mut Args(
            args.split_whitespace().map(str::to_owned).collect(),
        ))
    };
    for args in [
        "--from-terminal --core 7",
        "--dummy 9:Example",
        "--remove 7 --core 9",
        "",
    ] {
        assert!(
            parse(args)
                .unwrap_err()
                .to_string()
                .contains("Station in MoonTerminal")
        );
    }
    assert!(parse("--remove not-a-number").is_err());
    assert_eq!(parse("--remove 7 --remove 9").unwrap(), [7, 9]);
}
