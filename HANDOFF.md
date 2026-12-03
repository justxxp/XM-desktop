# LX Music AM — 下载功能交接文档

> 给后来接手的人（或新对话里的助手）看。看完这一页就能直接上手改代码、编译验证、发版。
> 最后更新：v0.1.9 / commit `f69bec7`

---

## 一句话背景

`lx-music-am` 是 lx-music-desktop 的 **Rust + Tauri 2 + Vue 3** 重写版（上游作者 xiehuanyi，Apache-2.0）。
它本身只有播放功能（播放时有 2GB LRU 播放缓存），**没有面向用户的下载**。本项目给它补上了下载、批量下载、限速、标签写入。

---

## 仓库与备份

| 项 | 值 |
|---|---|
| 本地源码 | `C:\Users\V9\Documents\deepseek-harness\default-workspace\lx-am` |
| 远端 | `https://github.com/justxxp/lx-music-am`（**已转 private**，不分发） |
| 分支 / 最新 | `main` / `f69bec7`（tag `v0.1.9`） |
| 完整备份 | 桌面 `lx-am-backup.bundle`（5.63 MB，git bundle，含全部历史 + tag） |
| 上游原项目 | `https://github.com/xiehuanyi/lx-music-am` |

**备份恢复**：`git clone "<bundle路径>" lx-am` → `git remote set-url origin <新仓库>` → `git push -u origin main --tags`

---

## 这个 fork 相对上游加了什么

全部改动集中在 6 个提交（`git log b1d7b4c..main`）：

1. `d0a4e98` 下载功能主体（队列、传输、标签、命令层、UI）
2. `e27acad` 防重复下载 / 目录错误中文化
3. `88dec16` 修 CI（pnpm-lock.yaml 误提交导致 tauri-action 用 pnpm）
4. `70bae47` 批量下载 + 三档节奏限速（v0.1.8）
5. `f69bec7` 全部暂停/继续；去掉无用的带宽限速（v0.1.9）
6. 两个提交清理临时文件

### 功能清单

- 右键歌曲 →「下载」+ 音质子菜单；多选 →「下载 N 首」
- 歌单/榜单详情页 →「下载全部」
- 下载页 `/downloads`：进度条、大小、重试、取消、**全部暂停/继续**、打开目录
- 侧栏入口带活跃数量角标
- 设置 → 下载：目录、FFmpeg 路径、速度档位
- 文件名 `歌名 - 歌手.ext`，非法字符清洗，重名 `(1)(2)`
- 标签写入：title / artist / album / 封面 / 内嵌歌词（通过 ffmpeg）
- HLS/MPD 流式音源通过 ffmpeg 下载（`-c:a copy`，不转码）
- 队列持久化到 `<appdata>/download/jobs.json`，重启后未完成任务标记为失败可重试

---

## 代码地图（改哪里改什么）

| 文件 | 职责 |
|---|---|
| `crates/lx-service/src/download.rs` | **核心**。Job 模型、队列、.part 流式下载、ffmpeg HLS 合并、`Pace` 节奏控制、文件名清洗/去重、ffmpeg 探测 |
| `crates/lx-service/src/tag.rs` | 用 ffmpeg 写标签/封面/歌词（**故意不引 lofty**，保持零新依赖） |
| `crates/lx-service/src/lib.rs` | `Service::call` 命令层（新 arm 都在这）、`run_job` 单任务驱动、`init_self` |
| `crates/lx-devbridge/src/main.rs` | 浏览器调试桥（`POST /call`），调 `svc.init_self()` |
| `src-tauri/src/lib.rs` | Tauri 入口，同样调 `svc.init_self()` |
| `src/stores/download.ts` | 前端下载状态 + 自适应轮询（活跃 600ms / 空闲 4s） |
| `src/views/Downloads.vue` | 下载页 |
| `src/stores/songMenu.ts` | 右键菜单（含下载子菜单） |
| `src/views/Detail.vue` | 详情页「下载全部」按钮 |
| `src/views/Settings.vue` | 设置里的下载分组 |
| `src/lib/api.ts` / `types.ts` | 命令封装与类型 |

### 常用改动入口

