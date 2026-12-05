//! lx 音源 provider：把洛雪五家源（tx/kw/kg/wy/mg）接进 YAQMC 的 provider 契约。
//!
//! 阶段一（当前）：搜索 + 歌曲信息 + 歌词。
//! 阶段二：`resolve` 走自定义源（Kotlin QuickJS 桥）取播放地址。

use std::collections::HashMap;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};

use async_trait::async_trait;
use lx_core::models::{MusicInfo, MusicMeta};
use yaqmc_provider_api::model::{
    AlbumSummary, ArtistSummary, Artwork, LyricDocument, LyricLine,
    LyricMetadata, LyricSyncMode, LyricWord, ProviderTrackReference, Song, SongAvailability,
};
use yaqmc_provider_api::{
    AccountCapabilities, AccountSnapshot, AccountState, Album, AreaFeed, Artist, ArtistCatalogPage, AudioCodec, AudioFormatInfo,
    AudioQuality, AudioQualityPreference, CacheStats, CatalogProviderCapabilities,
    CatalogSearchKind, DiscoverFeed, HomeCacheRead, HomeFeed, LibrarySnapshot, MusicProvider, Page,
    PlaybackSourceError, PlaybackSourceResolver, ProviderAccount, ProviderCommandError,
    ProviderResult, ProviderStatus, RecommendationBatch, RecommendationRequest,
    ResolvedPlaybackSource, SearchResult, ShareTarget,
};

fn unsupported(what: &str) -> ProviderCommandError {
    ProviderCommandError {
        code: "unsupported-operation".to_owned(),
        message: format!("lx 音源暂不支持{what}"),
        retryable: false,
    }
}

fn no_login() -> ProviderCommandError {
    ProviderCommandError {
        code: "unsupported-operation".to_owned(),
        message: "lx 音源无需登录".to_owned(),
        retryable: false,
    }
}

/// 自定义源算出的播放地址（带过期时间）
#[derive(Clone)]
struct UrlEntry {
    url: String,
    expires_at_ms: Option<u64>,
    headers: Vec<(String, String)>,
    /// 实测 content-type（代理链 URL 没有扩展名，只能靠它判格式）
    mime_type: Option<String>,
}

pub struct LxProvider {
    http: reqwest::Client,
    urls: Mutex<HashMap<String, UrlEntry>>,
    preferred: Mutex<AudioQualityPreference>,
    generation: AtomicU64,
    songs: Mutex<HashMap<String, MusicInfo>>,
}

impl LxProvider {
    pub fn new() -> Arc<Self> {
        Arc::new(Self {
            http: reqwest::Client::builder()
                .user_agent("LXAM/0.1 (Android)")
                .build()
                .unwrap_or_default(),
            preferred: Mutex::new(AudioQualityPreference::Automatic),
            urls: Mutex::new(HashMap::new()),
            generation: AtomicU64::new(0),
            songs: Mutex::new(HashMap::new()),
        })
    }

    fn remember(&self, info: &MusicInfo) {
        let mut map = self.songs.lock().unwrap_or_else(|e| e.into_inner());
        if map.len() > 4000 {
            map.clear();
        }
        map.insert(info.id.clone(), info.clone());
    }

    fn recall(&self, id: &str) -> Option<MusicInfo> {
        self.songs.lock().unwrap_or_else(|e| e.into_inner()).get(id).cloned()
    }

    fn caps(&self) -> CatalogProviderCapabilities {
        CatalogProviderCapabilities {
            search: true,
            album: false,
            artist: false,
            playlist: false,
            lyrics: true,
            word_timed_lyrics: true,
            streaming: true,
            quality_selection: true,
        }
    }

    async fn search_one(
        &self,
        source: &str,
        keyword: &str,
        page: u32,
        limit: u32,
    ) -> anyhow::Result<lx_core::models::SearchResult> {
        match source {
            "tx" => lx_tx::search(keyword, page, limit).await,
            "kw" => lx_kw::search(keyword, page, limit).await,
            "kg" => lx_kg::search(keyword, page, limit).await,
            "wy" => lx_wy::search(keyword, page, limit).await,
            "mg" => lx_mg::search(keyword, page, limit).await,
            other => anyhow::bail!("未知音源 {other}"),
        }
    }

    async fn songlist_tags(&self, source: &str) -> anyhow::Result<lx_core::models::TagsResult> {
        match source {
            "tx" => lx_tx::songlist_tags().await,
            "kw" => lx_kw::songlist_tags().await,
            "kg" => lx_kg::songlist_tags().await,
            "wy" => lx_wy::songlist_tags().await,
            "mg" => lx_mg::songlist_tags().await,
            other => anyhow::bail!("未知音源 {other}"),
        }
    }

    async fn songlist_list(
        &self,
        source: &str,
        sort: &str,
        tag: &str,
        page: u32,
    ) -> anyhow::Result<lx_core::models::SongListPage> {
        match source {
            "tx" => lx_tx::songlist_list(sort, tag, page).await,
            "kw" => lx_kw::songlist_list(sort, tag, page).await,
            "kg" => lx_kg::songlist_list(sort, tag, page).await,
            "wy" => lx_wy::songlist_list(sort, tag, page).await,
            "mg" => lx_mg::songlist_list(sort, tag, page).await,
            other => anyhow::bail!("未知音源 {other}"),
        }
    }

