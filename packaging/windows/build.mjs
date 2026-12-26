// 构建 Windows 安装包：node packaging/windows/build.mjs [--win7] [--admin]
// 在 Windows 上直接编译；在 macOS / Linux 上通过 cargo-xwin 交叉编译。
import { execFileSync } from 'node:child_process'
import { createHash } from 'node:crypto'
import { copyFileSync, existsSync, mkdirSync, readFileSync, renameSync } from 'node:fs'
import { homedir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const win7 = process.argv.includes('--win7')
const admin = process.argv.includes('--admin')
const target = 'x86_64-pc-windows-msvc'
const cross = process.platform !== 'win32'
const { version } = JSON.parse(readFileSync(path.join(root, 'src-tauri/tauri.conf.json'), 'utf8'))

// 最后一个支持 Win7 的 WebView2，来自微软更新目录（109.0.1518.140）。
const webview2 = {
  file: path.join(root, 'dist/cache/WebView2-109-x64.exe'),
  url: 'https://catalog.s.download.windowsupdate.com/c/msdownload/update/software/updt/2023/09/microsoftedgestandaloneinstallerx64_1c890b4b8dd6b7c93da98ebdc08ecdc5e30e50cb.exe',
  sha256: '6slcgJXsX5lx6t6YJ9j7Z/0lH1wW5wK1MS0xBn45EZs='
}

const run = (command, args, env = {}) =>
  execFileSync(command, args, { cwd: root, stdio: 'inherit', env: { ...process.env, ...env } })

function fetchWebview2() {
  const { file, url, sha256 } = webview2
  if (!existsSync(file)) {
    mkdirSync(path.dirname(file), { recursive: true })
    run('curl', ['-fL', '-C', '-', '--retry', '5', '-o', `${file}.part`, url])
    renameSync(`${file}.part`, file)
  }
  const actual = createHash('sha256').update(readFileSync(file)).digest('base64')
  if (actual !== sha256) throw new Error(`${file} 校验失败，请删除后重试：${actual}`)
}

const nsis = {
  installMode: admin ? 'perMachine' : 'currentUser',
  languages: ['SimpChinese', 'English', 'Russian'],
  displayLanguageSelector: true
}
const config = { bundle: { active: true, targets: ['nsis'], windows: { nsis } } }
if (win7) {
  fetchWebview2()
  nsis.installerHooks = '../packaging/windows/win7-hooks.nsh'
  config.bundle.windows.webviewInstallMode = { type: 'skip' }
  config.bundle.resources = { '../dist/cache/WebView2-109-x64.exe': 'WebView2-109-x64.exe' }
} else {
  config.bundle.windows.webviewInstallMode = { type: 'offlineInstaller', silent: true }
}

const env = {
  WEBCLIENT_ADMIN: admin ? '1' : '0',
  // 完全静态链接运行库，目标机无需安装 VC++ 运行库，见 build.rs。
  RUSTFLAGS: '-C target-feature=+crt-static'
}
const args = ['tauri', 'build', '--target', target, '--config', JSON.stringify(config)]
if (cross) {
  args.push('--runner', 'cargo-xwin')
  // 工具集固定为 VS2022；更新的版本已不支持 Win7。
  env.XWIN_VERSION = '17'
  env.PATH = [
    path.join(homedir(), '.cargo/bin'),
    '/opt/homebrew/opt/llvm/bin',
    process.env.PATH
  ].join(path.delimiter)
}
run(process.platform === 'win32' ? 'npx.cmd' : 'npx', args, env)

const built = path.join(root, `src-tauri/target/${target}/release/bundle/nsis/WebClient_${version}_x64-setup.exe`)
const name = `WebClient-${version}-${win7 ? 'win7' : 'win10'}-x64${admin ? '-admin' : ''}-setup.exe`
copyFileSync(built, path.join(root, 'dist', name))
console.log(`\ndist/${name}`)
