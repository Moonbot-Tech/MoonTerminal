use super::gpu_total;
use windows_sys::Win32::System::Performance::{
    PDH_CSTATUS_INVALID_DATA as INVALID, PDH_CSTATUS_NEW_DATA as NEW,
    PDH_CSTATUS_VALID_DATA as VALID, PDH_FMT_COUNTERVALUE, PDH_FMT_COUNTERVALUE_0,
};

#[test]
fn idle_gpu_engines_are_a_real_zero_sample() {
    let sample = |status, value| PDH_FMT_COUNTERVALUE {
        CStatus: status,
        Anonymous: PDH_FMT_COUNTERVALUE_0 { doubleValue: value },
    };
    assert_eq!(
        gpu_total([sample(VALID, 8.), sample(NEW, 14.)].iter()),
        Some(22.)
    );
    assert_eq!(gpu_total([sample(NEW, 0.)].iter()), Some(0.));
    assert_eq!(gpu_total([sample(INVALID, 33.)].iter()), None);
    assert_eq!(gpu_total(std::iter::empty()), None);
    assert_eq!(gpu_total([sample(VALID, 0.)].iter()), Some(0.));
    assert_eq!(
        gpu_total([sample(NEW, 70.), sample(VALID, 60.)].iter()),
        Some(100.)
    );
}
