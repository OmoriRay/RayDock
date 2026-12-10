//! WebView2 owns external drag handling, including replacement renderer windows.
//! DOM File objects retain the OS paths that are unavailable to JavaScript.
use crate::config::Result;
use std::path::PathBuf;
use tauri::{Manager, WebviewWindow};
use uuid::Uuid;
use webview2_com::{
    take_pwstr,
    Microsoft::Web::WebView2::Win32::{
        ICoreWebView2Controller4, ICoreWebView2File, ICoreWebView2WebMessageReceivedEventArgs,
        ICoreWebView2WebMessageReceivedEventArgs2,
    },
    WebMessageReceivedEventHandler,
};
use windows_core::{Interface, PWSTR};

pub fn install(window: WebviewWindow) -> Result<()> {
    let app = window.app_handle().clone();
    let (installed, result) = std::sync::mpsc::channel();
    let origin = if tauri::is_dev() {
        app.config()
            .build
            .dev_url
            .as_ref()
            .ok_or("缺少开发服务器地址")?
            .origin()
            .ascii_serialization()
    } else {
        "http://tauri.localhost".to_owned()
    };
    let label = window.label().to_owned();
    window.with_webview(move |view| {
        let result = (|| -> Result<()> {
            unsafe {
                let controller = view.controller();
                controller
                    .cast::<ICoreWebView2Controller4>()?
                    .SetAllowExternalDrop(true)?;
                let webview = controller.CoreWebView2()?;
                let app = app.clone();
                let handler = WebMessageReceivedEventHandler::create(Box::new(move |_, args| {
                    if let Some(args) = args {
                        if let Err(err) = receive(&app, &origin, &label, &args) {
                            crate::app::report(&app, format!("读取拖放项目失败：{err}"));
                        }
                    }
                    Ok(())
                }));
                webview.add_WebMessageReceived(&handler, &mut 0)?;
            }
            Ok(())
        })();
        let _ = installed.send(result);
    })?;
    result.recv()?
}

fn receive(
    app: &tauri::AppHandle,
    origin: &str,
    label: &str,
    args: &ICoreWebView2WebMessageReceivedEventArgs,
) -> Result<()> {
    unsafe {
        let mut text = PWSTR::null();
        // Wry's IPC listener also reads the envelope as a string. Only our
        // listener consumes the File objects attached to the drop message.
        if args.TryGetWebMessageAsString(&mut text).is_err() {
            return Ok(());
        }
        let message = take_pwstr(text);
        let Some(anchor) = message.strip_prefix("raydock:file-drop/") else {
            return Ok(());
        };
        args.Source(&mut text)?;
        if tauri::Url::parse(&take_pwstr(text))?
            .origin()
            .ascii_serialization()
            != origin
        {
            return Ok(());
        }
        let (before, group) = drop_target(label, anchor)?;
        let objects = args
            .cast::<ICoreWebView2WebMessageReceivedEventArgs2>()?
            .AdditionalObjects()?;
        let mut count = 0;
        objects.Count(&mut count)?;
        let mut paths = Vec::with_capacity(count as usize);
        for i in 0..count {
            let file: ICoreWebView2File = objects.GetValueAtIndex(i)?.cast()?;
            file.Path(&mut text)?;
            paths.push(PathBuf::from(take_pwstr(text)));
        }
        let focus_import = label == "settings" && group.is_some();
        let app = app.clone();
        tauri::async_runtime::spawn(async move {
            if let Err(err) =
                crate::app::add_dropped(&app, paths, before, group, focus_import).await
            {
                crate::app::report(&app, err.to_string());
            }
        });
    }
    Ok(())
}

fn drop_target(label: &str, anchor: &str) -> Result<(Option<Uuid>, Option<Uuid>)> {
    if let Some(target) = anchor.strip_prefix("group/") {
        let (id, before) = target
            .split_once('/')
            .map_or((target, None), |(id, before)| (id, Some(before)));
        Ok((
            before.map(Uuid::parse_str).transpose()?,
            Some(Uuid::parse_str(id)?),
        ))
    } else if label == "group-drawer" {
        Err("Missing drawer drop target".into())
    } else if anchor.is_empty() {
        Ok((None, None))
    } else {
        Ok((Some(Uuid::parse_str(anchor)?), None))
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn drawer_requires_the_group_from_the_drop_event() {
        let id = Uuid::new_v4();
        assert_eq!(
            drop_target("group-drawer", &format!("group/{id}")).unwrap(),
            (None, Some(id))
        );
        assert!(drop_target("group-drawer", "").is_err());
        assert!(drop_target("group-drawer", &id.to_string()).is_err());
        assert!(drop_target("group-drawer", "group/invalid").is_err());
        let before = Uuid::new_v4();
        assert_eq!(
            drop_target("group-drawer", &format!("group/{id}/{before}")).unwrap(),
            (Some(before), Some(id))
        );
        for suffix in ["", "invalid", &format!("{before}/extra")] {
            assert!(drop_target("group-drawer", &format!("group/{id}/{suffix}")).is_err());
        }
    }
}
