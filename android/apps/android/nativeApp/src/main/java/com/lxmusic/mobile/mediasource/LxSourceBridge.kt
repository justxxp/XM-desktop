package com.lxmusic.mobile.mediasource

import android.content.Context
import android.util.Log
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.withTimeoutOrNull
import java.io.File
import java.util.concurrent.ConcurrentHashMap
import org.json.JSONArray
import org.json.JSONObject
import com.lxmusic.mobile.nativeui.NativeCoreApi
import com.lxmusic.mobile.nativeui.Track

/**
 * 把「Kotlin 侧 QuickJS 算出的播放地址」注入 Rust provider：
 * 1. 拆出平台与歌曲 id（洛雪约定 id = {source}_{songId}）
 * 2. 组装完整 musicInfo（songmid/hash/rid/id/copyrightId 等平台字段都给脚本）
 * 3. 调脚本 musicUrl 拿直链
 * 4. 通过 provider_extension/put_url 写入 Rust 侧缓存，随后 resolve() 直接可读
 */
internal object LxSourceBridge {
    private const val TAG = "LX-Bridge"
    private const val PROVIDER_ID = "lx"

    /** 实际生效的播放来源（平台 / 脚本 / 音质），供播放页展示 */
    data class Resolution(
        val trackId: String = "",
        val platform: String = "",
        val script: String = "",
        val quality: String = "",
    )

    private val _resolution = MutableStateFlow(Resolution())
    val resolution: StateFlow<Resolution> = _resolution

    /** 跨源同曲结果缓存（对齐官方 otherSourceCache：内存 Map，超过 10 条整体清空，无过期时间） */
    private val otherSourceCache = ConcurrentHashMap<String, Track>()

    /** 跨源搜索超时（官方 12s，这里按体感收到 5s） */
    private const val OTHER_SOURCE_TIMEOUT_MS = 5_000L

    /** 洛雪音质名 */
    private fun lxQuality(quality: String): String? = when (quality.lowercase()) {
        "standard", "128k" -> "128k"
        "high", "320k" -> "320k"
        "lossless", "flac" -> "flac"
        "hires", "flac24bit" -> "flac24bit"
        "master" -> "flac24bit"
        else -> null
    }

    private val qualityOrder = listOf("flac24bit", "flac", "320k", "128k")

    /** 组装洛雪约定的 musicInfo */
    private fun buildMusicInfo(track: Track, source: String, pureId: String): JSONObject {
        val json = track.json
        val provider = json.optJSONObject("provider")
        // mediaId 已是平台正确形态（kw: MUSIC_xxx、kg: hash、tx: songmid、wy: song_id、mg: copyrightId）
        val mediaId = provider?.optString("mediaId").orEmpty().ifBlank { pureId }
        // provider.sourceFields：酷狗 hash / 专辑 id 等（官方洛雪传这些，脚本要用来拼请求）
        val sourceFields = provider?.optJSONObject("sourceFields")
        val formats = json.optJSONArray("audioFormats")
        val qualitys = (0 until (formats?.length() ?: 0)).mapNotNull { i ->
            lxQuality(formats!!.optJSONObject(i)?.optString("quality").orEmpty())
        }.distinct()
        return JSONObject().apply {
            // 各平台字段都给平台正确值，脚本按 source 取自己需要的那个
            put("id", mediaId)
            put("songmid", mediaId)
            put("rid", mediaId)
            put("song_id", mediaId)
            put("copyrightId", mediaId)
            put("media_mid", mediaId)
            put("songId", mediaId)
            put("audio_id", mediaId)
            put("sourceId", pureId)
            // 酷狗：hash（mainHash）与 albumId 是脚本拼请求的必需项
            put("hash", sourceFields?.optString("hash").orEmpty().ifBlank { mediaId })
            put("mainHash", sourceFields?.optString("hash").orEmpty().ifBlank { mediaId })
            put("albumId", sourceFields?.optString("albumId").orEmpty().ifBlank { track.albumId })
            put("album_id", sourceFields?.optString("albumId").orEmpty().ifBlank { track.albumId })
            put("name", track.title)
            put("singer", track.artists)
            put("album", track.album)
            put("album_name", track.album)
            // 官方洛雪传的是 mm:ss 字符串（上游会校验时长），不是秒数
            put("interval", "%02d:%02d".format(track.duration / 60000, (track.duration / 1000) % 60))
            put("source", source)
            put("qualitys", JSONArray(qualitys))
        }
    }

