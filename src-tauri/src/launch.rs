use crate::{
    config::{Result, Shortcut},
    win32::{wide, ComApartment},
};
use std::{io::ErrorKind, os::windows::process::CommandExt, path::Path, process::Command};
use tauri::Url;
use windows::{
    core::{w, PCWSTR},
    Win32::{
        Foundation::{
            GetLastError, SetLastError, ERROR_CANCELLED, ERROR_DIRECTORY, ERROR_ELEVATION_REQUIRED,
            ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_SUCCESS,
        },
        UI::{
            Shell::{
                ShellExecuteExW, ShellExecuteW, SEE_MASK_FLAG_NO_UI, SEE_MASK_NOASYNC,
                SHELLEXECUTEINFOW,
            },
            WindowsAndMessaging::SW_SHOWNORMAL,
        },
    },
};

#[derive(PartialEq, Debug)]
enum Target<'a> {
    Url,
    Shell,
    Command,
    Shortcut,
    Executable(&'a Path),
    File,
}

fn target(path: &str) -> Result<Target<'_>> {
    if path.contains('\0') {
        return Err("目标中包含空字符。".into());
    }
    let file = Path::new(path);
    if file.is_absolute() {
        if file.is_dir() {
            return Ok(Target::File);
        }
        let extension = file
            .extension()
            .and_then(|ext| ext.to_str())
            .unwrap_or_default();
        return Ok(if extension.eq_ignore_ascii_case("lnk") {
            Target::Shortcut
        } else if extension.eq_ignore_ascii_case("exe") {
            Target::Executable(file.parent().expect("executable has a parent"))
        } else {
            Target::File
        });
    }
    if let Some((scheme, rest)) = path.split_once(':') {
        if scheme.eq_ignore_ascii_case("shell") && !rest.trim().is_empty()
            || scheme.len() > 1
                && !["http", "https", "file", "shell"]
                    .iter()
                    .any(|s| scheme.eq_ignore_ascii_case(s))
                && Url::parse(path).is_ok()
        {
            return Ok(Target::Shell);
        }
    }
    if resolve_command(path).is_some() {
        return Ok(Target::Command);
    }
    if Url::parse(path)
        .is_ok_and(|url| matches!(url.scheme(), "http" | "https") && url.host().is_some())
    {
        return Ok(Target::Url);
    }
    Err("请输入 Windows 绝对路径、可执行命令、Shell 入口或有效网址。".into())
}

pub fn resolve_command(name: &str) -> Option<std::path::PathBuf> {
    let path = Path::new(name);
    if path.file_name()? != path.as_os_str() || !path.extension()?.eq_ignore_ascii_case("exe") {
        return None;
    }
    let windows = std::path::PathBuf::from(std::env::var_os("SystemRoot")?);
    [windows.join("System32"), windows]
        .into_iter()
        .chain(std::env::split_paths(
            &std::env::var_os("PATH").unwrap_or_default(),
        ))
        .filter(|dir| dir.is_absolute())
        .map(|dir| dir.join(name))
        .find(|candidate| candidate.is_file())
}

pub fn is_shell_target(path: &str) -> bool {
    matches!(target(path), Ok(Target::Shell | Target::Command))
}

pub fn is_url(path: &str) -> bool {
    target(path).is_ok_and(|target| target == Target::Url)
}

pub fn validate(path: &str, working_dir: &str, args: &str) -> Result<()> {
    validate_target(path, working_dir, args).map(|_| ())
}

fn validate_target<'a>(path: &'a str, working_dir: &str, args: &str) -> Result<Target<'a>> {
    let kind = target(path)?;
    if working_dir.contains('\0') || args.contains('\0') {
        return Err("工作目录或启动参数中包含空字符。".into());
    }
    if !working_dir.is_empty()
        && (matches!(kind, Target::Url | Target::Shell)
            || kind == Target::Shortcut
            || !Path::new(working_dir).is_absolute())
    {
        return Err("直接指向文件时，工作目录须使用文件夹的绝对路径。".into());
    }
    if !args.is_empty() && matches!(kind, Target::Url | Target::Shell | Target::Shortcut) {
        return Err("快捷方式文件和网址使用各自的启动参数。".into());
    }
    Ok(kind)
}

pub fn can_elevate(path: &str) -> bool {
    matches!(
        target(path),
        Ok(Target::Executable(_) | Target::Shortcut | Target::Command | Target::Shell)
    )
}