    async fn leaderboards(&self, source: &str) -> anyhow::Result<Vec<lx_core::models::BoardItem>> {
        match source {
            "tx" => lx_tx::leaderboards().await,
            "kw" => lx_kw::leaderboards().await,
            "kg" => lx_kg::leaderboards().await,
            "wy" => lx_wy::leaderboards().await,
            "mg" => lx_mg::leaderboards().await,
            other => anyhow::bail!("未知音源 {other}"),
        }
    }

    async fn songlist_detail(&self, source: &str, id: &str, page: u32) -> anyhow::Result<lx_core::models::SongListDetail> {
        match source {
            "tx" => lx_tx::songlist_detail(id, page).await,
            "kw" => lx_kw::songlist_detail(id, page).await,
            "kg" => lx_kg::songlist_detail(id, page).await,
            "wy" => lx_wy::songlist_detail(id, page).await,
            "mg" => lx_mg::songlist_detail(id, page).await,
            other => anyhow::bail!("未知音源 {other}"),
        }
    }

    async fn leaderboard_list(&self, source: &str, id: &str, page: u32) -> anyhow::Result<lx_core::models::BoardListResult> {
        match source {
            "tx" => lx_tx::leaderboard_list(id, page).await,
            "kw" => lx_kw::leaderboard_list(id, page).await,
            "kg" => lx_kg::leaderboard_list(id, page).await,
            "wy" => lx_wy::leaderboard_list(id, page).await,
            "mg" => lx_mg::leaderboard_list(id, page).await,
            other => anyhow::bail!("未知音源 {other}"),
        }
    }

    async fn lyric_one(&self, info: &MusicInfo) -> anyhow::Result<lx_core::models::LyricInfo> {
        match info.source.as_str() {
            "tx" => lx_tx::lyric(info).await,
            "kw" => lx_kw::lyric(info).await,
            "kg" => lx_kg::lyric(info).await,
            "wy" => lx_wy::lyric(info).await,
            "mg" => lx_mg::lyric(info).await,
            other => anyhow::bail!("未知音源 {other}"),
        }
    }
}

/// 取某个榜单的前若干首（供并发调用，不依赖 &self）
async fn board_songs(source: &str, bang: &str, take: usize) -> anyhow::Result<Vec<MusicInfo>> {
    let list = match source {
        "tx" => lx_tx::leaderboard_list(bang, 1).await?.list,
        "kw" => lx_kw::leaderboard_list(bang, 1).await?.list,
        "kg" => lx_kg::leaderboard_list(bang, 1).await?.list,
        "wy" => lx_wy::leaderboard_list(bang, 1).await?.list,
        "mg" => lx_mg::leaderboard_list(bang, 1).await?.list,
        other => anyhow::bail!("未知音源 {other}"),
    };
    Ok(list.into_iter().take(take).collect())
}

/// 封面 URL 按平台补尺寸（酷我要加 /300、网易要 ?param、QQ 要 T00xRxNxN…）
fn cover_for(source: &str, url: &str, px: u32) -> String {
    if url.is_empty() {
        return String::new();
    }
    match source {
        "tx" => lx_tx::resize_pic(url, px),
        "kw" => lx_kw::resize_pic(url, px),
        "kg" => lx_kg::resize_pic(url, px),
        "wy" => lx_wy::resize_pic(url, px),
        "mg" => lx_mg::resize_pic(url, px),
        _ => url.to_owned(),
    }
}

fn source_label(source: &str) -> &'static str {
    match source {
        "tx" => "QQ音乐",
        "kw" => "酷我",
        "kg" => "酷狗",
        "wy" => "网易云",
        "mg" => "咪咕",
        _ => "洛雪",
    }
}

fn artwork_of(src: String, alt: &str) -> Artwork {
    Artwork { src, alt: alt.to_owned(), dominant_color: String::new(), variants: Vec::new() }
}

fn split_artists(singer: &str) -> Vec<ArtistSummary> {
    let parts: Vec<&str> = singer
        .split(|c: char| matches!(c, '/' | '、' | '&' | ';' | ','))
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .collect();
    let list = if parts.is_empty() { vec![singer.trim()] } else { parts };
    list.into_iter()
        .map(|name| ArtistSummary { id: name.to_owned(), name: name.to_owned() })
        .collect()
}

fn rank(q: AudioQuality) -> u8 {
    match q {
        AudioQuality::Standard => 0,
        AudioQuality::High => 1,
        AudioQuality::Lossless => 2,
        AudioQuality::HiRes => 3,
        AudioQuality::Master => 4,
    }
}

fn quality_of(meta: &MusicMeta) -> (AudioQuality, Vec<AudioFormatInfo>) {
    let mut best = AudioQuality::Standard;
    let mut formats = Vec::new();
    for q in &meta.qualitys {
        let (quality, codec, lossless) = match q.ty.as_str() {
            "flac24bit" => (AudioQuality::HiRes, AudioCodec::Flac, true),
            "flac" => (AudioQuality::Lossless, AudioCodec::Flac, true),
            "320k" => (AudioQuality::High, AudioCodec::Mp3, false),
            "192k" => (AudioQuality::High, AudioCodec::Aac, false),
            _ => (AudioQuality::Standard, AudioCodec::Mp3, false),
        };
        if rank(quality) > rank(best) {
            best = quality;
        }
        formats.push(AudioFormatInfo { quality, codec, bitrate_kbps: None, sample_rate_hz: None, bit_depth: None, lossless });
    }
    (best, formats)
}