    /**
     * 跨源同曲（对齐官方 lx-music-mobile 的 getOtherSource）：
     * 原平台取不到时，用「歌名 + 歌手」去其它平台搜同一首歌，
     * 拿那个平台的 id 再问同一个脚本要播放地址。
     */
    private suspend fun findOtherSource(core: NativeCoreApi, track: Track): Track? {
        val query = (track.title + " " + track.artists).trim()
        if (query.isBlank()) return null
        val origin = track.id.substringBefore('_')
        val cacheKey = track.id + "|" + origin
        otherSourceCache[cacheKey]?.let { return it }
        val value = runCatching {
            withTimeoutOrNull(OTHER_SOURCE_TIMEOUT_MS) {
                core.objectResult(
                    "provider_search",
                    JSONObject().put("providerId", PROVIDER_ID).put("profileId", "default")
                        .put("query", query).put("kind", "song").put("page", 1).put("limit", 30),
                )
            }
        }.getOrNull() ?: return null
        val items = value.optJSONArray("items") ?: return null
        val norm = { s: String -> s.replace(Regex("\\s+"), "").lowercase() }
        val targetName = norm(track.title)
        for (i in 0 until items.length()) {
            val song = items.optJSONObject(i) ?: continue
            val id = song.optString("id")
            val src = id.substringBefore('_')
            if (src.length != 2 || src == origin) continue
            if (norm(song.optString("title")) != targetName) continue
            val other = Track(song)
            if (track.duration > 0 && other.duration > 0 && kotlin.math.abs(track.duration - other.duration) > 8000) continue
            Log.i(TAG, "跨源同曲：" + id + " ← " + track.id)
            if (otherSourceCache.size > 10) otherSourceCache.clear()
            otherSourceCache[cacheKey] = other
            return other
        }
        return null
    }
    /** 手动指定平台或脚本取流：不启用任何兜底，失败直接返回原因 */
    suspend fun resolveManual(
        core: NativeCoreApi,
        track: Track,
        context: Context,
        platform: String? = null,
        scriptFile: String? = null,
        quality: String = "320k",
    ): Result<String> {
        val originPlatform = track.id.substringBefore('_')
        val targetPlatform = platform ?: originPlatform
        if (scriptFile != null) {
            val entry = LxSourceEngine.scripts(context).firstOrNull { it.file == scriptFile }
                ?: return Result.failure(IllegalStateException("脚本不存在"))
            val loaded = LxSourceEngine.load(context, entry)
            if (!loaded) return Result.failure(IllegalStateException("脚本加载失败：" + (LxSourceEngine.lastError ?: "未知错误")))
        }
        // 目标平台与当前平台不同：先找同一首歌在该平台的条目
        var target = track
        if (targetPlatform != originPlatform) {
            val found = findOnPlatform(core, track, targetPlatform)
                ?: return Result.failure(IllegalStateException(targetPlatform + " 没有找到同名歌曲"))
            target = found
        }
        val pure = target.id.substringAfter('_', "")
        if (pure.isEmpty()) return Result.failure(IllegalStateException("歌曲 id 无效"))
        val info = buildMusicInfo(target, targetPlatform, pure)
        val url = LxSourceEngine.musicUrl(targetPlatform, info, quality)
        if (url.isNullOrBlank()) {
            return Result.failure(IllegalStateException(LxSourceEngine.lastResult ?: "该源没有返回播放地址"))
        }
        val list = if (url.startsWith("http://")) listOf("https://" + url.removePrefix("http://"), url) else listOf(url)
        val usable = list.firstOrNull { LxSourceEngine.validateUrl(it).first }
            ?: return Result.failure(IllegalStateException("该源返回的地址不可用"))
        inject(core, track.id, usable)
        _resolution.value = Resolution(
            trackId = track.id,
            platform = targetPlatform,
            script = LxSourceEngine.currentScriptName(context),
            quality = quality,
        )
        return Result.success(usable)
    }

