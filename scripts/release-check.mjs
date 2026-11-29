// @gate lib
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import { spawn, spawnSync } from 'node:child_process'

const repoRoot = path.resolve(import.meta.dirname, '..')

function fail(message) {
  throw new Error(message)
}

function exactJsonValue(file, getter, label) {
  let parsed
  try {
    parsed = JSON.parse(fs.readFileSync(file, 'utf8'))
  } catch (error) {
    fail(`${label} 不是合法 JSON：${error.message}`)
  }
  const value = getter(parsed)
  if (typeof value !== 'string' || value.length === 0) fail(`${label} 缺少字符串版本`)
  return value
}

export function releaseVersion(repo = repoRoot) {
  const cargo = path.join(repo, 'Cargo.toml')
  const source = fs.readFileSync(cargo, 'utf8')
  const workspace = /^\[workspace\][^\S\r\n]*\r?\n([\s\S]*?)(?=^\[)/m.exec(source)
  if (!workspace) fail('Cargo.toml 缺少 [workspace]')
  const inherited = /^\[workspace\.package\][^\S\r\n]*\r?\n([\s\S]*?)(?=^\[)/m.exec(source)
  const inheritedVersion = inherited && /^version\s*=\s*"([^"]+)"\s*$/m.exec(inherited[1])
  if (!inheritedVersion) fail('Cargo.toml [workspace.package] 缺少 version（发布版本唯一源）')
  if (/^version\s*=/m.test(workspace[1])) fail('版本只允许写在 [workspace.package]，[workspace] 不再保留第二份')
  const ui = exactJsonValue(path.join(repo, 'packages', 'ui', 'package.json'), (v) => v.version, 'packages/ui/package.json')
  const desktop = exactJsonValue(path.join(repo, 'apps', 'desktop', 'tauri.conf.json'), (v) => v.version, 'apps/desktop/tauri.conf.json')
  if (ui !== inheritedVersion[1] || desktop !== inheritedVersion[1]) {
    fail(`发布版本不一致：Cargo.toml=${inheritedVersion[1]}，UI=${ui}，Tauri=${desktop}`)
  }
  for (const parent of ['crates', 'apps']) {
    const dir = path.join(repo, parent)
    if (!fs.existsSync(dir)) continue
    for (const entry of fs.readdirSync(dir, { withFileTypes: true })) {
      if (!entry.isDirectory()) continue
      const manifest = path.join(dir, entry.name, 'Cargo.toml')
      if (!fs.existsSync(manifest)) continue
      const source = fs.readFileSync(manifest, 'utf8')
      const packageSection = /^\[package\][^\S\r\n]*\r?\n([\s\S]*?)(?=^\[|(?![\s\S]))/m.exec(source)
      if (!packageSection || !/^version\.workspace\s*=\s*true\s*$/m.test(packageSection[1]) || /^version\s*=/m.test(packageSection[1])) {
        fail(`${path.relative(repo, manifest)} 必须使用 version.workspace = true，不能另写发布版本`)
      }
    }
  }
  const lock = JSON.parse(fs.readFileSync(path.join(repo, 'packages', 'ui', 'package-lock.json'), 'utf8'))
  if (lock.version !== inheritedVersion[1] || lock.packages?.['']?.version !== inheritedVersion[1]) {
    fail(`packages/ui/package-lock.json 必须与 workspace 版本 ${inheritedVersion[1]} 一致`)
  }
  return inheritedVersion[1]
}

export function validateReleaseVersion(repo, ref) {
  const version = releaseVersion(repo)
  if (typeof ref !== 'string' || !/^refs\/tags\/v[0-9]+\.[0-9]+\.[0-9]+(?:-[0-9A-Za-z.-]+)?$/.test(ref)) {
    fail(`发布 tag 必须是 refs/tags/vX.Y.Z[-prerelease]，实际：${ref}`)
  }
  const tagged = ref.slice('refs/tags/v'.length)
  if (tagged !== version) fail(`发布 tag 与 Cargo.toml 版本不一致：tag=${tagged}，workspace=${version}`)
  return version
}

export function validateFrontendDist(repo) {
  const file = path.join(repo, 'packages', 'ui', 'dist', 'index.html')
  if (!fs.existsSync(file) || !fs.statSync(file).isFile()) {
    fail('发布构建缺少 packages/ui/dist/index.html：先运行 npm --prefix packages/ui run build')
  }
  const html = fs.readFileSync(file, 'utf8')
  if (!html.includes('id="app"') && !html.includes("id='app'")) {
    fail('packages/ui/dist/index.html 不含应用挂载点，可能是占位页或损坏产物')
  }
  const scripts = html.match(/<script\b[^>]*>/gi) ?? []
  if (scripts.some((tag) => !/\bsrc\s*=/i.test(tag))) {
    fail('packages/ui/dist/index.html 含内联脚本，与 script-src \'self\' CSP 冲突')
  }
  if (!scripts.some((tag) => /\bsrc=["']\/theme-init\.js["']/i.test(tag))) {
    fail('packages/ui/dist/index.html 缺少外置首屏主题初始化脚本')
  }
  const themeInit = path.join(repo, 'packages', 'ui', 'dist', 'theme-init.js')
  if (!fs.existsSync(themeInit) || !fs.statSync(themeInit).isFile() || !fs.statSync(themeInit).size) {
    fail('发布构建缺少 packages/ui/dist/theme-init.js')
  }
}

export function validateBuiltArtifacts(artifactsDir) {
  const required = [
    'windows-x64-portable/symbio-portable-windows-x64.zip',
    'macos-x86_64/symbio-portable-macos-x86_64.tar.gz',
    'macos-aarch64/symbio-portable-macos-aarch64.tar.gz',
    'linux-binaries/symbio-portable-linux-x64.tar.gz',
  ]
  const missing = required.filter((rel) => {
    const file = path.join(artifactsDir, rel)
    return !fs.existsSync(file) || !fs.statSync(file).isFile() || fs.statSync(file).size === 0
  })
  if (missing.length) fail(`发布产物缺失或为空：${missing.join('、')}`)
}

export function smokeTestBinary(binaryPath) {
  const result = spawnSync(binaryPath, ['--version'], { encoding: 'utf8', timeout: 15_000 })
  if (result.error) fail(`无法启动发布二进制 ${binaryPath}：${result.error.message}`)
  if (result.status !== 0) fail(`发布二进制 --version 失败（${binaryPath}，exit=${result.status}）：${result.stderr || result.stdout}`)
  const output = `${result.stdout || ''}\n${result.stderr || ''}`
  if (!/symbio-cli\s+\d+\.\d+\.\d+/.test(output)) fail(`发布二进制未返回版本（${binaryPath}）：${output.trim()}`)
  if (!output.includes(`symbio-cli ${releaseVersion()}`)) fail(`发布二进制版本与 workspace 不一致（${binaryPath}）：${output.trim()}`)
  if (output.includes('Frontend assets not built')) fail(`发布二进制内嵌占位 UI（${binaryPath}）`)
  return output.trim()
}

export async function smokeTestEmbeddedUi(binaryPath) {
  const homedir = fs.mkdtempSync(path.join(os.tmpdir(), 'symbio-release-smoke-'))
  const child = spawn(binaryPath, ['serve', '--bind', '127.0.0.1', '--port', '0', '--homedir', homedir], {
    stdio: ['ignore', 'pipe', 'pipe'],
    windowsHide: true,
  })
  let output = ''
  let stderr = ''
  let settled = false
  const cleanup = async () => {
    if (child.exitCode === null && child.signalCode === null) {
      child.kill()
      await Promise.race([
        new Promise((resolve) => child.once('exit', resolve)),
        new Promise((resolve) => setTimeout(resolve, 5_000)),
      ])
    }
    fs.rmSync(homedir, { recursive: true, force: true })
  }
  try {
    const url = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error('发布二进制 serve 启动超时')), 30_000)
      child.stdout.on('data', (chunk) => {
        output += chunk.toString()
        const ready = /Symbio Server 已启动:\s*(http:\/\/\S+)/.exec(output)
        if (ready && !settled) {
          settled = true
          clearTimeout(timer)
          resolve(ready[1])
        }
      })
      child.stderr.on('data', (chunk) => {
        stderr = (stderr + chunk.toString()).slice(-8_000)
      })
      child.once('error', (error) => {
        if (!settled) {
          settled = true
          clearTimeout(timer)
          reject(error)
        }
      })
      child.once('exit', (code) => {
        if (!settled) {
          settled = true
          clearTimeout(timer)
          reject(new Error(`发布二进制 serve 提前退出（exit=${code}）：${stderr || output}`))
        }
      })
    })
    const response = await fetch(url, { signal: AbortSignal.timeout(10_000) })
    if (!response.ok) fail(`发布二进制 UI 首页返回 HTTP ${response.status}：${url}`)
    const html = await response.text()
    const csp = response.headers.get('content-security-policy') ?? ''
    if (!csp.includes("default-src 'self'") || !csp.includes("script-src 'self'") || csp.includes('unsafe-inline') || csp.includes('unsafe-eval')) {
      fail('发布二进制 UI 首页缺少严格 CSP')
    }
    if (!html.includes('id="app"') && !html.includes("id='app'")) {
      fail('发布二进制 serve 的首页缺少应用挂载点，内嵌 UI 不可用')
    }
    const asset = /(?:src|href)=["']([^"']*\/assets\/[^"']+\.(?:js|css))["']/i.exec(html)?.[1]
    if (!asset) fail('发布二进制 UI 首页没有可校验的 JS/CSS 资源')
    const assetUrl = new URL(asset, url)
    const assetResponse = await fetch(assetUrl, { signal: AbortSignal.timeout(10_000) })
    if (!assetResponse.ok || !(await assetResponse.arrayBuffer()).byteLength) {
      fail(`发布二进制 UI 资源不可用：${assetUrl}`)
    }
    if (assetResponse.headers.get('content-security-policy') !== csp) {
      fail('发布二进制 UI 资源与首页的 CSP 不一致')
    }
    return `${url}（首页与前端资源可访问，CSP 已校验）`
  } finally {
    await cleanup()
  }
}

async function main() {
  const [command, ...args] = process.argv.slice(2)
  if (command === 'version') {
    console.log(releaseVersion())
    return
  }
  if (command === 'validate-tag') {
    console.log(validateReleaseVersion(repoRoot, args[0]))
    return
  }
  if (command === 'validate-frontend') {
    validateFrontendDist(repoRoot)
    console.log('发布前端产物完整')
    return
  }
  if (command === 'validate-artifacts') {
    validateBuiltArtifacts(path.resolve(args[0]))
    console.log('发布产物齐全')
    return
  }
  if (command === 'smoke') {
    const binary = path.resolve(args[0])
    console.log(smokeTestBinary(binary))
    console.log(await smokeTestEmbeddedUi(binary))
    return
  }
  fail('用法：release-check.mjs version | validate-tag <ref> | validate-frontend | validate-artifacts <dir> | smoke <binary>')
}

if (process.argv[1] && path.resolve(process.argv[1]) === path.resolve(import.meta.filename)) {
  main().catch((error) => {
    console.error(`发布检查失败：${error.message}`)
    process.exitCode = 1
  })
}
