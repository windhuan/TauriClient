// 构建 Windows 压缩包：node packaging/windows/build.mjs
// 在 Windows 上直接编译；在 macOS / Linux 上通过 cargo-xwin 交叉编译。
import { execFileSync } from 'node:child_process'
import { copyFileSync, mkdirSync, mkdtempSync, readFileSync, rmSync } from 'node:fs'
import { homedir, tmpdir } from 'node:os'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const root = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')
const target = 'x86_64-pc-windows-msvc'
const windows = process.platform === 'win32'
const { version } = JSON.parse(readFileSync(path.join(root, 'src-tauri/tauri.conf.json'), 'utf8'))

const run = (command, args, options = {}) =>
  execFileSync(command, args, { cwd: root, stdio: 'inherit', ...options })

// 完全静态链接运行库，目标机无需安装 VC++ 运行库，见 build.rs。
const env = { ...process.env, RUSTFLAGS: '-C target-feature=+crt-static' }
const args = ['tauri', 'build', '--no-bundle', '--target', target]
if (!windows) {
  args.push('--runner', 'cargo-xwin')
  // 工具集固定为 VS2022；更新的版本已不支持 Win7。
  env.XWIN_VERSION = '17'
  env.PATH = [
    path.join(homedir(), '.cargo/bin'),
    '/opt/homebrew/opt/llvm/bin',
    process.env.PATH
  ].join(path.delimiter)
}
run(windows ? 'npx.cmd' : 'npx', args, { env })

const name = `WebClient-${version}-win7-11-x64.zip`
const output = path.join(root, 'dist', name)
const work = mkdtempSync(path.join(tmpdir(), 'webclient-'))
try {
  mkdirSync(path.join(work, 'WebClient'))
  copyFileSync(
    path.join(root, `src-tauri/target/${target}/release/WebClient.exe`),
    path.join(work, 'WebClient/WebClient.exe')
  )
  mkdirSync(path.dirname(output), { recursive: true })
  rmSync(output, { force: true })
  if (windows) {
    // 系统自带的 tar 能生成 zip；PATH 中的 tar 可能来自 Git，不支持。
    const tar = path.join(process.env.SystemRoot, 'System32/tar.exe')
    run(tar, ['-a', '-cf', output, 'WebClient'], { cwd: work })
  } else {
    run('zip', ['-qrX', output, 'WebClient'], { cwd: work })
  }
} finally {
  rmSync(work, { recursive: true, force: true })
}
console.log(`\ndist/${name}`)