    /** 在指定平台找同一首歌 */
    private suspend fun findOnPlatform(core: NativeCoreApi, track: Track, platform: String): Track? {
        val query = (track.title + " " + track.artists).trim()
        if (query.isBlank()) return null
        val value = runCatching {
            core.objectResult(
                "provider_search",
                JSONObject().put("providerId", PROVIDER_ID).put("profileId", "default")
                    .put("query", query).put("kind", "song").put("page", 1).put("limit", 30),
            )
        }.getOrNull() ?: return null
        val items = value.optJSONArray("items") ?: return null
        val norm = { s: String -> s.replace(Regex("\\s+"), "").lowercase() }
        val targetName = norm(track.title)
        for (i in 0 until items.length()) {
            val song = items.optJSONObject(i) ?: continue
            val id = song.optString("id")
            if (id.substringBefore('_') != platform) continue
            if (norm(song.optString("title")) != targetName) continue
            val other = Track(song)
            if (track.duration > 0 && other.duration > 0 && kotlin.math.abs(track.duration - other.duration) > 8000) continue
            return other
        }
        return null
    }

    /** 写音频标签（歌名/歌手/专辑/封面/歌词）——Rust 侧用 lofty，封面失败不影响歌词 */
    suspend fun writeTags(
        core: NativeCoreApi,
        path: String,
        title: String,
        artist: String,
        album: String,
        cover: ByteArray?,
        coverMime: String,
        lyric: String?,
    ) {
        val params = JSONObject()
            .put("path", path)
            .put("title", title)
            .put("artist", artist)
            .put("album", album)
            .put("coverMime", coverMime)
        lyric?.let { params.put("lyric", it) }
        // 封面字节走临时文件，避免大 payload 被拒
        cover?.let { bytes ->
            runCatching {
                val tmp = File.createTempFile("cover", ".img")
                tmp.writeBytes(bytes)
                params.put("coverPath", tmp.absolutePath)
            }.onFailure { Log.w(TAG, "封面临时文件写入失败") }
        }
        runCatching { core.objectResult("media_write_tags", params) }
            .onSuccess { result ->
                if (!result.optBoolean("ok")) Log.w(TAG, "标签写入未完全成功: " + result.toString())
            }
            .onFailure { Log.e(TAG, "写标签命令失败", it) }
    }

    /** 注入播放地址 */
    private suspend fun inject(core: NativeCoreApi, trackId: String, url: String) {
        runCatching {
            core.invoke(
                "provider_extension",
                JSONObject().put("providerId", PROVIDER_ID).put("profileId", "default")
                    .put("action", "put_url")
                    .put("params", JSONObject().put("trackId", trackId).put("url", url).put("ttlSeconds", 600)
                        .put("headers", JSONObject().put("User-Agent", LxSourceEngine.DEFAULT_UA))
                        .put("mimeType", JSONObject.NULL)),
                host = true,
            )
        }
    }
    /** 供下载任务使用：按歌曲 id 组装脚本需要的 musicInfo */
    fun musicInfoFor(track: Track): JSONObject {
        val source = track.id.substringBefore('_')
        val pure = track.id.substringAfter('_', "")
        return buildMusicInfo(track, source, pure)
    }

    /** 预取一首歌的播放地址；失败仅记录，不打断播放流程 */
    /** 核心音质 id → 脚本音质名 */
    private fun scriptQuality(value: String): String? = when (value.lowercase()) {
        "standard", "128k" -> "128k"
        "high", "320k" -> "320k"
        "lossless", "flac" -> "flac"
        "hi-res", "hires", "flac24bit" -> "flac24bit"
        "master" -> "flac24bit"
        else -> null
    }