/// 各平台给脚本用的歌曲 id（洛雪约定）：
/// kw 用 rid（带 MUSIC_ 前缀）、kg 用 hash、tx 用 songmid、wy 用 song_id、mg 用 copyrightId
fn platform_media_id(info: &MusicInfo) -> String {
    // 与官方洛雪一致：songmid 一律用平台裸 id
    // kw=rid 数字、kg=audio id、tx=songmid、wy=song id、mg=copyrightId
    info.meta.song_id.clone()
}

fn to_song(info: &MusicInfo) -> Song {
    let (quality, audio_formats) = quality_of(&info.meta);
    let duration_ms = info
        .interval
        .as_deref()
        .and_then(|s| s.split_once(':'))
        .map(|(m, s)| m.trim().parse::<u64>().unwrap_or(0) * 60_000 + s.trim().parse::<u64>().unwrap_or(0) * 1000)
        .unwrap_or(0);
    Song {
        id: info.id.clone(),
        title: info.name.clone(),
        artists: split_artists(&info.singer),
        album: AlbumSummary { id: info.meta.album_id.clone().unwrap_or_default(), title: info.meta.album_name.clone() },
        artwork: Artwork {
            src: cover_for(&info.source, &info.meta.pic_url.clone().unwrap_or_default(), 500),
            alt: info.name.clone(),
            dominant_color: String::new(),
            variants: Vec::new(),
        },
        duration_ms,
        track_number: 0,
        is_favorite: false,
        quality,
        availability: SongAvailability::Available,
        audio_formats,
        playback_capability: None,
        provider: Some(ProviderTrackReference {
            provider_id: "lx".to_owned(),
            origin_provider_id: None,
            profile_id: yaqmc_provider_api::DEFAULT_PROFILE_ID.to_owned(),
            track_id: info.id.clone(),
            numeric_id: None,
            album_id: info.meta.album_id.clone(),
            media_id: Some(platform_media_id(info)),
            source_fields: Some(serde_json::json!({
                "hash": info.meta.hash.clone().unwrap_or_default(),
                "albumId": info.meta.album_id.clone().unwrap_or_default(),
                "songmid": info.meta.song_id.clone(),
                "song_id": info.meta.song_id.clone(),
                "qualitys": info.meta.qualitys.iter().map(|q| q.ty.clone()).collect::<Vec<String>>(),
            })),
        }),
    }
}

fn ts_of(line: &str) -> Option<u64> {
    let rest = line.strip_prefix('[')?;
    let (stamp, _) = rest.split_once(']')?;
    let (m, s) = stamp.split_once(':')?;
    let minutes: u64 = m.trim().parse().ok()?;
    let (sec, frac) = match s.split_once('.') {
        Some((sec, frac)) => (sec, frac),
        None => (s, ""),
    };
    let seconds: u64 = sec.trim().parse().ok()?;
    let millis = match frac.len() {
        0 => 0,
        1 => frac.parse::<u64>().ok()? * 100,
        2 => frac.parse::<u64>().ok()? * 10,
        _ => frac.get(0..3)?.parse::<u64>().ok()?,
    };
    Some(minutes * 60_000 + seconds * 1_000 + millis)
}

fn parse_plain(text: &str) -> Vec<(u64, String)> {
    text.lines()
        .filter_map(|l| {
            let ms = ts_of(l)?;
            let body = l.split_once(']').map(|(_, b)| b.trim().to_owned())?;
            if body.is_empty() { None } else { Some((ms, body)) }
        })
        .collect()
}

/// LX 逐字格式：`[mm:ss.xxx]<offsetMs,durMs>字<offsetMs,durMs>字…`
fn parse_word_timed(text: &str) -> Vec<LyricLine> {
    let mut out = Vec::new();
    for l in text.lines() {
        let Some(base) = ts_of(l) else { continue };
        let body = l.split_once(']').map(|(_, b)| b).unwrap_or("");
        let mut words = Vec::new();
        let mut text_all = String::new();
        let mut rest = body;
        while let Some(open) = rest.find('<') {
            let Some(close) = rest[open..].find('>') else { break };
            let tag = &rest[open + 1..open + close];
            let chunk = &rest[open + close + 1..];
            let end = chunk.find('<').unwrap_or(chunk.len());
            let word = &chunk[..end];
            let mut it = tag.split(',');
            let offset: u64 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            let dur: u64 = it.next().and_then(|v| v.trim().parse().ok()).unwrap_or(0);
            if !word.is_empty() {
                words.push(LyricWord { start_ms: base + offset, end_ms: base + offset + dur, text: word.to_owned() });
                text_all.push_str(word);
            }
            rest = &chunk[end..];
        }
        if words.is_empty() { continue }
        out.push(LyricLine {
            id: base.to_string(),
            start_ms: Some(base),
            end_ms: None,
            text: text_all,
            translation: None,
            romanization: None,
            vocalist_id: None,
            words,
        });
    }
    out
}

