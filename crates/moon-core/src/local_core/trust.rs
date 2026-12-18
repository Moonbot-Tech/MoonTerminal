//! Whether a program is Moonbot's: its Authenticode signature is valid and the certificate it was
//! signed with is Moonbot's company's. The Windows core's installer runs only after this says so.

use std::os::windows::ffi::OsStrExt;
use std::path::Path;

use windows_sys::Win32::Foundation::{HWND, INVALID_HANDLE_VALUE};
use windows_sys::Win32::Security::Cryptography::{
    CERT_NAME_SIMPLE_DISPLAY_TYPE, CertGetNameStringW,
};
use windows_sys::Win32::Security::WinTrust::{
    WINTRUST_ACTION_GENERIC_VERIFY_V2, WINTRUST_DATA, WINTRUST_DATA_0, WINTRUST_FILE_INFO,
    WTD_CACHE_ONLY_URL_RETRIEVAL, WTD_CHOICE_FILE, WTD_REVOKE_NONE, WTD_STATEACTION_CLOSE,
    WTD_STATEACTION_VERIFY, WTD_UI_NONE, WTHelperGetProvSignerFromChain,
    WTHelperProvDataFromStateData, WinVerifyTrust,
};

/// The subject the core's installer is signed by, as its certificate names it.
const SIGNER: &str = "Nova Moonbot Technologies";

/// Whether `file` carries a valid Authenticode signature by [`SIGNER`]. Revocation is not asked
/// online: Windows shows the same signer again in its administrator's prompt.
pub(super) fn signed_by_moonbot(file: &Path) -> bool {
    signer(file).is_some_and(|name| name == SIGNER)
}

/// The simple name of the certificate that validly signed `file`; `None` when the signature is
/// missing, broken or not trusted.
pub(super) fn signer(file: &Path) -> Option<String> {
    let path: Vec<u16> = file.as_os_str().encode_wide().chain(Some(0)).collect();
    let mut info = WINTRUST_FILE_INFO {
        cbStruct: size_of::<WINTRUST_FILE_INFO>() as u32,
        pcwszFilePath: path.as_ptr(),
        ..Default::default()
    };
    let mut data = WINTRUST_DATA {
        cbStruct: size_of::<WINTRUST_DATA>() as u32,
        dwUIChoice: WTD_UI_NONE,
        fdwRevocationChecks: WTD_REVOKE_NONE,
        dwUnionChoice: WTD_CHOICE_FILE,
        Anonymous: WINTRUST_DATA_0 { pFile: &mut info },
        dwStateAction: WTD_STATEACTION_VERIFY,
        dwProvFlags: WTD_CACHE_ONLY_URL_RETRIEVAL,
        ..Default::default()
    };
    let mut action = WINTRUST_ACTION_GENERIC_VERIFY_V2;
    // No window: nothing is shown. SAFETY: `data` and `info` are live and point at the
    // NUL-terminated `path`, which outlives both calls.
    let no_window = INVALID_HANDLE_VALUE as HWND;
    let verified = unsafe { WinVerifyTrust(no_window, &mut action, (&raw mut data).cast()) } == 0;
    // SAFETY: the state the verification left, read before it is closed below.
    let name = verified
        .then(|| unsafe { leaf_name(data.hWVTStateData) })
        .flatten();
    data.dwStateAction = WTD_STATEACTION_CLOSE;
    // SAFETY: as above; this frees the state.
    unsafe { WinVerifyTrust(no_window, &mut action, (&raw mut data).cast()) };
    name
}

/// The simple name of the signing certificate in a verification's `state`.
///
/// # Safety
/// `state` is the state of a successful `WTD_STATEACTION_VERIFY` that is not closed yet.
unsafe fn leaf_name(state: windows_sys::Win32::Foundation::HANDLE) -> Option<String> {
    // SAFETY: the caller's promise; every pointer is checked before it is read.
    unsafe {
        let provider = WTHelperProvDataFromStateData(state);
        if provider.is_null() {
            return None;
        }
        let signer = WTHelperGetProvSignerFromChain(provider, 0, 0, 0);
        if signer.is_null() || (*signer).csCertChain == 0 || (*signer).pasCertChain.is_null() {
            return None;
        }
        let cert = (*(*signer).pasCertChain).pCert;
        if cert.is_null() {
            return None;
        }
        let mut buffer = [0u16; 256];
        let length = CertGetNameStringW(
            cert,
            CERT_NAME_SIMPLE_DISPLAY_TYPE,
            0,
            std::ptr::null(),
            buffer.as_mut_ptr(),
            buffer.len() as u32,
        ) as usize;
        // The length counts the closing NUL; 1 is an empty name.
        (length > 1).then(|| String::from_utf16_lossy(&buffer[..length - 1]))
    }
}