| 想改 | 位置 |
|---|---|
| 文件名规则 | `download.rs` → `file_stem()` |
| 速度档位/间隔 | `download.rs` → `Pace::gap()` |
| 默认下载目录 | `download.rs` → `default_music_dir()` |
| 大小上限（1GB） | `download.rs` → `MAX_BYTES` |
| 并发数 | `download.rs` → `DEFAULT_CONCURRENCY`（当前 2） |
| 标签字段 | `tag.rs` → `Meta` / `run_ffmpeg()` |
| 新增命令 | `lib.rs` 的 `match cmd` 里加 arm + `api.ts` 加封装 |

---
## 环境（最关键的一节）

### 工具位置

| 工具 | 路径 | 备注 |
|---|---|---|
| Rust | `C:\Users\V9\Tools\.cargo\bin\cargo.exe` | toolchain **只有 `x86_64-pc-windows-gnu`** |
| Git | `C:\Users\V9\Tools\PortableGit\cmd\git.exe` | 2.55，**必须加 `-c http.sslBackend=openssl`** |
| Node | dsh shim 提供（v24.21.0） | `node --version` 可验证 |
| pnpm | 同上 shim，v11.11.0 | |
| **FFmpeg** | `C:\Users\V9\.yunx-desktop\tools\ffmpeg\bin\ffmpeg.exe` | 7.1 完整版（云析下载器带的），程序自动探测，**不要动** |
| MSVC | **没有** | 本地编不出 tauri 主程序，只能编 `lx-service` / `lx-devbridge` |

### 沙箱写权限（踩过很多次）

- **可写**：`C:\Users\V9\Documents\deepseek-harness\default-workspace`（含子目录）
- **不可写**：`C:\Users\V9\Tools`、`Downloads`、`Documents` 根、`C:\Users\V9\RJ\lx`（安装目录）
- 所以 **`CARGO_TARGET_DIR` 必须指到工作区**，否则 cargo 报 `os error 5`：

```powershell
$env:CARGO_TARGET_DIR = "C:\Users\V9\Documents\deepseek-harness\default-workspace\lx-target"
```

### 网络

- **node 能出网**（crates.io / npm / github 全部 200）
- **PowerShell / curl / cargo 的 schannel TLS 会失败**（`SEC_E_NO_CREDENTIALS`）——不是网络问题，是进程拿不到证书存储
- 因此：`cargo` 加 `--offline`（依赖已在 `C:\Users\V9\Tools\.cargo` 缓存 999MB / 497 crate）；`git` 加 `-c http.sslBackend=openssl`；node 的 loopback 被挡，测本地 HTTP 用 PowerShell 的 `WebClient`

---

## 验证流程（每次改完必做）

```powershell
$env:PATH = "C:\Users\V9\Tools\.cargo\bin;C:\Users\V9\Tools\mingw64\bin;" + $env:PATH
$env:CARGO_TARGET_DIR = "C:\Users\V9\Documents\deepseek-harness\default-workspace\lx-target"
cd C:\Users\V9\Documents\deepseek-harness\default-workspace\lx-am

# 后端（约 6 秒增量）
cargo check -p lx-service --offline

# 前端（首次要先装依赖，见下）
pnpm exec vite build
```

首次装前端依赖**必须**用 hoisted 模式（模拟 npm 的扁平 node_modules）：

```powershell
pnpm install --config.node-linker=hoisted
```

### 端到端跑通（可选）

```powershell
cargo build -p lx-devbridge --offline
# 用一个带自定义源的数据目录启动，然后 POST http://127.0.0.1:<port>/call
# {"cmd":"downloadAdd","args":{"songs":[<MusicInfo>],"quality":"320k"}}
```

注意：devbridge 启动后要等 **10~20 秒**才监听端口（QuickJS 加载 651KB 源脚本）。

---

## 踩过的坑（按痛苦程度排序）

1. **`pnpm-lock.yaml` 绝对不能提交**
   `tauri-action` 按 lockfile 判断包管理器。仓库里出现它，CI 就改用 `pnpm tauri build`，而依赖是 `npm ci` 装的，四次构建全红。已在 `.gitignore`。

2. **`vue-tsc` 跑不了**
   3.3.14 声明要 `muggle-string ^0.4.1`，但代码调的是 1.x 的 `replaceSourceRange`，必崩。所以 `package.json` 里 `build` = `vite build`（不跑类型检查），`typecheck` = `vue-tsc --noEmit`（独立，别塞回 build）。

3. **原生命令的 PowerShell 输出可能被吞**
   这个环境里 `git` / `curl` / `node` 报错时经常**无任何输出直接 exit 1**。对策：用 node 写脚本跑（`execFileSync` 捕获 stdout/stderr），或把输出重定向到文件再读。