fn build_lyric_document(song_id: &str, lyric: &lx_core::models::LyricInfo) -> LyricDocument {
    let mut lines = lyric
        .lxlyric
        .as_deref()
        .filter(|s| !s.trim().is_empty())
        .map(parse_word_timed)
        .unwrap_or_default();
    let sync_mode = if lines.is_empty() { LyricSyncMode::Line } else { LyricSyncMode::Word };
    if lines.is_empty() {
        let trans: HashMap<u64, String> = lyric
            .tlyric
            .as_deref()
            .map(|t| parse_plain(t).into_iter().collect())
            .unwrap_or_default();
        lines = parse_plain(lyric.lyric.as_str())
            .into_iter()
            .map(|(ms, text)| LyricLine {
                id: ms.to_string(),
                start_ms: Some(ms),
                end_ms: None,
                text,
                translation: trans.get(&ms).cloned(),
                romanization: None,
                vocalist_id: None,
                words: Vec::new(),
            })
            .collect();
    } else if let Some(t) = lyric.tlyric.as_deref() {
        let plain = parse_plain(t);
        for line in &mut lines {
            let base = line.start_ms.unwrap_or(0) as i64;
            if let Some((_, text)) = plain.iter().min_by_key(|(ms, _)| (*ms as i64 - base).abs()) {
                line.translation = Some(text.clone());
            }
        }
    }
    LyricDocument {
        comments: Vec::new(),
        song_id: song_id.to_owned(),
        sync_mode,
        metadata: LyricMetadata { source_label: "lx".to_owned(), language: None, translated_language: None, offset_ms: 0 },
        vocalists: Vec::new(),
        lines,
    }
}

#[async_trait]
impl PlaybackSourceResolver for LxProvider {
    async fn resolve(&self, song: &Song) -> Result<ResolvedPlaybackSource, PlaybackSourceError> {
        // URL 由 Kotlin 侧 QuickJS 引擎算好后通过 put_url 注入
        let entry = self
            .urls
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .get(&song.id)
            .cloned()
            .ok_or(PlaybackSourceError::UrlUnavailable)?;
        let now = std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .map(|d| d.as_millis() as u64)
            .unwrap_or(0);
        if let Some(exp) = entry.expires_at_ms {
            if now >= exp {
                return Err(PlaybackSourceError::UrlExpired);
            }
        }
        let lower = entry.url.to_lowercase();
        let (format, mime) = match entry.mime_type.as_deref() {
            Some(m) if m.contains("flac") => (yaqmc_provider_api::AudioFormat::Flac, "audio/flac"),
            Some(m) if m.contains("mp4") || m.contains("aac") => (yaqmc_provider_api::AudioFormat::Aac, "audio/mp4"),
            Some(m) if m.contains("wav") => (yaqmc_provider_api::AudioFormat::Wav, "audio/wav"),
            Some(m) if m.contains("mpeg") || m.contains("mp3") => (yaqmc_provider_api::AudioFormat::Mp3, "audio/mpeg"),
            _ => {
                if lower.contains(".flac") {
                    (yaqmc_provider_api::AudioFormat::Flac, "audio/flac")
                } else if lower.contains(".m4a") || lower.contains(".aac") {
                    (yaqmc_provider_api::AudioFormat::Aac, "audio/mp4")
                } else if lower.contains(".wav") {
                    (yaqmc_provider_api::AudioFormat::Wav, "audio/wav")
                } else {
                    (yaqmc_provider_api::AudioFormat::Mp3, "audio/mpeg")
                }
            }
        };
        Ok(ResolvedPlaybackSource {
            cache_key: format!("lx:{}", song.id),
            location: yaqmc_provider_api::PlaybackLocation::Http {
                url: entry.url.clone(),
                headers: entry.headers.clone(),
            },
            format,
            mime_type: Some(mime.to_owned()),
            quality_label: format!("{:?}", song.quality).to_lowercase(),
            bitrate_kbps: None,
            sample_rate_hz: None,
            bit_depth: None,
            content_length: None,
            supports_range: true,
            expires_at_ms: entry.expires_at_ms,
            timeline_offset_ms: 0,
            timeline_end_ms: Some(song.duration_ms),
            is_preview: false,
            selection: yaqmc_provider_api::PlaybackSourceSelection {
                requested_quality: *self.preferred.lock().unwrap_or_else(|e| e.into_inner()),
                resolved_quality: song.quality,
                fallback_reason: None,
                preview: false,
                quality_capabilities: Vec::new(),
            },
            epoch_guard: yaqmc_provider_api::PlaybackEpochGuard::unrestricted(),
        })
    }
}

#[async_trait]
impl ProviderAccount for LxProvider {
    fn account_generation(&self) -> u64 {
        self.generation.load(Ordering::Relaxed)
    }

    async fn account_snapshot(&self) -> AccountSnapshot {
        AccountSnapshot {
            account: AccountState::Guest { profile: (), entitlement: () },
            provider_id: "lx".to_owned(),
            profile_id: yaqmc_provider_api::DEFAULT_PROFILE_ID.to_owned(),
            revision: 0,
            capabilities: AccountCapabilities {
                qr_login: false,
                favorite_read: false,
                favorite_write: false,
                playlist_read: false,
                playlist_write: false,
                recent_history_read: false,
            },
        }
    }

