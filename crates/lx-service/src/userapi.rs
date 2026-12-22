//! Imported custom sources: stored like LX (`gz_` + zlib/base64).
//!
//! One script is the user's preferred ("active") source; the enabled ones stay
//! loaded as a fallback pool that `Service::music_url` turns to when it fails.
//! Disabled sources keep their script on disk but hold no runtime, so switching
//! them off gives the memory back (each one is a QuickJS context).

use base64::{engine::general_purpose::STANDARD as B64, Engine};
use lx_core::{anyhow, bail, MusicInfo, Result};
use lx_userapi::{parse_script_info, InitInfo, LogLine, ScriptMeta, UpdateAlert, UserApiRuntime};
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// 音质从高到低。前四档是洛雪脚本的约定（128k/320k/flac/flac24bit），
/// 后面几档是 CyShineMusic 那套扩展档位——脚本 `init` 里声明了
/// `master`/`hires`/`192k` 之类就原样透传，不再被白名单吃掉。
pub const QUALITY_ORDER: [&str; 11] =
    ["master", "atmos_plus", "atmos", "hires", "flac24bit", "wav", "ape", "flac", "320k", "192k", "128k"];
/// 不认识的 `want` 就当「无损」起，和以前的行为一致。
const QUALITY_DEFAULT_RANK: usize = 5;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct UserApiInfo {
    pub id: String,
    #[serde(flatten)]
    pub meta: ScriptMeta,
    /// `gz_` + base64(zlib(script)), same as LX.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub script: String,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct ScriptStatus {
    pub id: String,
    /// none | ok | error
    pub status: String,
    /// Switched on: its runtime is loaded and it takes part in playback.
    pub enabled: bool,
    pub message: Option<String>,
    pub ok: u32,
    pub fail: u32,
}

#[derive(Debug, Clone, Serialize, Default)]
#[serde(rename_all = "camelCase")]
pub struct UserApiStatus {
    pub active_id: Option<String>,
    /// none | loading | ok | error
    pub status: String,
    pub message: Option<String>,
    pub sources: Option<InitInfo>,
    /// 所有「已加载」脚本各自的能力表（id → init）。status.sources 只有首选那个，
    /// 设置页要能逐行点开看每个源支持哪些平台/音质，所以这里给全量。
    #[serde(default)]
    pub all_sources: BTreeMap<String, InitInfo>,
    pub alert: Option<UpdateAlert>,
    pub logs: Vec<LogLine>,
    #[serde(default)]
    pub scripts: Vec<ScriptStatus>,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct SourceStat {
    ok: u32,
    fail: u32,
}

/// Laplace-smoothed success rate so a 1/1 source does not outrank a 40/50 one.
fn stat_score(s: &SourceStat) -> f64 {
    (s.ok as f64 + 1.0) / (s.ok as f64 + s.fail as f64 + 2.0)
}

#[derive(Clone)]
struct Stats {
    inner: Arc<Mutex<HashMap<String, SourceStat>>>,
    path: PathBuf,
}

impl Stats {
    fn load(path: PathBuf) -> Self {
        let map: HashMap<String, SourceStat> = std::fs::read(&path).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Self { inner: Arc::new(Mutex::new(map)), path }
    }

    fn record(&self, id: &str, ok: bool) {
        {
            let mut m = self.inner.lock().unwrap();
            let s = m.entry(id.to_string()).or_default();
            if ok {
                s.ok = s.ok.saturating_add(1);
            } else {
                s.fail = s.fail.saturating_add(1);
            }
        }
        self.save();
    }

    fn get(&self, id: &str) -> SourceStat {
        self.inner.lock().unwrap().get(id).cloned().unwrap_or_default()
    }

    fn remove(&self, id: &str) {
        self.inner.lock().unwrap().remove(id);
        self.save();
    }