4. **`.rs` 文件会被 `WriteAllLines` 改成 CRLF**
   和 `\n` 字符串匹配会全部失效。改之前先 `.Replace("\r\n", "\n")` 规范化。

5. **编译前先杀 `lx-devbridge.exe`**
   否则 `cargo build` 报 `failed to remove file`（文件被占用）。

6. **不要用 `git add -A` 配临时消息文件**
   曾两次把 `_m.txt` / `_cm.txt` 提交进仓库。现在 commit message 走 `$env:TEMP`。

---

## 发版流程

```powershell
$d = "C:\Users\V9\Documents\deepseek-harness\default-workspace\lx-am"
$git = "C:\Users\V9\Tools\PortableGit\cmd\git.exe"

# 1. 改版本号（三处必须一致）
#    package.json / Cargo.toml / src-tauri/tauri.conf.json

# 2. 刷新 Cargo.lock 里的 workspace 版本
cargo check -p lx-service --offline

# 3. 提交 + 推
& $git -C $d add -A
& $git -C $d commit -m "feat: ..."
& $git -C $d -c http.sslBackend=openssl push https://<user>:<PAT>@github.com/justxxp/lx-music-am.git main

# 4. 打 tag 触发 CI（10~15 分钟出包）
& $git -C $d tag vX.Y.Z
& $git -C $d -c http.sslBackend=openssl push https://<user>:<PAT>@github.com/justxxp/lx-music-am.git vX.Y.Z
```

CI 成功后，仓库 **Releases** 页出现 draft，里面 `LX.Music.AM_X.Y.Z_x64-setup.exe` 约 5 MB。
私有仓库的 Releases 只有登录的你自己能看/能下。

### 推送认证

需要一个 **fine-grained PAT**：

- GitHub → Settings → Developer settings → Personal access tokens → Fine-grained tokens
- Repository access：Only select repositories → 勾 `justxxp/lx-music-am`
- Permissions → Repository permissions → **Contents: Read and write**

> **不要把 PAT 写进本文件或任何提交进仓库的文件**。需要时向用户现要一个，用完让用户 revoke。

---

## 用户环境与偏好

| 项 | 值 |
|---|---|
| 安装位置 | `C:\Users\V9\RJ\lx`（NSIS 安装，currentUser，identifier `app.lxmusicam.desktop`） |
| 配置目录 | `%APPDATA%\app.lxmusicam.desktop`（**含自定义源，不要删**） |
| 自定义源 | `userapi/list.json` = 「长青SVIP音源」v1.3.0，651 KB，19 个脚本，支持 kw/kg/tx/wy/mg 全平台 |
| 默认下载目录 | `C:\Users\V9\Music\LX Music` |
| 已装版本 | v0.1.8（含限速，无暂停）；v0.1.9 含暂停，看有没有装 |

### 用户明确表达过的偏好

- 文件名：**歌名在前，歌手在后** → `歌名 - 歌手.ext`
- 标签：**能写的都写进去**（含封面、歌词）
- 目录选择：**不做文件对话框**，用文本框输路径
- 进度回传：**接受轮询**，不需要 Tauri 事件
- 限速：**只控请求间隔，不限带宽**（他的音源作者确认限的是 QPS）
- 不批量对抗风控，个人使用

---

## 绝对不要做的事

1. 不要提交 `pnpm-lock.yaml` / `.npmrc`（已在 .gitignore）
2. 不要动 `%APPDATA%\app.lxmusicam.desktop\userapi\`（用户的自定义源）
3. 不要把 PAT、token 写进仓库任何文件
4. 不要让下载成品进入 `audiocache` 的 2GB LRU（会被自动淘汰）——下载用独立目录 + 独立索引
5. 不要把 `vue-tsc --noEmit` 塞回 `npm run build`
6. **不要公开发布这个仓库或它的 Releases**（用户明确要求不分发）

---

## 快速自检清单

接手后先跑这三条确认环境没坏：

```powershell
& "C:\Users\V9\Tools\PortableGit\cmd\git.exe" --version
& "C:\Users\V9\Tools\PortableGit\cmd\git.exe" -C "C:\Users\V9\Documents\deepseek-harness\default-workspace\lx-am" log --oneline -1
cargo check -p lx-service --offline
```