    async fn favorite_songs(&self, _cursor: Option<String>, _limit: u32) -> ProviderResult<Page<Song>> {
        Err(unsupported("账号收藏"))
    }
    async fn account_playlists(&self, _cursor: Option<String>, _limit: u32) -> ProviderResult<Page<yaqmc_provider_api::AccountPlaylistSummary>> {
        Err(unsupported("账号歌单"))
    }
    async fn account_playlist_tracks(&self, _playlist: yaqmc_provider_api::AccountPlaylistSummary, _cursor: Option<String>, _limit: u32) -> ProviderResult<yaqmc_provider_api::AccountPlaylistDetail> {
        Err(unsupported("账号歌单详情"))
    }
    async fn account_recently_played(&self, _cursor: Option<String>, _limit: u32) -> ProviderResult<Page<yaqmc_provider_api::RemotePlayHistoryItem>> {
        Err(unsupported("最近播放"))
    }
    async fn set_favorite(&self, _request: yaqmc_provider_api::FavoriteMutationRequest) -> ProviderResult<yaqmc_provider_api::FavoriteMutationResult> {
        Err(unsupported("收藏"))
    }
    async fn create_playlist(&self, _request: yaqmc_provider_api::CreatePlaylistRequest) -> ProviderResult<yaqmc_provider_api::PlaylistMutationResult> {
        Err(unsupported("建歌单"))
    }
    async fn rename_playlist(&self, _request: yaqmc_provider_api::RenamePlaylistRequest) -> ProviderResult<yaqmc_provider_api::PlaylistMutationResult> {
        Err(unsupported("改歌单名"))
    }
    async fn add_playlist_track(&self, _request: yaqmc_provider_api::PlaylistTrackMutationRequest) -> ProviderResult<yaqmc_provider_api::PlaylistMutationResult> {
        Err(unsupported("加歌"))
    }
    async fn remove_playlist_track(&self, _request: yaqmc_provider_api::PlaylistTrackMutationRequest) -> ProviderResult<yaqmc_provider_api::PlaylistMutationResult> {
        Err(unsupported("移歌"))
    }
    async fn delete_playlist(&self, _request: yaqmc_provider_api::DeletePlaylistRequest) -> ProviderResult<yaqmc_provider_api::PlaylistMutationResult> {
        Err(unsupported("删歌单"))
    }
    async fn set_playlist_collected(&self, _request: yaqmc_provider_api::CollectPlaylistRequest) -> ProviderResult<yaqmc_provider_api::PlaylistMutationResult> {
        Err(unsupported("收藏歌单"))
    }
    async fn start_qr_login(&self) -> ProviderResult<AccountSnapshot> {
        Err(no_login())
    }
    async fn prepare_oauth_login(&self, _provider: yaqmc_provider_api::OAuthLoginProvider) -> ProviderResult<yaqmc_provider_api::OAuthPrepareResult> {
        Err(no_login())
    }
    async fn complete_oauth_login(&self, _attempt_id: &str, _callback_url: reqwest::Url) -> ProviderResult<AccountSnapshot> {
        Err(no_login())
    }
    async fn cancel_oauth_login(&self, _attempt_id: &str) -> ProviderResult<AccountSnapshot> {
        Err(no_login())
    }
    async fn heartbeat_qr_login(&self, _attempt_id: String, _owner_lease_id: String) -> ProviderResult<AccountSnapshot> {
        Err(no_login())
    }
    async fn is_oauth_login(&self, _attempt_id: &str) -> bool {
        false
    }
    async fn cancel_qr_login(&self, _attempt_id: String) -> ProviderResult<AccountSnapshot> {
        Err(no_login())
    }
    async fn refresh_qr_login(&self, _attempt_id: Option<String>) -> ProviderResult<AccountSnapshot> {
        Err(no_login())
    }
    async fn restore_session(&self) {}
    async fn sign_out(&self) -> ProviderResult<AccountSnapshot> {
        Ok(self.account_snapshot().await)
    }
}

// ---------- MusicProvider ----------

#[async_trait]
impl MusicProvider for LxProvider {
    fn id(&self) -> &str {
        "lx"
    }

    fn display_name(&self) -> &str {
        "洛雪音源"
    }

    fn account(&self) -> &dyn ProviderAccount {
        self
    }

    fn media_http_client(&self) -> reqwest::Client {
        self.http.clone()
    }

    fn capabilities(&self) -> CatalogProviderCapabilities {
        self.caps()
    }

    async fn status(&self) -> ProviderStatus {
        ProviderStatus {
            provider_id: "lx".to_owned(),
            profile_id: yaqmc_provider_api::DEFAULT_PROFILE_ID.to_owned(),
            display_name: "洛雪音源".to_owned(),
            connection: "online".to_owned(),
            message: String::new(),
            preferred_quality: *self.preferred.lock().unwrap_or_else(|e| e.into_inner()),
            capabilities: self.caps(),
        }
    }

    async fn set_preferred_quality(&self, quality: AudioQualityPreference) -> ProviderResult<ProviderStatus> {
        *self.preferred.lock().unwrap_or_else(|e| e.into_inner()) = quality;
        Ok(self.status().await)
    }

    async fn set_current_quality(&self, _track_id: String, quality: AudioQualityPreference) -> ProviderResult<()> {
        *self.preferred.lock().unwrap_or_else(|e| e.into_inner()) = quality;
        Ok(())
    }

