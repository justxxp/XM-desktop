<p align="center">
  <img src="docs/icon.png" width="88" alt="洛雪音乐 AM">
</p>

<h1 align="center">洛雪音乐 AM</h1>

<p align="center">
  <b>原生。极轻量。Apple Music 味道。</b><br>
  Native Apple Music–style LX Music client, powered by Rust and Tauri 2.
</p>

<p align="center">
  不内嵌 Chromium，不背 Electron 的体积。<br>
  打开就是一台播放器：半透明侧栏、大榜单卡片、全屏取色封面。
</p>

<p align="center">
  <a href="https://github.com/justxxp/XM-desktop/releases"><img src="https://img.shields.io/github/v/release/justxxp/XM-desktop?style=flat-square&color=111" alt="Release"></a>
  <a href="https://github.com/justxxp/XM-desktop/releases"><img src="https://img.shields.io/badge/size-~5%20MB-111?style=flat-square" alt="~5 MB"></a>
  <img src="https://img.shields.io/badge/macOS-Windows-Linux-111?style=flat-square" alt="macOS Windows Linux">
  <img src="https://img.shields.io/badge/Rust-Tauri%202-111?style=flat-square" alt="Rust Tauri 2">
</p>

<p align="center">
  <a href="https://github.com/justxxp/XM-desktop/releases">下载</a> ·
  <a href="#欢迎使用fork一起改">Fork</a> ·
  <a href="#本地构建">构建</a>
</p>

<p align="center">
  <img src="docs/preview-home.png" alt="洛雪音乐 AM 主页：榜单卡片、最近播放与热门歌单" width="920">
</p>

---

## 它好在哪

### 1. 原生，而且真的轻

原版洛雪桌面带着一整份 Chromium，安装包通常上百 MB，内存再乘一个浏览器内核。

洛雪音乐 AM 不走这条路。它是 **Rust + Tauri 2 + 系统自带 WebView**：

- macOS 用 `WKWebView`
- Windows 用 Edge `WebView2`
- Linux 用 `WebKitGTK`

没有内置浏览器，没有 Node runtime。Windows 安装包大约 **5 MB**，macOS / Linux 大约 **7 MB**，播放中本进程内存大约 **60 MB**。

> 你要的是播放器，不是再装一个 Chrome。

### 2. Apple Music 风格，而不是又一个后台页面

首页不是表格，不是设置面板堆砌，是按 macOS「音乐」的逻辑来的：

- 半透明侧栏，深浅色跟随系统
- 三张大榜单卡片、最近播放与热门歌单货架
- 顶部 LCD 播放条：封面、细进度条、音质标记
- 全屏播放页由封面取色、缓慢流动；暂停时封面缩小
- 歌词逐字点亮，远处行模糊，支持翻译和罗马音

图标、文字和代码均为原创，与 Apple 无关。戴上耳机之后，它应该看起来像一台 Music。

<p align="center">
  <img src="docs/preview-nowplaying.png" alt="洛雪音乐 AM 全屏播放：封面取色与逐字歌词" width="920">
</p>

### 3. 多源无感切换，歌接着放

导入多个自定义源之后，播放**不用你选源**。

先问首选源；拿不到能出声的链接时，其余源同时抢答，先通过一小段试读的那个立刻接上。自定义源都失败，再换别的平台上的同一首歌（时长相差 5 秒以内才算）。切源发生在后台，歌接着放。

听过的音频会缓存到本地（最多约 2 GB），同一首第二次播放不再走网络。

五个平台都能搜：酷我 / 酷狗 / QQ音乐 / 网易云 / 咪咕。歌单广场、排行榜、我喜欢的音乐、最近播放、自建列表，侧栏歌词和待播清单都在。

<p align="center">
  <img src="docs/preview-browse.png" alt="洛雪音乐 AM 歌单广场" width="920">
</p>

### 4. 源是你的，数据只留在你机器上