pub fn open_target_location(target: &str) -> Result<()> {
    let command = resolve_command(target);
    let path = command.as_deref().unwrap_or_else(|| Path::new(target));
    if !path.is_absolute() || target.contains('"') || target.contains('\0') {
        return Err("无法在文件资源管理器中定位此目标。".into());
    }
    if !path.try_exists()? {
        return Err("目标文件或文件夹不存在，请检查路径。".into());
    }
    Command::new("explorer.exe")
        .raw_arg(format!(r#"/select,"{}""#, path.display()))
        .spawn()?;
    Ok(())
}

pub fn launch_item_as_admin(item: &Shortcut) -> Result<()> {
    let kind = validate_target(&item.path, &item.working_dir, &item.args)?;
    let directory = match kind {
        Target::Executable(parent) if item.working_dir.is_empty() => Some(parent),
        Target::Executable(_) => Some(Path::new(&item.working_dir)),
        Target::Command => (!item.working_dir.is_empty()).then(|| Path::new(&item.working_dir)),
        Target::Shortcut | Target::Shell => None,
        _ => return Err("仅可提升本地程序或快捷方式的权限。".into()),
    };
    shell_execute(item, directory, w!("runas"))
}

fn shell_execute(item: &Shortcut, directory: Option<&Path>, verb: PCWSTR) -> Result<()> {
    let resolved = resolve_command(&item.path);
    execute_path(
        resolved.as_deref().unwrap_or(Path::new(&item.path)),
        &item.args,
        directory,
        verb,
    )
}

pub fn open_system_action(target: &str) -> Result<()> {
    let path = if target.starts_with("ms-settings:") {
        std::path::PathBuf::from(target)
    } else {
        std::path::PathBuf::from(std::env::var("SystemRoot")?)
            .join("System32")
            .join(target)
    };
    execute_path(&path, "", None, w!("open"))
}

pub const RECYCLE_BIN: &str = "shell:::{645FF040-5081-101B-9F08-00AA002F954E}";

pub fn bin_has_items() -> Result<bool> {
    use windows::Win32::UI::Shell::{SHQueryRecycleBinW, SHQUERYRBINFO};
    let mut info = SHQUERYRBINFO {
        cbSize: std::mem::size_of::<SHQUERYRBINFO>() as u32,
        ..Default::default()
    };
    unsafe {
        SHQueryRecycleBinW(PCWSTR::null(), &mut info)?;
    }
    Ok(info.i64NumItems > 0)
}

pub fn empty_bin(owner: isize) -> Result<()> {
    let _apartment = ComApartment::initialize()?;
    unsafe {
        windows::Win32::UI::Shell::SHEmptyRecycleBinW(
            Some(windows::Win32::Foundation::HWND(owner as _)),
            PCWSTR::null(),
            0,
        )?;
    }
    Ok(())
}

const MISSING_TARGET: &str = "目标文件或目录不存在，可能已被移动或删除。";

fn execute_path(path: &Path, args: &str, directory: Option<&Path>, verb: PCWSTR) -> Result<()> {
    let _apartment = ComApartment::initialize()?;
    let local = path.is_absolute();
    let path = wide(path);
    let args = (!args.is_empty()).then(|| wide(args));
    let directory = directory.map(wide);
    unsafe {
        SetLastError(ERROR_SUCCESS);
        let result = ShellExecuteW(
            None,
            verb,
            PCWSTR(path.as_ptr()),
            args.as_ref().map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            directory
                .as_ref()
                .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
            SW_SHOWNORMAL,
        );
        if result.0 as isize <= 32 {
            let error = GetLastError();
            if error != ERROR_SUCCESS {
                return shell_result(
                    Err(windows::core::Error::from_hresult(error.to_hresult())),
                    local,
                );
            }
            if local && matches!(result.0 as isize, 2 | 3) {
                return Err(MISSING_TARGET.into());
            }
            return Err(format!("无法启动目标（Shell 错误 {}）。", result.0 as isize).into());
        }
    }
    Ok(())
}

pub fn launch(item: &Shortcut) -> Result<()> {
    if item.run_as_admin {
        return launch_item_as_admin(item);
    }
    let kind = validate_target(&item.path, &item.working_dir, &item.args)?;
    let file = Path::new(&item.path);
    let working_dir = (!item.working_dir.is_empty()).then(|| Path::new(&item.working_dir));
    if let Target::Executable(parent) = kind {
        let directory = working_dir.unwrap_or(parent);
        let mut command = Command::new(&item.path);
        command.current_dir(directory);
        if !item.args.is_empty() {
            command.raw_arg(&item.args);
        }
        return match command.spawn() {
            Ok(_) => Ok(()),
            Err(err) if err.raw_os_error() == Some(ERROR_ELEVATION_REQUIRED.0 as i32) => {
                launch_via_shell(item, Some(directory), w!("runas"))
            }
            Err(err)
                if err.kind() == ErrorKind::NotFound
                    || err.raw_os_error() == Some(ERROR_DIRECTORY.0 as i32) =>
            {
                Err(MISSING_TARGET.into())
            }
            Err(err) => Err(err.into()),
        };
    }
    if matches!(kind, Target::Shell | Target::Command) {
        return shell_execute(item, working_dir, w!("open"));
    }
    if kind != Target::Url && !file.try_exists()? {
        return Err(MISSING_TARGET.into());
    }
    launch_via_shell(item, working_dir, PCWSTR::null())
}

fn launch_via_shell(item: &Shortcut, directory: Option<&Path>, verb: PCWSTR) -> Result<()> {
    let directory = directory.map(wide);
    let params = (!item.args.is_empty()).then(|| wide(&item.args));
    let source = wide(&item.path);
    let mut info = SHELLEXECUTEINFOW {
        cbSize: std::mem::size_of::<SHELLEXECUTEINFOW>() as u32,
        // The background worker has no message loop to finish a DDE conversation.
        fMask: SEE_MASK_FLAG_NO_UI | SEE_MASK_NOASYNC,
        lpVerb: verb,
        lpFile: PCWSTR(source.as_ptr()),
        lpDirectory: directory
            .as_ref()
            .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
        lpParameters: params
            .as_ref()
            .map_or(PCWSTR::null(), |s| PCWSTR(s.as_ptr())),
        nShow: SW_SHOWNORMAL.0,
        ..Default::default()
    };
    let _apartment = ComApartment::initialize()?;
    shell_result(
        unsafe { ShellExecuteExW(&mut info) },
        Path::new(&item.path).is_absolute(),
    )
}

fn shell_result(result: windows::core::Result<()>, local: bool) -> Result<()> {
    match result {
        Ok(()) => Ok(()),
        Err(err) if err.code() == ERROR_CANCELLED.to_hresult() => Ok(()),
        Err(err)
            if local
                && [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY]
                    .iter()
                    .any(|code| err.code() == code.to_hresult()) =>
        {
            Err(MISSING_TARGET.into())
        }
        Err(err) => Err(err.into()),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn deleted_executable_and_parent_report_a_missing_target() -> Result<()> {
        let dir = tempfile::tempdir()?;
        for path in [
            dir.path().join("missing.exe"),
            dir.path().join("gone/app.exe"),
        ] {
            let item = serde_json::from_value(serde_json::json!({
                "name": "Missing", "path": path, "workingDir": "", "args": ""
            }))?;
            assert_eq!(launch(&item).unwrap_err().to_string(), MISSING_TARGET);
        }
        Ok(())
    }

    #[test]
    fn shell_cancellation_is_silent_but_other_failures_propagate() {
        let failure = |code: windows::Win32::Foundation::WIN32_ERROR| {
            Err(windows::core::Error::from_hresult(code.to_hresult()))
        };
        assert!(shell_result(failure(ERROR_CANCELLED), true).is_ok());
        assert!(shell_result(failure(ERROR_ELEVATION_REQUIRED), true).is_err());
        for code in [ERROR_FILE_NOT_FOUND, ERROR_PATH_NOT_FOUND, ERROR_DIRECTORY] {
            assert_eq!(
                shell_result(failure(code), true).unwrap_err().to_string(),
                MISSING_TARGET
            );
            assert_ne!(
                shell_result(failure(code), false).unwrap_err().to_string(),
                MISSING_TARGET
            );
        }
    }

    #[test]
    fn classifies_shell_shortcuts_urls_and_executable_parents() -> Result<()> {
        assert_eq!(
            target(r"D:\Tools\APP.EXE")?,
            Target::Executable(Path::new(r"D:\Tools"))
        );
        assert_eq!(target(r"D:\Pinned\App.LNK")?, Target::Shortcut);
        assert_eq!(target("https://example.com")?, Target::Url);
        assert!(target("file:///C:/Windows/explorer.exe").is_err());
        for path in [
            r"shell:AppsFolder\Vendor.App!App",
            "shell:Downloads",
            "shell:::{20D04FE0-3AEA-1069-A2D8-08002B30309D}",
            "ms-settings:",
            "ms-screenclip:",
        ] {
            assert_eq!(validate_target(path, "", "")?, Target::Shell);
            assert!(can_elevate(path));
            assert!(validate(path, r"C:\Windows", "").is_err());
        }
        for command in [
            "calc.exe",
            "notepad.exe",
            "explorer.exe",
            "taskmgr.exe",
            "cmd.exe",
        ] {
            assert_eq!(target(command)?, Target::Command);
        }
        assert!(target("program.exe").is_err());
        assert!(validate(r"D:\Pinned\App.LNK", r"D:\Tools", "--foo").is_err());
        Ok(())
    }
}
