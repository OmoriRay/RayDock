use std::ffi::{OsStr, OsString};
use windows::{
    core::{Owned, Result},
    Win32::{
        Foundation::ERROR_NO_MORE_FILES,
        System::Diagnostics::ToolHelp::{
            CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W,
            TH32CS_SNAPPROCESS,
        },
    },
};

const ARGUMENTS: &str = "WEBVIEW2_ADDITIONAL_BROWSER_ARGUMENTS";
const SOFTWARE_RENDERING: &str = "--disable-gpu";

fn is_rtss(executable: &str) -> bool {
    executable.eq_ignore_ascii_case("RTSS.exe")
        || executable.eq_ignore_ascii_case("RTSSHooksLoader64.exe")
        || executable.eq_ignore_ascii_case("RTSSHooksLoader.exe")
}

fn running_rtss() -> Result<bool> {
    let processes = unsafe { Owned::new(CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0)?) };
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    let mut next = unsafe { Process32FirstW(*processes, &mut entry) };
    while next.is_ok() {
        let name = entry
            .szExeFile
            .split(|&unit| unit == 0)
            .next()
            .unwrap_or_default();
        if is_rtss(&String::from_utf16_lossy(name)) {
            return Ok(true);
        }
        next = unsafe { Process32NextW(*processes, &mut entry) };
    }
    match next {
        Err(err) if err.code() != ERROR_NO_MORE_FILES.to_hresult() => Err(err),
        _ => Ok(false),
    }
}

fn compatibility_args(rtss: bool, current: &OsStr) -> Option<OsString> {
    if !rtss
        || current
            .to_string_lossy()
            .split_ascii_whitespace()
            .any(|arg| arg == SOFTWARE_RENDERING)
    {
        return None;
    }
    let mut arguments = current.to_os_string();
    if !arguments.is_empty() {
        arguments.push(" ");
    }
    arguments.push(SOFTWARE_RENDERING);
    Some(arguments)
}

pub struct StartupArguments(Option<OsString>);

impl StartupArguments {
    pub fn restore(self) {
        self.restore_with(
            |arguments| std::env::set_var(ARGUMENTS, arguments),
            || std::env::remove_var(ARGUMENTS),
        );
    }

    fn restore_with(self, set: impl FnOnce(OsString), remove: impl FnOnce()) {
        match self.0 {
            Some(arguments) => set(arguments),
            None => remove(),
        }
    }
}

pub fn configure_startup() -> Option<StartupArguments> {
    let rtss = match running_rtss() {
        Ok(rtss) => rtss,
        Err(err) => {
            eprintln!("无法检测 RTSS 进程：{err}");
            return None;
        }
    };
    let original = std::env::var_os(ARGUMENTS);
    let arguments = compatibility_args(rtss, original.as_deref().unwrap_or_default())?;
    // The shared WebView2 browser process needs the flag before the first window.
    std::env::set_var(ARGUMENTS, arguments);
    Some(StartupArguments(original))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rtss_detection_matches_the_overlay_and_its_loaders() {
        assert!(is_rtss("RtSs.ExE"));
        assert!(is_rtss("RTSSHooksLoader64.exe"));
        assert!(is_rtss("RTSSHooksLoader.exe"));
        assert!(!is_rtss("MSIAfterburner.exe"));
        assert!(!is_rtss("RTSSExample.exe"));
    }

    #[test]
    fn restore_preserves_unset_empty_and_custom_arguments() {
        StartupArguments(None).restore_with(|_| panic!("unexpected value"), || {});
        for original in ["", r#"--example="with spaces""#] {
            StartupArguments(Some(original.into())).restore_with(
                |arguments| assert_eq!(arguments, original),
                || panic!("unexpected removal"),
            );
        }
    }

    #[test]
    fn software_compatibility_is_conditional_and_preserves_existing_args() {
        assert_eq!(compatibility_args(false, OsStr::new("--example")), None);
        assert_eq!(
            compatibility_args(true, OsStr::new("")),
            Some(SOFTWARE_RENDERING.into())
        );
        assert_eq!(
            compatibility_args(true, OsStr::new(r#"--example="value with spaces""#)),
            Some(r#"--example="value with spaces" --disable-gpu"#.into())
        );
        assert_eq!(
            compatibility_args(true, OsStr::new("--example --disable-gpu")),
            None
        );
    }
}
