# WebClient（Tauri 版）

把远程 Web 系统装进桌面窗口的瘦客户端，并提供浏览器没有的能力：守护本地服务、访问串口、全屏值守、开机自启、断线重连。用于替代 Electron 版，沿用原有的 `config.json`、`bin/` 和网页接口。

- [部署说明](docs/部署说明.md)：安装、配置、常见问题
- [网页迁移说明](docs/网页迁移说明.md)：网页接口，以及与 Electron 版的差异
- [验证清单](docs/验证清单.md)：在目标机上逐项确认
- [构建环境清单](docs/构建环境.md)：开发机上安装的工具、下载的文件和清理方法

## 支持平台

| 平台 | 内核 | 产物 |
|---|---|---|
| Windows 10 / 11 x64 | 系统 WebView2，自动更新 | `WebClient-*-win10-x64-setup.exe` |
| Windows 7 SP1 / 8.1 x64 | WebView2 109（最后支持 Win7 的版本） | `WebClient-*-win7-x64-setup.exe` |
| Linux x64，glibc ≥ 2.29 | 自带 WebKitGTK 2.50 | `WebClient-*-linux-x64.tar.gz` |
| macOS | 系统 WebKit | 仅供开发调试 |

Windows 另有始终以管理员身份运行的 `-admin` 版。

## 开发

需要 Node.js、[rustup](https://rustup.rs)。Rust 版本由 `rust-toolchain.toml` 固定，会自动安装。

```bash
npm install
npm test             # 注入脚本与 Rust 测试
npm run test-page    # 启动测试页面 http://localhost:16001
npm run dev          # 启动客户端，读取项目根目录的 config.json
```

## 打包

```bash
npm run build:win          # Win10/11
npm run build:win-admin
npm run build:win7         # Win7/8.1
npm run build:win7-admin
npm run build:linux        # 需要 Docker
```

产物在 `dist/`。Windows 安装包可以在 Windows 上构建，也可以在 macOS / Linux 上交叉编译，后者需要 LLVM、LLD、NSIS（`brew install llvm lld makensis`）和 [cargo-xwin](https://github.com/rust-cross/cargo-xwin)。cargo-xwin 会下载微软的 SDK，使用即表示接受其许可条款。

## 依赖版本不能随意升级

Tauri 固定为 2.11.6、Rust 固定为 1.77.2，这是最后一组支持 Win7 的版本。更新依赖后，务必确认 `cargo build` 仍能用 1.77.2 通过：

```bash
CARGO_RESOLVER_INCOMPATIBLE_RUST_VERSIONS=fallback cargo +stable update --manifest-path src-tauri/Cargo.toml
```

`unescaper`、`dlopen2`、`dlopen2_derive` 没有正确声明所需的 Rust 版本，更新后要手动降回 `Cargo.lock` 中原来的版本。

## 代码结构

| 位置 | 内容 |
|---|---|
| `src-tauri/src/` | 客户端逻辑；`platform/` 下是各平台实现 |
| `src-tauri/inject/` | 注入网页的脚本：调用通道、快捷键与全屏接口、串口 |
| `src-tauri/capabilities/` | 哪些窗口可以调用哪些命令 |
| `ui/` | 本地页面：等待页、地址设置、串口选择、查找条 |
| `packaging/` | 各平台打包脚本 |
| `test-page/` | 手动验证页面与注入脚本测试 |
