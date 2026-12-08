mod com;
mod pipe_client;
mod standby;

use std::ffi::c_void;
use std::sync::atomic::{AtomicUsize, Ordering};
use windows::Win32::Foundation::{CLASS_E_CLASSNOTAVAILABLE, E_INVALIDARG, E_POINTER, HMODULE, S_FALSE, S_OK};
use windows::Win32::System::Com::IClassFactory;
use windows::Win32::System::LibraryLoader::GetModuleFileNameW;
use windows::Win32::System::Registry::{
    HKEY_LOCAL_MACHINE, KEY_WRITE, REG_OPTION_NON_VOLATILE, REG_SZ, RegCloseKey, RegCreateKeyExW,
    RegDeleteTreeW, RegSetValueExW,
};
use windows::Win32::System::SystemServices::DLL_PROCESS_ATTACH;
use windows::core::{GUID, HRESULT, Interface, PCWSTR};

pub static OBJECT_COUNT: AtomicUsize = AtomicUsize::new(0);
static mut MODULE_HANDLE: HMODULE = HMODULE(std::ptr::null_mut());

// {9D6B5E2A-4C1F-4A88-9F1E-3B2D7A1C8E01}
pub const CLSID_POCKETCAM_VCAM: GUID = GUID::from_u128(0x9d6b5e2a_4c1f_4a88_9f1e_3b2d7a1c8e01);
const CLSID_STR: &str = "{9D6B5E2A-4C1F-4A88-9F1E-3B2D7A1C8E01}";

#[unsafe(no_mangle)]
pub extern "system" fn DllMain(
    hinst_dll: HMODULE,
    fdw_reason: u32,
    _lpv_reserved: *mut c_void,
) -> i32 {
    if fdw_reason == DLL_PROCESS_ATTACH {
        unsafe {
            MODULE_HANDLE = hinst_dll;
        }
    }
    1
}

#[unsafe(no_mangle)]
pub extern "system" fn DllCanUnloadNow() -> HRESULT {
    if OBJECT_COUNT.load(Ordering::SeqCst) == 0 {
        S_OK
    } else {
        S_FALSE
    }
}

#[unsafe(no_mangle)]
pub unsafe extern "system" fn DllGetClassObject(
    rclsid: *const GUID,
    riid: *const GUID,
    ppv: *mut *mut c_void,
) -> HRESULT {
    if ppv.is_null() {
        return E_POINTER;
    }
    unsafe {
        *ppv = std::ptr::null_mut();
    }
    if rclsid.is_null() || riid.is_null() {
        return E_INVALIDARG;
    }
    let clsid = unsafe { *rclsid };
    if clsid != CLSID_POCKETCAM_VCAM {
        return CLASS_E_CLASSNOTAVAILABLE;
    }

    let factory: IClassFactory = com::PocketCamClassFactory::new().into();
    unsafe { factory.query(&*riid, ppv) }
}

#[unsafe(no_mangle)]
pub extern "system" fn DllRegisterServer() -> HRESULT {
    let mut path_buf = [0u16; 1024];
    let len = unsafe { GetModuleFileNameW(Some(MODULE_HANDLE), &mut path_buf) } as usize;
    if len == 0 {
        return HRESULT::from_thread();
    }
    let dll_path = &path_buf[..=len];

    let subkey: Vec<u16> = format!("SOFTWARE\\Classes\\CLSID\\{CLSID_STR}\0")
        .encode_utf16()
        .collect();
    let inproc_subkey: Vec<u16> = format!("SOFTWARE\\Classes\\CLSID\\{CLSID_STR}\\InprocServer32\0")
        .encode_utf16()
        .collect();
    let friendly: Vec<u16> = "PocketCam Virtual Camera Source\0".encode_utf16().collect();
    let threading: Vec<u16> = "Both\0".encode_utf16().collect();
    let tm_name: Vec<u16> = "ThreadingModel\0".encode_utf16().collect();

    unsafe {
        let mut hkey = Default::default();
        let err = RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(subkey.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey,
            None,
        );
        if err.is_err() {
            return err.to_hresult();
        }
        let _ = RegSetValueExW(
            hkey,
            PCWSTR::null(),
            Some(0),
            REG_SZ,
            Some(std::slice::from_raw_parts(
                friendly.as_ptr() as *const u8,
                friendly.len() * 2,
            )),
        );
        let _ = RegCloseKey(hkey);

        let mut hkey_inproc = Default::default();
        let err = RegCreateKeyExW(
            HKEY_LOCAL_MACHINE,
            PCWSTR(inproc_subkey.as_ptr()),
            Some(0),
            None,
            REG_OPTION_NON_VOLATILE,
            KEY_WRITE,
            None,
            &mut hkey_inproc,
            None,
        );
        if err.is_err() {
            return err.to_hresult();
        }
        let err_path = RegSetValueExW(
            hkey_inproc,
            PCWSTR::null(),
            Some(0),
            REG_SZ,
            Some(std::slice::from_raw_parts(
                dll_path.as_ptr() as *const u8,
                dll_path.len() * 2,
            )),
        );
        let err_tm = RegSetValueExW(
            hkey_inproc,
            PCWSTR(tm_name.as_ptr()),
            Some(0),
            REG_SZ,
            Some(std::slice::from_raw_parts(
                threading.as_ptr() as *const u8,
                threading.len() * 2,
            )),
        );
        let _ = RegCloseKey(hkey_inproc);

        if err_path.is_err() {
            return err_path.to_hresult();
        }
        if err_tm.is_err() {
            return err_tm.to_hresult();
        }
    }

    S_OK
}

#[unsafe(no_mangle)]
pub extern "system" fn DllUnregisterServer() -> HRESULT {
    let subkey: Vec<u16> = format!("SOFTWARE\\Classes\\CLSID\\{CLSID_STR}\0")
        .encode_utf16()
        .collect();
    unsafe {
        let err = RegDeleteTreeW(HKEY_LOCAL_MACHINE, PCWSTR(subkey.as_ptr()));
        if err.is_err() && err.0 != 2 {
            return err.to_hresult();
        }
    }
    S_OK
}
