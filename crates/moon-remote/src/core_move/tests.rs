use super::*;

#[test]
fn the_check_reports_what_the_server_has() {
    let out = "Installing: unzip\nCHECK_OS=Debian GNU/Linux 13 (trixie)\nCHECK_GLIBC=2.41\n\
               CHECK_MEM_TOTAL_MB=961\nCHECK_MEM_AVAILABLE_MB=540\nCHECK_UFW=active\n\
               CHECK_VULTR=1\nCHECK_OK\n";
    assert_eq!(
        ServerCheck::parse(out),
        ServerCheck {
            os: "Debian GNU/Linux 13 (trixie)".into(),
            glibc: "2.41".into(),
            mem_total_mb: 961,
            mem_available_mb: 540,
            ufw_active: true,
            egress: Default::default(),
            vultr: true,
        }
    );
}

/// Each `SWAP_*` line of an install step reads as what it says; no line is no swap needed.
#[test]
fn the_install_reports_its_swap() {
    let ok = "MOVE_DIRECTORY=/root/a\nMOVE_SERVICE=moonbot@root-a.service\n";
    assert_eq!(Swap::parse(ok), Swap::NotNeeded);
    assert_eq!(
        Swap::parse(&format!("SWAP_MADE=1024\n{ok}")),
        Swap::Made { mb: 1024 }
    );
    assert_eq!(
        Swap::parse(&format!("SWAP_NO_ROOM=2900\n{ok}")),
        Swap::NoRoom { free_mb: 2900 }
    );
    assert_eq!(
        Swap::parse("SWAP_FAILED=swapon: /swapfile: swapon failed: Invalid argument\n"),
        Swap::Failed("swapon: /swapfile: swapon failed: Invalid argument".into())
    );
}

/// Each `KEEPIP_*` line of an install step reads as what it says; no line is nothing to do. The
/// keys are the script's own (`ensure_keep_ip` in `moonbot-move.sh`): a rename on either side
/// would leave the wizard silent about an address it did or did not keep.
#[test]
fn the_install_reports_whether_it_kept_the_address() {
    let ok = "MOVE_DIRECTORY=/root/a\nMOVE_SERVICE=moonbot@root-a.service\n";
    assert_eq!(KeepIp::parse(ok), KeepIp::NotNeeded);
    assert_eq!(
        KeepIp::parse(&format!("SWAP_MADE=1024\nKEEPIP_MADE=enp1s0\n{ok}")),
        KeepIp::Made
    );
    assert_eq!(
        KeepIp::parse(&format!("KEEPIP_UNMANAGED=enp1s0\n{ok}")),
        KeepIp::Unmanaged
    );
    assert_eq!(
        KeepIp::parse("KEEPIP_FAILED=Failed to reload network settings: Access denied\n"),
        KeepIp::Failed("Failed to reload network settings: Access denied".into())
    );
}

/// A number that does not parse is never taken for a made swap.
#[test]
fn a_garbled_swap_line_is_a_failure_not_a_made_swap() {
    assert_eq!(
        Swap::parse("SWAP_MADE=lots\n"),
        Swap::Failed("SWAP_MADE=lots".into())
    );
}
