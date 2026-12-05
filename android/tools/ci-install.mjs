#!/usr/bin/env node
// 轮询 GitHub CI，拿到 APK artifact → 解压 → adb 安装 → 启动。
// 用法: node tools/ci-install.mjs [--timeout-min 60]
import fs from 'node:fs'
import path from 'node:path'
import { execFileSync } from 'node:child_process'

const REPO = 'justxxp/lx-music-am'
const WORKFLOW_FILE = 'android-apk.yml'
const TOKEN = fs.readFileSync('D:/Desktop/token.txt', 'utf8').trim()
const ADB = 'C:/Users/V9/Tools/AndroidToolbox/tools/android-sdk/platform-tools/adb.exe'
const TMP = 'C:/Users/V9/AppData/Local/Temp/lxam-ci'
const args = process.argv.slice(2)
const timeoutMin = Number(args[args.indexOf('--timeout-min') + 1]) || 60

const H = { Authorization: `Bearer ${TOKEN}`, Accept: 'application/vnd.github+json' }
const api = async (url) => {
  const r = await fetch(url, { headers: H })
  if (!r.ok) throw new Error(`${r.status} ${url}`)
  return r.json()
}
const sleep = (ms) => new Promise((r) => setTimeout(r, ms))

async function latestRun() {
  const d = await api(`https://api.github.com/repos/${REPO}/actions/runs?per_page=10`)
  const runs = (d.workflow_runs || []).filter((r) => r.path?.includes(WORKFLOW_FILE) && r.event !== 'workflow_dispatch' || r.path?.includes(WORKFLOW_FILE))
  runs.sort((a, b) => b.created_at.localeCompare(a.created_at))
  return runs[0]
}

async function waitForArtifact(deadline) {
  let run = await latestRun()
  console.log(`run ${run.id} ${run.status} ${run.conclusion || ''}`)
  while (Date.now() < deadline) {
    run = await latestRun()
    console.log(`[poll] ${new Date().toLocaleTimeString()} run=${run.id} ${run.status} ${run.conclusion || ''}`)
    if (run.status === 'completed') {
      if (run.conclusion !== 'success') throw new Error(`CI 失败: ${run.conclusion} (${run.html_url})`)
      const arts = await api(`https://api.github.com/repos/${REPO}/actions/runs/${run.id}/artifacts`)
      const art = (arts.artifacts || []).find((a) => /apk|arm64|debug/i.test(a.name))
      if (art) return art
      throw new Error('构建成功但没有 APK artifact')
    }
    await sleep(20000)
  }
  throw new Error('等待超时')
}

async function download(art) {
  fs.mkdirSync(TMP, { recursive: true })
  const zip = path.join(TMP, 'artifact.zip')
  const r = await fetch(art.archive_download_url, { headers: H, redirect: 'follow' })
  if (!r.ok) throw new Error(`下载失败 ${r.status}`)
  fs.writeFileSync(zip, Buffer.from(await r.arrayBuffer()))
  console.log('下载完成:', (fs.statSync(zip).size / 1048576).toFixed(1), 'MB')
  execFileSync('C:/Users/V9/Tools/AndroidToolbox/tools/python/python.exe', ['-c', `
import zipfile,sys
z=zipfile.ZipFile(r'${zip.replace(/\\/g, '/')}')
z.extractall(r'${TMP.replace(/\\/g, '/')}')
`], { stdio: 'inherit' })
  const apks = fs.readdirSync(TMP, { recursive: true }).filter((f) => String(f).endsWith('.apk'))
  if (!apks.length) throw new Error('压缩包里没有 apk')
  return path.join(TMP, String(apks[0]))
}

function install(apk) {
  console.log('安装:', apk)
  const out = execFileSync(ADB, ['install', '-r', '-t', apk], { encoding: 'utf8' })
  console.log(out.trim())
  const pkg = execFileSync(ADB, ['shell', 'cmd', 'package', 'list', 'packages', '|', 'grep', 'yaqmc'], { encoding: 'utf8' })
  console.log('包:', pkg.trim())
  execFileSync(ADB, ['shell', 'monkey', '-p', 'top.ltzu.yaqmc.debug', '-c', 'android.intent.category.LAUNCHER', '1'], { stdio: 'inherit' })
  console.log('已启动')
}

const art = await waitForArtifact(Date.now() + timeoutMin * 60000)
const apk = await download(art)
install(apk)
