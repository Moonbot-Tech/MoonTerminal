use super::*;

#[test]
fn a_trial_is_told_from_a_skip_by_the_last_line() {
    // netplan apply prints to the same stdout before the script's answer.
    assert_eq!(
        Trial::parse("** (generate:42): WARNING **: something\nVPS_STATIC_TRIAL\n"),
        Trial::Pending
    );
    assert_eq!(
        Trial::parse("Static IPv4 skipped. Only Vultr is supported.\n"),
        Trial::Skipped("Static IPv4 skipped. Only Vultr is supported.".to_owned())
    );
}

#[test]
fn the_attempt_id_is_one_the_script_reads_as_a_uuid() {
    // uuid.UUID() takes 32 hex digits; two ids never repeat.
    let id = attempt_id().unwrap();
    assert_eq!(id.len(), 32);
    assert!(id.chars().all(|c| c.is_ascii_hexdigit()));
    assert_ne!(id, attempt_id().unwrap());
}
