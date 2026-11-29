import { after, test } from 'node:test'
import assert from 'node:assert/strict'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import {
  releaseVersion,
  validateBuiltArtifacts,
  validateFrontendDist,
  validateReleaseVersion,
} from './release-check.mjs'
import viteConfig from '../packages/ui/vite.config.ts'

const repositoryRoot = path.resolve(import.meta.dirname, '..')
const root = fs.mkdtempSync(path.join(os.tmpdir(), 'symbio-release-check-'))
const write = (rel, content) => {
  const file = path.join(root, rel)
  fs.mkdirSync(path.dirname(file), { recursive: true })
  fs.writeFileSync(file, content)
}

write('Cargo.toml', '[workspace]\nresolver = "2"\n\n[workspace.package]\nversion = "1.2.3"\n\n[workspace.dependencies]\ntokio = "1"\n')
write('packages/ui/package.json', JSON.stringify({ version: '1.2.3' }))
write('packages/ui/package-lock.json', JSON.stringify({ version: '1.2.3', packages: { '': { version: '1.2.3' } } }))
write('apps/desktop/tauri.conf.json', JSON.stringify({ version: '1.2.3' }))

after(() => {
  try {
    fs.rmSync(root, { recursive: true, force: true, maxRetries: 3 })
  } catch {
    /* 临时目录交给 OS 回收 */
  }
})

test('Tauri、CLI 与 Vite 的 CSP 策略不漂移', () => {
  const tauri = JSON.parse(fs.readFileSync(path.join(repositoryRoot, 'apps/desktop/tauri.conf.json'), 'utf8'))
  const runtime = fs.readFileSync(path.join(repositoryRoot, 'crates/symbio-runtime/src/server.rs'), 'utf8')
  const runtimeCsp = /const FRONTEND_CSP: &str = "([^"]+)";/.exec(runtime)?.[1]
  const productionCsp = viteConfig.preview?.headers?.['Content-Security-Policy']
  const developmentCsp = viteConfig.server?.headers?.['Content-Security-Policy']
  assert.equal(productionCsp, tauri.app.security.csp)
  assert.equal(runtimeCsp, productionCsp)
  assert.equal(developmentCsp, tauri.app.security.devCsp)
  assert.equal(developmentCsp, productionCsp?.replace("style-src 'self'", "style-src 'self' 'unsafe-inline'"))
  assert(!productionCsp.includes('unsafe-inline'))
  assert(!productionCsp.includes('unsafe-eval'))
})

test('workspace 版本与 UI、Tauri 一致才允许发布', () => {
  assert.equal(releaseVersion(root), '1.2.3')
  write('packages/ui/package.json', JSON.stringify({ version: '1.2.4' }))
  assert.throws(() => releaseVersion(root), /发布版本不一致/)
  write('packages/ui/package.json', JSON.stringify({ version: '1.2.3' }))
})

test('workspace 成员与 UI lockfile 不能另写发布版本', () => {
  write('crates/demo/Cargo.toml', '[package]\nname = "demo"\nversion = "9.9.9"\n')
  assert.throws(() => releaseVersion(root), /version\.workspace = true/)
  write('crates/demo/Cargo.toml', '[package]\nname = "demo"\nversion.workspace = true\n')
  write('packages/ui/package-lock.json', JSON.stringify({ version: '1.2.4', packages: { '': { version: '1.2.4' } } }))
  assert.throws(() => releaseVersion(root), /package-lock\.json 必须与 workspace 版本/)
  write('packages/ui/package-lock.json', JSON.stringify({ version: '1.2.3', packages: { '': { version: '1.2.3' } } }))
})

test('tag 必须严格匹配 workspace 版本，不再以 warning 放过', () => {
  assert.equal(validateReleaseVersion(root, 'refs/tags/v1.2.3'), '1.2.3')
  assert.throws(() => validateReleaseVersion(root, 'refs/tags/v1.2.4'), /tag 与 Cargo.toml 版本不一致/)
  assert.throws(() => validateReleaseVersion(root, 'v1.2.3'), /refs\/tags\/vX\.Y\.Z/)
  assert.throws(() => validateReleaseVersion(root, 'refs/tags/v1.2'), /refs\/tags\/vX\.Y\.Z/)
})

test('真实 dist 必须有应用挂载点；占位页拒绝', () => {
  assert.throws(() => validateFrontendDist(root), /缺少 packages\/ui\/dist\/index.html/)
  write('packages/ui/dist/index.html', '<h1>Frontend assets not built</h1>')
  assert.throws(() => validateFrontendDist(root), /不含应用挂载点/)
  write('packages/ui/dist/index.html', '<div id="app"></div><script src="/theme-init.js"></script>')
  write('packages/ui/dist/theme-init.js', 'document.documentElement.dataset.theme = "light"')
  validateFrontendDist(root)
})

test('发布前端必须外置首屏脚本且不含内联脚本', () => {
  write('packages/ui/dist/index.html', '<div id="app"></div><script src="/theme-init.js"></script>')
  write('packages/ui/dist/theme-init.js', 'document.documentElement.dataset.theme = "light"')
  validateFrontendDist(root)
  write('packages/ui/dist/index.html', '<div id="app"></div><script src="/theme-init.js"></script><script>alert(1)</script>')
  assert.throws(() => validateFrontendDist(root), /内联脚本/)
  write('packages/ui/dist/index.html', '<div id="app"></div><script src="/assets/app.js"></script>')
  assert.throws(() => validateFrontendDist(root), /首屏主题初始化脚本/)
  write('packages/ui/dist/index.html', '<div id="app"></div><script src="/theme-init.js"></script>')
  write('packages/ui/dist/theme-init.js', '')
  assert.throws(() => validateFrontendDist(root), /theme-init\.js/)
})

test('四个平台产物缺一个或为空就拒绝发布', () => {
  assert.throws(() => validateBuiltArtifacts(root), /发布产物缺失或为空/)
  write('windows-x64-portable/symbio-portable-windows-x64.zip', '')
  assert.throws(() => validateBuiltArtifacts(root), /发布产物缺失或为空/)
  for (const rel of [
    'windows-x64-portable/symbio-portable-windows-x64.zip',
    'macos-x86_64/symbio-portable-macos-x86_64.tar.gz',
    'macos-aarch64/symbio-portable-macos-aarch64.tar.gz',
    'linux-binaries/symbio-portable-linux-x64.tar.gz',
  ]) write(rel, 'artifact')
  validateBuiltArtifacts(root)
})