本应用不带任何音乐资源。和洛雪音乐一样，播放链接来自你自己导入的**自定义源脚本**：在「设置 → 自定义源」里从文件或链接导入，选中的是首选源，其余预热成备用。

脚本跑在 Rust 内置的 QuickJS 沙盒里，提供与洛雪桌面版 v2 相同的 `globalThis.lx` 接口。沙盒没有文件系统，联网只能走 `lx.request`。

歌单、设置、待播清单都是本地 JSON。没有账号，没有订阅，没有广告，没有功能锁。

<p align="center">
  <img src="docs/preview-search.png" alt="洛雪音乐 AM 搜索" width="920">
</p>

---

## 欢迎使用、Fork、一起改

洛雪音乐 AM 是开源的，拿去用就好。[Apache-2.0](LICENSE)，保留许可声明即可。

- **用**：下载对应平台包，导入你有权使用的自定义源，当日常播放器
- **Fork**：主题、交互、平台适配、源管理，你觉得别扭的地方都可以拆了重做
- **改**：修 bug、补翻译、加功能，直接开 Pull Request。小改动也欢迎

不一定要一次做完美。你改了一点点让它更好用，就值得合进来。

有想法、吐槽、截图反馈，去 [Issues](https://github.com/justxxp/XM-desktop/issues) 说一声。觉得还行的话，点一颗 Star，让更多人看见这个几 MB 的小播放器。

---

## 下载与使用

前往 [Releases](https://github.com/justxxp/XM-desktop/releases) 下载对应平台安装包（GitHub Actions 在三个系统上分别构建，均未签名）：

- **macOS Apple Silicon**：`*_aarch64.dmg`；Intel 选 `*_x64.dmg`。若提示“已损坏 / 无法验证”，终端运行 `xattr -cr "/Applications/LX Music AM.app"` 后再打开
- **Windows**：`*_x64-setup.exe` 或 `*.msi`。SmartScreen 点「更多信息 → 仍要运行」；需要 WebView2（Win10 / 11 一般已自带）
- **Linux**：`.deb` / `.rpm` / `.AppImage`。播放 AAC / M4A 需 `gstreamer1.0-libav`

快捷键：空格播放暂停，⌘/Ctrl+←→ 切歌，⌘/Ctrl+F 搜索，Esc 收起播放页。

---

## 本地构建

Linux 需要 WebKitGTK 开发包（Ubuntu 24.04）：

```bash
sudo apt install libwebkit2gtk-4.1-dev libgtk-3-dev libsoup-3.0-dev librsvg2-dev build-essential
```

```bash
npm install
npm run tauri dev          # 开发
npm run tauri build        # 打包当前系统的安装包
```

### 纯 Web 模式（浏览器打开）

一个终端跑 `npm run bridge`，另一个跑 `npm run dev`，打开 http://127.0.0.1:1420 。加 `?platform=windows`（或 `mac`、`linux`）可预览对应窗口样式。

---

## 赞赏与支持

如果洛雪音乐 AM 对你有帮助，欢迎点一颗 **Star**，也可以请作者喝杯咖啡：

- **GitHub Sponsors**：仓库右上角 **Sponsor**
- **Buy Me a Coffee**：[buymeacoffee.com/bigersmaller](https://buymeacoffee.com/bigersmaller)

| 微信支付 | Buy Me a Coffee |
| :---: | :---: |
| <img src="docs/sponsor-wechat.png" width="200" alt="微信支付赞赏码" /> | <img src="docs/sponsor-bmc.png" width="200" alt="Buy Me a Coffee" /> |

---

## 免责声明

本项目是空壳播放器，不内置、不存储、不分发任何音乐资源。请只导入你有权使用的自定义源，并遵守所在地区的法律和各平台条款。

搜索、榜单、歌单、歌词的接口逻辑移植自 [lx-music-desktop](https://github.com/lyswhut/lx-music-desktop)（Apache-2.0），见 `NOTICE`。界面风格参考 Apple Music，与 Apple 无关。
