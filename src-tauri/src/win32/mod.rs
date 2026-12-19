pub mod autohide;
pub mod dock_hit;
pub mod file_drop;
mod fullscreen;
pub mod menu_owner;
pub mod positioning;
pub mod webview;

use std::{ffi::OsStr, os::windows::ffi::OsStrExt};
use windows::Win32::System::Com::{CoInitializeEx, CoUninitialize, COINIT_APARTMENTTHREADED};

pub fn wide(value: impl AsRef<OsStr>) -> Vec<u16> {
    value.as_ref().encode_wide().chain(Some(0)).collect()
}

pub fn build_single_instance(
    builder: tauri::Builder<tauri::Wry>,
    context: tauri::Context<tauri::Wry>,
) -> crate::config::Result<tauri::App> {
    use windows::{
        core::{Owned, PCWSTR},
        Win32::{
            Foundation::{WAIT_ABANDONED, WAIT_OBJECT_0},
            System::Threading::{CreateMutexW, ReleaseMutex, WaitForSingleObject, INFINITE},
        },
    };
    // The single-instance plugin creates its mutex before its notification HWND.
    // Serialize plugin initialization so a simultaneous launch cannot miss that HWND.
    let name = wide(format!("Local\\{}.startup", context.config().identifier));
    let mutex = unsafe { Owned::new(CreateMutexW(None, false, PCWSTR(name.as_ptr()))?) };
    match unsafe { WaitForSingleObject(*mutex, INFINITE) } {
        WAIT_OBJECT_0 | WAIT_ABANDONED => (),
        _ => return Err(std::io::Error::last_os_error().into()),
    }
    let app = builder.build(context);
    unsafe {
        ReleaseMutex(*mutex)?;
    }
    Ok(app?)
}

pub struct ComApartment;

impl ComApartment {
    pub fn initialize() -> windows::core::Result<Self> {
        unsafe {
            CoInitializeEx(None, COINIT_APARTMENTTHREADED).ok()?;
        }
        Ok(Self)
    }
}

impl Drop for ComApartment {
    fn drop(&mut self) {
        unsafe {
            CoUninitialize();
        }
    }
}