    async fn search(&self, query: String, kind: CatalogSearchKind, page: u32, limit: u32) -> ProviderResult<SearchResult> {
        if kind != CatalogSearchKind::Song {
            return Err(unsupported("艺术家/专辑/歌单搜索"));
        }
        let limit = limit.clamp(1, 100);
        let (tx, kw, kg, wy, mg) = tokio::join!(
            self.search_one("tx", &query, page, limit),
            self.search_one("kw", &query, page, limit),
            self.search_one("kg", &query, page, limit),
            self.search_one("wy", &query, page, limit),
            self.search_one("mg", &query, page, limit),
        );
        let mut items: Vec<Song> = Vec::new();
        let mut has_more = false;
        let mut failures = 0usize;
        for res in [tx, kw, kg, wy, mg] {
            match res {
                Ok(found) => {
                    has_more |= found.all_page > page;
                    for info in found.list {
                        self.remember(&info);
                        items.push(to_song(&info));
                    }
                }
                Err(_) => failures += 1,
            }
        }
        if items.is_empty() && failures == 5 {
            return Err(ProviderCommandError {
                code: "network".to_owned(),
                message: "五个音源都没返回结果，检查网络".to_owned(),
                retryable: true,
            });
        }
        Ok(SearchResult::Song { query, page, has_more, items })
    }

    async fn song(&self, id: String) -> ProviderResult<Song> {
        self.recall(&id).map(|info| to_song(&info)).ok_or_else(|| ProviderCommandError {
            code: "not-found".to_owned(),
            message: format!("没有缓存的歌曲 {id}，请重新搜索"),
            retryable: false,
        })
    }

    async fn lyrics(&self, song_id: String) -> ProviderResult<Option<LyricDocument>> {
        let Some(info) = self.recall(&song_id) else { return Ok(None) };
        match self.lyric_one(&info).await {
            Ok(lyric) => Ok(Some(build_lyric_document(&song_id, &lyric))),
            Err(_) => Ok(None),
        }
    }

    fn library(&self) -> LibrarySnapshot {
        LibrarySnapshot { favorite_songs: Vec::new(), saved_albums: Vec::new(), saved_playlists: Vec::new() }
    }

    fn cache_stats(&self) -> ProviderResult<CacheStats> {
        Err(unsupported("缓存统计"))
    }

    fn clear_cache(&self) -> ProviderResult<CacheStats> {
        Err(unsupported("清理缓存"))
    }

    async fn remember_songs(&self, _songs: &[Song]) {}

    async fn album(&self, _id: String) -> ProviderResult<Album> {
        Err(unsupported("专辑详情"))
    }

    async fn artist(&self, _id: String) -> ProviderResult<Artist> {
        Err(unsupported("艺术家详情"))
    }

    async fn artist_catalog(&self, _id: String, _kind: yaqmc_provider_api::ArtistCatalogKind, _page: u32, _limit: u32) -> ProviderResult<ArtistCatalogPage> {
        Err(unsupported("艺术家列表"))
    }

    async fn playlist(&self, id: String) -> ProviderResult<yaqmc_provider_api::Playlist> {
        // <source>_sl_<id> 歌单；<source>_bd_<id> 榜单
        let (source_owned, rest_owned) = id.split_once('_').ok_or_else(|| unsupported("该歌单"))?;
        let source = source_owned.to_owned();
        let source_str = source.clone();
        let rest = rest_owned.to_owned();
        let net = |what: &str| ProviderCommandError {
            code: "network".to_owned(),
            message: format!("{what}读取失败"),
            retryable: true,
        };
        if let Some(bang) = rest_owned.strip_prefix("bd_") {
            // 榜单 id 可能形如 "wy__19723756"，接口只要裸 id
            let bang = bang.strip_prefix(&format!("{source_str}__")).unwrap_or(bang);
            let result = self.leaderboard_list(&source_str, bang, 1).await.map_err(|_| net("榜单"))?;
            let tracks: Vec<Song> = result
                .list
                .into_iter()
                .map(|info| {
                    self.remember(&info);
                    to_song(&info)
                })
                .collect();
            return Ok(yaqmc_provider_api::Playlist {
                id,
                title: "排行榜".to_owned(),
                description: String::new(),
                owner: yaqmc_provider_api::PlaylistOwner { id: source_str.clone(), display_name: source_label(&source_str).to_owned() },
                artwork: artwork_of(String::new(), "排行榜"),
                updated_label: String::new(),
                tracks,
            });
        }
        if let Some(sl) = rest_owned.strip_prefix("sl_") {
            let sl = sl.strip_prefix(&format!("{source_str}__")).unwrap_or(sl);
            let detail = self.songlist_detail(&source_str, sl, 1).await.map_err(|_| net("歌单"))?;
            let tracks: Vec<Song> = detail
                .list
                .into_iter()
                .map(|info| {
                    self.remember(&info);
                    to_song(&info)
                })
                .collect();
            return Ok(yaqmc_provider_api::Playlist {
                id,
                title: detail.info.name.clone(),
                description: detail.info.desc.clone().unwrap_or_default(),
                owner: yaqmc_provider_api::PlaylistOwner {
                    id: source.to_owned(),
                    display_name: if detail.info.author.is_empty() { source_label(&source_str).to_owned() } else { detail.info.author.clone() },
                },
                artwork: artwork_of(cover_for(&source_str, &detail.info.img.clone(), 400), &detail.info.name),
                updated_label: detail.info.play_count.clone(),
                tracks,
            });
        }
        Err(unsupported("该歌单"))
    }