    /**
     * 预取播放地址。顺序对齐官方洛雪：
     *   1) 原平台（只试最高音质；脚本整体失败就换源，不做无效的换音质重试）
     *   2) 同脚本跨源同曲（用其它平台的同一首歌）
     *   3) 换脚本（最多 3 个）
     */
    suspend fun prefetch(core: NativeCoreApi, track: Track, context: Context, preferredQuality: String? = null): Boolean {
        if (track.providerId.isNotBlank() && track.providerId != PROVIDER_ID) return false
        val id = track.id
        val source = id.substringBefore('_')
        val pure = id.substringAfter('_', "")
        if (source.length != 2 || pure.isEmpty()) {
            Log.w(TAG, "无法解析歌曲来源: " + id)
            return false
        }
        Log.i(TAG, "预取 " + id + " source=" + source)
        val musicInfo = buildMusicInfo(track, source, pure)
        val list = musicInfo.optJSONArray("qualitys")
        val available = (0 until (list?.length() ?: 0)).mapNotNull { list!!.optString(it) }
        val availableOrder = qualityOrder.filter { available.contains(it) }.ifEmpty { listOf("320k", "128k") }
        val preferred = preferredQuality?.let { scriptQuality(it) }
        val candidates = if (preferred != null && availableOrder.contains(preferred)) {
            listOf(preferred) + availableOrder.filter { it != preferred }
        } else availableOrder

        var url: String? = null
        var mimeType: String? = null
        var usedPlatform = source
        var usedQuality = candidates.firstOrNull() ?: "320k"

        suspend fun accept(raw: String?, quality: String): Boolean {
            if (raw.isNullOrBlank()) return false
            val list = if (raw.startsWith("http://")) listOf("https://" + raw.removePrefix("http://"), raw) else listOf(raw)
            for (candidate in list) {
                val (ok, contentType) = LxSourceEngine.validateUrl(candidate)
                if (ok) {
                    url = candidate
                    mimeType = contentType
                    usedQuality = quality
                    return true
                }
            }
            return false
        }

        // 1) 原平台
        for (quality in candidates) {
            val raw = LxSourceEngine.musicUrl(source, musicInfo, quality)
            if (raw.isNullOrBlank()) break // 脚本整体失败 → 换源，而不是换音质
            if (accept(raw, quality)) break
        }

        // 2) 跨源同曲（同一个脚本）
        if (url == null) {
            val other = findOtherSource(core, track)
            if (other != null) {
                val otherSource = other.id.substringBefore('_')
                val otherPure = other.id.substringAfter('_', "")
                val otherInfo = buildMusicInfo(other, otherSource, otherPure)
                for (quality in candidates) {
                    val otherUrl = LxSourceEngine.musicUrl(otherSource, otherInfo, quality)
                    if (otherUrl.isNullOrBlank()) break
                    if (accept(otherUrl, quality)) {
                        usedPlatform = otherSource
                        break
                    }
                }
            }
        }

        // 3) 换脚本（最多 3 个）
        if (url == null) {
            val otherScripts = LxSourceEngine.scripts(context)
                .filter { it.file != LxSourceEngine.selectedFile(context) }
                .take(3)
            for (script in otherScripts) {
                Log.i(TAG, "兜底换脚本：" + script.name)
                val loaded = runCatching { LxSourceEngine.load(context, script) }.getOrDefault(false)
                if (!loaded) continue
                val raw = LxSourceEngine.musicUrl(source, musicInfo, usedQuality)
                if (accept(raw, usedQuality)) break
            }
        }

        if (url == null) {
            Log.w(TAG, "脚本未返回可用 URL: " + id)
            return false
        }
        inject(core, id, url!!, mimeType)
        _resolution.value = Resolution(
            trackId = id,
            platform = usedPlatform,
            script = LxSourceEngine.currentScriptName(context),
            quality = usedQuality,
        )
        return true
    }

    /** 注入播放地址 */
    private suspend fun inject(core: NativeCoreApi, trackId: String, url: String, mimeType: String?) {
        runCatching {
            core.invoke(
                "provider_extension",
                JSONObject().put("providerId", PROVIDER_ID).put("profileId", "default")
                    .put("action", "put_url")
                    .put("params", JSONObject().put("trackId", trackId).put("url", url).put("ttlSeconds", 600)
                        .put("headers", JSONObject().put("User-Agent", LxSourceEngine.DEFAULT_UA))
                        .put("mimeType", mimeType ?: JSONObject.NULL)),
                host = true,
            )
            Log.i(TAG, "已注入播放地址: " + trackId)
        }.onFailure { Log.w(TAG, "注入失败: " + (it.message ?: "")) }
    }
}