    fn save(&self) {
        let buf = {
            let Ok(m) = self.inner.lock() else { return };
            match serde_json::to_vec(&*m) {
                Ok(b) => b,
                Err(_) => return,
            }
        };
        let tmp = self.path.with_extension("json.tmp");
        if std::fs::write(&tmp, buf).is_ok() {
            let _ = std::fs::rename(tmp, &self.path);
        }
    }
}

pub struct UserApis {
    dir: PathBuf,
    list: Mutex<Vec<UserApiInfo>>,
    runtimes: Mutex<HashMap<String, Arc<UserApiRuntime>>>,
    errors: Mutex<HashMap<String, String>>,
    status: Mutex<UserApiStatus>,
    logs: Mutex<Vec<LogLine>>,
    stats: Stats,
    /// Ids the user switched off. Absent file = everything enabled, which is
    /// what earlier versions did, so old configs keep loading every source.
    disabled: Mutex<Vec<String>>,
}

fn deflate(script: &str) -> String {
    let mut e = flate2::write::ZlibEncoder::new(Vec::new(), flate2::Compression::default());
    let _ = e.write_all(script.as_bytes());
    format!("gz_{}", B64.encode(e.finish().unwrap_or_default()))
}

fn inflate(stored: &str) -> Result<String> {
    match stored.strip_prefix("gz_") {
        Some(b) => {
            let raw = B64.decode(b)?;
            let mut s = String::new();
            flate2::read::ZlibDecoder::new(&raw[..]).read_to_string(&mut s)?;
            Ok(s)
        }
        None => Ok(stored.to_string()),
    }
}

fn supports_music_url(rt: &UserApiRuntime, platform: &str) -> bool {
    rt.init.sources.get(platform).map(|c| c.actions.iter().any(|a| a == "musicUrl")).unwrap_or(false)
}

/// Qualities to ask `rt` for: from `want` down, ones both the song and the source
/// have, at most two (as LX does).
pub(crate) fn qualities_for(rt: &UserApiRuntime, info: &MusicInfo, want: &str) -> Vec<String> {
    let caps: &[String] = rt.init.sources.get(&info.source).map(|c| c.qualitys.as_slice()).unwrap_or(&[]);
    pick_qualities(info, want, caps)
}

/// 合并档 → 族内最高档位（下载起点）
pub const FAMILY_HEAD: [(&str, &str); 5] = [
    ("master", "master"),
    ("hires", "atmos_plus"),
    ("flac", "wav"),
    ("320k", "320k"),
    ("128k", "192k"),
];

/// 从 want 这一档开始，把该源支持的所有更低档全列出来。
/// 下载用：脚本常「说给了母带、其实给个 ogg」，得一档一档往下验，直到名副其实的那一档。
pub fn qualities_down(rt: &UserApiRuntime, info: &MusicInfo, want: &str) -> Vec<String> {
    let caps: &[String] = rt.init.sources.get(&info.source).map(|c| c.qualitys.as_slice()).unwrap_or(&[]);
    let supported = |q: &str| caps.iter().any(|c| c == q);
    // "best" = 从该源能给的最高档开始往下试（设置里的「最高（自动降档）」就是它）。
    // 以前这里只认具体档位，best 落进 unwrap_or(QUALITY_DEFAULT_RANK=wav)，
    // 于是批量下载永远从「无损」起，母带 / Hi-Res 全被跳过 —— 手动选母带却没事，
    // 因为那条路传的是具体的 "master"。
    // 「一档」不等于「一个档位」：UI 上 Hi-Res 这一档把全景声 / 全景声 Plus 一起合进来了，
    // 无损这一档也含 wav / ape。所以要 Hi-Res 时得从族里最高那个（atmos_plus）开始试，
    // 否则真放在 atmos_plus 上的那份 68 MB 链接永远拿不到，只能一路掉到 flac。
    let head = FAMILY_HEAD.iter().find(|(f, _)| *f == want).map(|(_, h)| *h).unwrap_or(want);
    let start = if want == "best" {
        0
    } else {
        QUALITY_ORDER.iter().position(|q| *q == head).unwrap_or(QUALITY_DEFAULT_RANK)
    };
    let mut out: Vec<String> = QUALITY_ORDER[start..].iter().filter(|q| supported(q)).map(|q| q.to_string()).collect();
    if out.is_empty() && !caps.is_empty() {
        // 这一档及以下脚本都没声明：退回原来那条「要这一档 + 一个更低的备选」的路子
        out = pick_qualities(info, want, caps);
    }
    out
}

fn pick_qualities(info: &MusicInfo, want: &str, caps: &[String]) -> Vec<String> {
    let supported = |q: &str| caps.iter().any(|c| c == q);
    let has = |q: &str| info.meta._qualitys.contains_key(q) || info.meta.qualitys.iter().any(|x| x.ty == q);
    // "best" = 不管设置、直接从该源能给的最高档往下试（下载的「最高（自动）」用）。
    let best = want == "best";
    let start = if best {
        0
    } else {
        QUALITY_ORDER.iter().position(|q| *q == want).unwrap_or(QUALITY_DEFAULT_RANK)
    };
    // 音源自己声明支持这一档，就以它为准 —— 不再拿歌曲元数据否决。
    // CY 的 chooseMusicSourceQuality 就是这么写的，注释也点明了原因：搜索结果/歌单
    // 带回来的 qualitys 经常是残缺的（QQ 尤其缺 master），照它过滤会把母带直接筛没，
    // 结果就是「设置了母带，实际只拿到 Hi-Res」。这里和 CY 对齐：先要这一档，
    // 再挂一个该源支持、更低一档的备选，请求失败时还能退。
    // 「最高（自动）」同理：按音源声明的顺序从高到低全列出来，不拿元数据筛。
    // CY 的 highestMusicSourceQuality 只在音源一个档位都没声明时，才回落到歌曲元数据。
    if best {
        return QUALITY_ORDER.iter().filter(|q| supported(q)).map(|q| q.to_string()).collect();
    }
    if supported(want) {
        let mut out = vec![want.to_string()];
        out.extend(
            QUALITY_ORDER[start + 1..]
                .iter()
                .filter(|q| supported(q))
                .take(1)
                .map(|q| q.to_string()),
        );
        return out;
    }
    QUALITY_ORDER[start..]
        .iter()
        .filter(|q| supported(q) && (info.meta.qualitys.is_empty() || has(q)))
        .take(2)
        .map(|q| q.to_string())
        .collect()
}

impl UserApis {
    pub fn new(dir: PathBuf) -> Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let list: Vec<UserApiInfo> = std::fs::read(dir.join("list.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        let disabled: Vec<String> = std::fs::read(dir.join("disabled.json")).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Self {
            stats: Stats::load(dir.join("stats.json")),
            dir,
            list: Mutex::new(list),
            runtimes: Mutex::new(HashMap::new()),
            errors: Mutex::new(HashMap::new()),
            status: Mutex::new(UserApiStatus { status: "none".into(), ..Default::default() }),
            logs: Mutex::new(Vec::new()),
            disabled: Mutex::new(disabled),
        })
    }