    async fn extension_query(&self, action: &str, params: serde_json::Value) -> ProviderResult<serde_json::Value> {
        let source = params.get("source").and_then(|v| v.as_str()).unwrap_or("wy");
        match action {
            // 歌单广场：分类标签（排序 + 热门标签 + 标签分组）
            "songlist_tags" => {
                let tags = self.songlist_tags(source).await.map_err(|_| ProviderCommandError {
                    code: "network".to_owned(),
                    message: "歌单分类读取失败".to_owned(),
                    retryable: true,
                })?;
                let sorts: Vec<serde_json::Value> = match source { "tx" => lx_tx::songlist_sorts(), "kw" => lx_kw::songlist_sorts(), "kg" => lx_kg::songlist_sorts(), "wy" => lx_wy::songlist_sorts(), "mg" => lx_mg::songlist_sorts(), _ => Vec::new() }.iter().map(|s| serde_json::json!({"id": s.id, "name": s.name})).collect();
                let mut value = serde_json::to_value(tags).map_err(|e| ProviderCommandError {
                    code: "internal".to_owned(),
                    message: e.to_string(),
                    retryable: false,
                })?;
                if let Some(obj) = value.as_object_mut() { obj.insert("sorts".to_owned(), serde_json::Value::Array(sorts)); }
                Ok(value)
            }
            // 歌单广场：列表
            "songlist_list" => {
                let sort = params.get("sort").and_then(|v| v.as_str()).unwrap_or("hot");
                let tag = params.get("tag").and_then(|v| v.as_str()).unwrap_or("");
                let page = params.get("page").and_then(|v| v.as_u64()).unwrap_or(1) as u32;
                let page_data = self.songlist_list(source, sort, tag, page).await.map_err(|_| ProviderCommandError {
                    code: "network".to_owned(),
                    message: "歌单列表读取失败".to_owned(),
                    retryable: true,
                })?;
                let items: Vec<serde_json::Value> = page_data
                    .list
                    .iter()
                    .map(|item| {
                        serde_json::json!({
                            "id": format!("{}_sl_{}", source, item.id),
                            "name": item.name,
                            "img": cover_for(source, &item.img, 400),
                            "author": item.author,
                            "playCount": item.play_count,
                        })
                    })
                    .collect();
                Ok(serde_json::json!({
                    "source": source,
                    "page": page_data.page,
                    "total": page_data.total,
                    "hasMore": page_data.page < 20,
                    "items": items,
                }))
            }
            // 排行榜：榜单列表（含封面色块兜底）
            "leaderboards" => {
                let boards = self.leaderboards(source).await.map_err(|_| ProviderCommandError {
                    code: "network".to_owned(),
                    message: "排行榜读取失败".to_owned(),
                    retryable: true,
                })?;
                // 每张榜单并发取前三首（最多 12 张，避免请求过多）
                let mut handles = Vec::new();
                for board in boards.iter().take(12) {
                    let src = source.to_owned();
                    let bare = board
                        .id
                        .strip_prefix(&format!("{}__", source))
                        .unwrap_or(&board.id)
                        .to_owned();
                    handles.push(tokio::spawn(async move { board_songs(&src, &bare, 3).await }));
                }
                let mut items = Vec::new();
                for (board, handle) in boards.iter().take(12).zip(handles) {
                    let top = handle.await.ok().and_then(|r| r.ok()).unwrap_or_default();
                    let songs: Vec<serde_json::Value> = top
                        .iter()
                        .enumerate()
                        .map(|(i, info)| {
                            self.remember(info);
                            serde_json::json!({
                                "index": i + 1,
                                "name": info.name,
                                "artist": info.singer,
                            })
                        })
                        .collect();
                    items.push(serde_json::json!({
                        "id": format!("{}_bd_{}", source, board.id.strip_prefix(&format!("{}__", source)).unwrap_or(&board.id)),
                        "name": board.name,
                        "pic": board.pic.clone().map(|u| cover_for(source, &u, 400)).unwrap_or_default(),
                        "platform": source_label(source),
                        "top": songs,
                    }));
                }
                Ok(serde_json::json!({ "source": source, "items": items }))
            }
            // 取已注入的播放地址（下载功能用）
            "get_url" => {
                let track_id = params.get("trackId").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                let entry = self
                    .urls
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&track_id)
                    .cloned();
                match entry {
                    Some(entry) => Ok(serde_json::json!({
                        "url": entry.url,
                        "mimeType": entry.mime_type.clone().unwrap_or_default(),
                    })),
                    None => Err(unsupported("没有可用的播放地址")),
                }
            }
            // Kotlin 侧算好播放地址后注入：{ trackId, url, ttlSeconds }
            "put_url" => {
                let track_id = params.get("trackId").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                let url = params.get("url").and_then(|v| v.as_str()).unwrap_or("").to_owned();
                if track_id.is_empty() || url.is_empty() {
                    return Err(unsupported("put_url 参数"));
                }
                let ttl = params.get("ttlSeconds").and_then(|v| v.as_u64()).unwrap_or(600);
                let expires_at_ms = std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map(|d| d.as_millis() as u64 + ttl * 1000)
                    .ok();
                let mime_type = params.get("mimeType").and_then(|v| v.as_str()).map(|v| v.to_owned());
                let headers = params
                    .get("headers")
                    .and_then(|v| v.as_object())
                    .map(|obj| {
                        obj.iter()
                            .filter_map(|(k, v)| v.as_str().map(|val| (k.to_owned(), val.to_owned())))
                            .collect::<Vec<(String, String)>>()
                    })
                    .unwrap_or_default();
                self.urls
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .insert(track_id, UrlEntry { url, expires_at_ms, headers, mime_type });
                Ok(serde_json::json!({ "ok": true }))
            }
            other => Err(unsupported(other)),
        }
    }

    async fn home(&self, _refresh: bool) -> ProviderResult<HomeFeed> {
        // 对齐桌面版首页：网易云三张榜单 + 热门歌单
        let boards = lx_wy::leaderboards().await.unwrap_or_default();
        let pick = |key: &str| boards.iter().find(|b| b.name.contains(key)).cloned();
        let mut chosen: Vec<lx_core::models::BoardItem> =
            ["飙升", "新歌", "原创"].iter().filter_map(|k| pick(k)).collect();
        if chosen.len() < 3 {
            chosen = boards.iter().take(3).cloned().collect();
        }

        let card = |b: &lx_core::models::BoardItem| yaqmc_provider_api::Playlist {
            id: format!("wy_bd_{}", b.id),
            title: b.name.clone(),
            description: String::new(),
            owner: yaqmc_provider_api::PlaylistOwner {
                id: "wy".to_owned(),
                display_name: "网易云音乐".to_owned(),
            },
            artwork: artwork_of(cover_for("wy", &b.pic.clone().unwrap_or_default(), 400), &b.name),
            updated_label: String::new(),
            tracks: Vec::new(),
        };
        let made_for_you: Vec<yaqmc_provider_api::Playlist> = chosen.iter().map(card).collect();

        // 头图：第一张榜单 + 其前三首（和桌面版卡片一致）
        let featured_album = match chosen.first() {
            Some(first) => {
                let tracks = lx_wy::leaderboard_list(&first.id, 1)
                    .await
                    .map(|r| r.list.into_iter().take(3).map(|info| { self.remember(&info); to_song(&info) }).collect())
                    .unwrap_or_default();
                Album {
                    id: format!("wy_bd_{}", first.id),
                    title: first.name.clone(),
                    artist: ArtistSummary { id: "wy".to_owned(), name: "网易云音乐".to_owned() },
                    artwork: artwork_of(cover_for("wy", &first.pic.clone().unwrap_or_default(), 400), &first.name),
                    release_year: 0,
                    genre: String::new(),
                    description: String::new(),
                    tracks,
                }
            }
            None => Album {
                id: String::new(),
                title: "LXAM".to_owned(),
                artist: ArtistSummary { id: String::new(), name: "洛雪音源".to_owned() },
                artwork: Artwork { src: String::new(), alt: String::new(), dominant_color: String::new(), variants: Vec::new() },
                release_year: 0,
                genre: String::new(),
                description: String::new(),
                tracks: Vec::new(),
            },
        };

        // 热门歌单
        let recommended: Vec<yaqmc_provider_api::Playlist> = lx_wy::songlist_list("hot", "", 1)
            .await
            .map(|page| {
                page.list
                    .into_iter()
                    .map(|item| yaqmc_provider_api::Playlist {
                        id: format!("wy_sl_{}", item.id),
                        title: item.name.clone(),
                        description: item.desc.clone().unwrap_or_default(),
                        owner: yaqmc_provider_api::PlaylistOwner {
                            id: "wy".to_owned(),
                            display_name: if item.author.is_empty() { "网易云音乐".to_owned() } else { item.author.clone() },
                        },
                        artwork: artwork_of(item.img.clone(), &item.name),
                        updated_label: item.play_count.clone(),
                        tracks: Vec::new(),
                    })
                    .collect()
            })
            .unwrap_or_default();

        Ok(HomeFeed {
            featured: yaqmc_provider_api::FeaturedRelease {
                eyebrow: "排行榜 · 网易云".to_owned(),
                album: featured_album,
            },
            recently_played: Vec::new(),
            made_for_you,
            new_releases: Vec::new(),
            guess_songlist: None,
            recommended_songlists: recommended,
            daily_songlist: None,
            new_song_songlist: None,
            radar_based_on_song: None,
            radar_songs: Vec::new(),
        })
    }

    async fn home_cached(&self, _wait_for_account: bool) -> ProviderResult<HomeCacheRead> {
        Ok(HomeCacheRead::default())
    }

    async fn discover(&self, _refresh: bool) -> ProviderResult<DiscoverFeed> {
        Ok(DiscoverFeed {
            charts: Vec::new(),
            new_songs: None,
            new_albums: Vec::new(),
            popular_songlists: Vec::new(),
            categories: Vec::new(),
            podcasts: Vec::new(),
            new_mvs: Vec::new(),
            featured: Vec::new(),
        })
    }

    async fn area(&self, _enc_area: String) -> ProviderResult<AreaFeed> {
        Err(unsupported("地区榜"))
    }

    async fn recommendation_next(&self, _request: RecommendationRequest) -> ProviderResult<RecommendationBatch> {
        Err(unsupported("推荐"))
    }

    async fn share_song(&self, _id: String) -> ProviderResult<ShareTarget> {
        Err(unsupported("分享"))
    }

    async fn artwork_data_uri(&self, _url: String) -> ProviderResult<String> {
        Err(unsupported("封面解码"))
    }
}
