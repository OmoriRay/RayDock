# RayDock

RayDock 是一款轻量、便携的 Windows 10/11 桌面悬浮 Dock，基于 Rust、Tauri v2 和 React 构建。下载单个 EXE 即可使用。

## 主要功能

- 便携单文件，即开即用。
- 顺滑的波形缩放动效和自适应分组抽屉。
- 自定义 CSS，按需调整 Dock 的外观。
- 一键完整备份和恢复。恢复期间若断电或异常退出，下次启动会尝试回滚未完成的恢复。
- 支持开机自启、高 DPI 和多屏适配。

## 下载与使用

1. 从 [GitHub Releases](https://github.com/OmoriRay/RayDock/releases) 下载 `RayDock-v0.1.95.exe`。
2. 将 EXE 放到任意有写入权限的文件夹，双击运行。
3. 配置、图标和字体会保存在 EXE 同目录的 `data/` 中。搬迁时请将整个目录一起移动。

首次启动如果遇到 Windows SmartScreen 提示，请先比对发布页的 SHA-256，确认文件来源后再选择「更多信息」→「仍要运行」。

## 从源码构建

在 Windows 上准备 Node.js、pnpm、Rust MSVC 工具链、Visual Studio C++ 生成工具和 WebView2 Runtime。然后在项目根目录运行以下命令。

```powershell
pnpm install
pnpm tauri build --no-bundle
```

便携 EXE 的构建路径为 `src-tauri/target/release/ray-dock.exe`。

## 许可证

[MIT](LICENSE)