    fn save(&self) -> Result<()> {
        let list = self.list.lock().unwrap();
        let tmp = self.dir.join(".list.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&*list)?)?;
        std::fs::rename(tmp, self.dir.join("list.json"))?;
        Ok(())
    }

    fn saved_active(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join("active")).ok().map(|s| s.trim().to_string()).filter(|s| !s.is_empty())
    }

    pub(crate) fn is_enabled(&self, id: &str) -> bool {
        !self.disabled.lock().unwrap().iter().any(|x| x == id)
    }

    fn save_disabled(&self) -> Result<()> {
        let ids = self.disabled.lock().unwrap().clone();
        let tmp = self.dir.join(".disabled.json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&ids)?)?;
        std::fs::rename(tmp, self.dir.join("disabled.json"))?;
        Ok(())
    }

    /// Enabled source with the best success rate, used when the preferred one
    /// gets switched off and nothing else is picked.
    fn best_enabled(&self) -> Option<String> {
        let ids: Vec<String> = self.list.lock().unwrap().iter().map(|a| a.id.clone()).collect();
        let mut best: Option<(f64, String)> = None;
        for id in ids {
            if !self.is_enabled(&id) {
                continue;
            }
            let s = stat_score(&self.stats.get(&id));
            if best.as_ref().map_or(true, |(b, _)| s > *b) {
                best = Some((s, id));
            }
        }
        best.map(|(_, id)| id)
    }

    /// Switches a source on (loads its runtime into the fallback pool) or off
    /// (drops the runtime, keeps the script on disk). Turning the preferred one
    /// off hands the preference to the best remaining source.
    pub async fn set_enabled(&self, id: &str, on: bool) -> Result<()> {
        if self.list.lock().unwrap().iter().all(|a| a.id != id) {
            bail!("找不到这个自定义源");
        }
        if on {
            self.disabled.lock().unwrap().retain(|x| x != id);
            self.save_disabled()?;
            if self.status.lock().unwrap().active_id.is_none() {
                self.activate(Some(id)).await;
            } else {
                let _ = self.start_id(id).await;
            }
            return Ok(());
        }
        {
            let mut d = self.disabled.lock().unwrap();
            if !d.iter().any(|x| x == id) {
                d.push(id.to_string());
            }
        }
        self.save_disabled()?;
        self.runtimes.lock().unwrap().remove(id);
        self.errors.lock().unwrap().remove(id);
        if self.status.lock().unwrap().active_id.as_deref() == Some(id) {
            let next = self.best_enabled();
            self.activate(next.as_deref()).await;
        }
        Ok(())
    }

    pub(crate) fn runtime_of(&self, id: &str) -> Option<Arc<UserApiRuntime>> {
        self.runtimes.lock().unwrap().get(id).cloned()
    }

    pub(crate) fn name_of(&self, id: &str) -> String {
        self.list
            .lock()
            .unwrap()
            .iter()
            .find(|a| a.id == id)
            .map(|a| a.meta.name.clone())
            .or_else(|| self.runtime_of(id).map(|rt| rt.meta.name.clone()))
            .unwrap_or_else(|| id.to_string())
    }

    pub(crate) fn active_id(&self) -> Option<String> {
        self.status.lock().unwrap().active_id.clone()
    }

    pub(crate) fn loaded(&self) -> usize {
        self.runtimes.lock().unwrap().len()
    }

    pub(crate) fn record(&self, id: &str, ok: bool) {
        self.stats.record(id, ok);
    }

    /// Loaded sources that can resolve `platform`: the preferred one always first
    /// (the user picked it), the rest by success rate. A bad streak never demotes
    /// the preferred source: "not on this platform" or a region block counts as a
    /// failure too, and once demoted it would be asked last for every song.
    pub(crate) fn ranked_ids(&self, platform: &str) -> Vec<String> {
        let primary = self.status.lock().unwrap().active_id.clone();
        let runtimes = self.runtimes.lock().unwrap();
        let mut rest: Vec<(f64, String)> = runtimes
            .iter()
            .filter(|(id, rt)| Some(id.as_str()) != primary.as_deref() && supports_music_url(rt, platform))
            .map(|(id, _)| (stat_score(&self.stats.get(id)), id.clone()))
            .collect();
        rest.sort_by(|a, b| b.0.partial_cmp(&a.0).unwrap_or(std::cmp::Ordering::Equal).then(a.1.cmp(&b.1)));
        let mut out = Vec::new();
        if let Some(p) = primary {
            if runtimes.get(&p).is_some_and(|rt| supports_music_url(rt, platform)) {
                out.push(p);
            }
        }
        out.extend(rest.into_iter().map(|(_, id)| id));
        out
    }

    pub(crate) fn note(&self, message: &str) {
        self.logs.lock().unwrap().push(LogLine { level: "info".into(), message: message.to_string() });
    }

    fn script_snapshot(&self) -> Vec<ScriptStatus> {
        let disabled = self.disabled.lock().unwrap().clone();
        let list = self.list.lock().unwrap();
        let runtimes = self.runtimes.lock().unwrap();
        let errors = self.errors.lock().unwrap();
        list.iter()
            .map(|a| {
                let st = self.stats.get(&a.id);
                let (status, message) = if runtimes.contains_key(&a.id) {
                    ("ok".into(), None)
                } else if let Some(m) = errors.get(&a.id) {
                    ("error".into(), Some(m.clone()))
                } else {
                    ("none".into(), None)
                };
                ScriptStatus {
                    id: a.id.clone(),
                    status,
                    enabled: !disabled.iter().any(|x| x == &a.id),
                    message,
                    ok: st.ok,
                    fail: st.fail,
                }
            })
            .collect()
    }

    /// Metadata only (no script bodies).
    pub fn list(&self) -> Vec<UserApiInfo> {
        self.list.lock().unwrap().iter().map(|a| UserApiInfo { script: String::new(), ..a.clone() }).collect()
    }

    pub async fn import(&self, script: &str) -> Result<UserApiInfo> {
        let info = self.import_sync(script)?;
        // A freshly imported source is enabled; it becomes the preferred one only
        // when nothing is preferred yet, so re-importing never steals playback.
        if self.status.lock().unwrap().active_id.is_some() {
            let _ = self.start_id(&info.id).await;
        } else {
            self.activate(Some(&info.id)).await;
        }
        Ok(UserApiInfo { script: String::new(), ..info })
    }

    /// All imported sources with their compressed scripts — the export payload.
    pub fn export_all(&self) -> Result<Vec<UserApiInfo>> {
        Ok(self.list.lock().unwrap().clone())
    }

    /// Bulk import for user-data restore. Skips entries whose compressed script
    /// is already present (dedupe by content), and entries without a script.
    /// Returns how many were actually imported; the caller restarts runtimes.
    pub fn import_all(&self, items: &[UserApiInfo]) -> Result<usize> {
        let mut n = 0;
        for item in items {
            if item.script.is_empty() {
                continue;
            }
            let script = match inflate(&item.script) {
                Ok(s) => s,
                Err(e) => return Err(e),
            };
            match self.import_sync(&script) {
                Ok(_) => n += 1,
                // 同内容去重失败是预期路径，不是错误
                Err(e) if e.to_string().contains("相同") => {}
                Err(e) => return Err(e),
            }
        }
        Ok(n)
    }

    fn import_sync(&self, script: &str) -> Result<UserApiInfo> {
        let meta = parse_script_info(script)?;
        let stored = deflate(script);
        let mut list = self.list.lock().unwrap();
        if let Some(dup) = list.iter().find(|a| a.script == stored) {
            bail!("导入失败，脚本内容与已有的源「{}」相同", dup.meta.name);
        }
        let id = format!("user_api_{}_{}", lx_core::util::now_ms() % 1000, lx_core::util::now_ms());
        let info = UserApiInfo { id, meta, script: stored };
        list.push(info.clone());
        drop(list);
        self.save()?;
        Ok(info)
    }

    pub async fn remove(&self, id: &str) -> Result<()> {
        if self.status.lock().unwrap().active_id.as_deref() == Some(id) {
            self.activate(None).await;
        }
        self.list.lock().unwrap().retain(|a| a.id != id);
        self.runtimes.lock().unwrap().remove(id);
        self.errors.lock().unwrap().remove(id);
        self.stats.remove(id);
        self.disabled.lock().unwrap().retain(|x| x != id);
        let _ = self.save_disabled();
        self.save()
    }

    pub fn active(&self) -> Option<Arc<UserApiRuntime>> {
        let id = self.status.lock().unwrap().active_id.clone()?;
        self.runtime_of(&id)
    }

    pub fn status(&self) -> UserApiStatus {
        let mut s = self.status.lock().unwrap().clone();
        s.scripts = self.script_snapshot();
        let guard = self.runtimes.lock().unwrap();
        s.all_sources = guard.iter().map(|(id, rt)| (id.clone(), rt.init.clone())).collect();
        let runtimes: Vec<Arc<UserApiRuntime>> = guard.values().cloned().collect();
        drop(guard);
        if let Some(rt) = self.active() {
            s.alert = rt.update_alert();
        }
        let mut logs = self.logs.lock().unwrap();
        for rt in runtimes {
            let name = rt.meta.name.clone();
            logs.extend(rt.take_logs().into_iter().map(|mut line| {
                line.message = format!("[{name}] {}", line.message);
                line
            }));
        }
        let n = logs.len();
        if n > 200 {
            logs.drain(..n - 200);
        }
        s.logs = logs.clone();
        s
    }

    pub async fn restore(&self) {
        let ids: Vec<String> = self.list.lock().unwrap().iter().map(|a| a.id.clone()).filter(|id| self.is_enabled(id)).collect();
        let saved = self.saved_active().filter(|id| ids.iter().any(|x| x == id));
        let primary = saved.or_else(|| self.best_enabled());
        match primary {
            Some(ref id) => self.activate(Some(id.as_str())).await,
            None => {
                *self.status.lock().unwrap() = UserApiStatus { status: "none".into(), ..Default::default() };
                return;
            }
        }
        let others: Vec<String> = ids.into_iter().filter(|id| Some(id.as_str()) != primary.as_deref()).collect();
        let futs: Vec<_> = others.iter().map(|id| self.start_id(id)).collect();
        let _ = futures::future::join_all(futs).await;
    }

    /// Starts `id` if needed and remembers it as the preferred source (or clears it).
    /// Other already-loaded scripts stay in the fallback pool.
    pub async fn activate(&self, id: Option<&str>) {
        self.logs.lock().unwrap().clear();
        let _ = std::fs::write(self.dir.join("active"), id.unwrap_or(""));
        let Some(id) = id else {
            *self.status.lock().unwrap() = UserApiStatus { status: "none".into(), ..Default::default() };
            return;
        };
        *self.status.lock().unwrap() = UserApiStatus { active_id: Some(id.into()), status: "loading".into(), ..Default::default() };
        match self.start_id(id).await {
            Ok(rt) => {
                let mut st = self.status.lock().unwrap();
                st.status = "ok".into();
                st.sources = Some(rt.init.clone());
                st.message = None;
                st.active_id = Some(id.into());
            }
            Err(e) => {
                let mut st = self.status.lock().unwrap();
                st.status = "error".into();
                st.message = Some(format!("{e:#}"));
                st.active_id = Some(id.into());
            }
        }
    }

    async fn start_id(&self, id: &str) -> Result<Arc<UserApiRuntime>> {
        if let Some(rt) = self.runtime_of(id) {
            return Ok(rt);
        }
        let info = self.list.lock().unwrap().iter().find(|a| a.id == id).cloned().ok_or_else(|| anyhow!("找不到这个自定义源"))?;
        let script = inflate(&info.script)?;
        match UserApiRuntime::start(script, info.meta, tokio::runtime::Handle::current()).await {
            Ok(rt) => {
                let rt = Arc::new(rt);
                self.runtimes.lock().unwrap().insert(id.to_string(), rt.clone());
                self.errors.lock().unwrap().remove(id);
                Ok(rt)
            }
            Err(e) => {
                self.errors.lock().unwrap().insert(id.to_string(), format!("{e:#}"));
                Err(e)
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn score_prefers_reliable_history() {
        assert!(stat_score(&SourceStat { ok: 40, fail: 10 }) > stat_score(&SourceStat { ok: 1, fail: 0 }));
        assert!(stat_score(&SourceStat { ok: 0, fail: 0 }) > stat_score(&SourceStat { ok: 0, fail: 5 }));
        assert!(stat_score(&SourceStat { ok: 9, fail: 1 }) > stat_score(&SourceStat { ok: 2, fail: 2 }));
    }

    #[test]
    fn qualities_walk_down_within_song_and_source() {
        let mut info = MusicInfo::online("kw", "1", "a", "b");
        info.push_quality("320k", None, None);
        info.push_quality("128k", None, None);
        let all: Vec<String> = QUALITY_ORDER.iter().map(|q| q.to_string()).collect();
        // 音源声明支持 flac 时就走 flac，不拿歌曲元数据（常常残缺）否决它 ——
        // 这是和 CY 的 chooseMusicSourceQuality 对齐后的行为，旧断言是拿元数据筛的时代留下的。
        assert_eq!(pick_qualities(&info, "flac", &all), vec!["flac", "320k"]);
        // 备选取「下一个更低且音源支持的档」，11 档顺序里 320k 下面是 192k
        assert_eq!(pick_qualities(&info, "320k", &all), vec!["320k", "192k"]);
        assert_eq!(pick_qualities(&info, "128k", &all), vec!["128k"]);
        // A source with only 128k still gets asked for it.
        assert_eq!(pick_qualities(&info, "flac", &["128k".to_string()]), vec!["128k"]);
    }

    #[test]
    fn qualities_pass_extended_tiers_through() {
        // 脚本 `init` 里声明了母带/192k 时，按扩展档位走，而不是被 4 档白名单吃掉
        let mut info = MusicInfo::online("kw", "1", "a", "b");
        for q in ["master", "flac24bit", "320k", "128k"] {
            info.push_quality(q, None, None);
        }
        let caps: Vec<String> = ["master", "flac", "320k", "128k"].iter().map(|q| q.to_string()).collect();
        // 备选那一档取「音源支持的下一个更低档」，caps 里没有 flac24bit，落到 flac
        assert_eq!(pick_qualities(&info, "master", &caps), vec!["master", "flac"]);
        assert_eq!(pick_qualities(&info, "best", &caps), vec!["master", "flac", "320k", "128k"]);
    }
}
