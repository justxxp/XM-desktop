package org.yaqmc.android.mediasource

import android.content.Context
import android.util.Log
import org.json.JSONArray
import org.json.JSONObject
import org.yaqmc.android.nativeui.NativeCoreApi
import org.yaqmc.android.nativeui.Track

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
        val value = runCatching {
            core.objectResult(
                "provider_search",
                JSONObject().put("providerId", PROVIDER_ID).put("profileId", "default")
                    .put("query", query).put("kind", "song").put("page", 1).put("limit", 30),
            )
        }.getOrNull() ?: return null
        val items = value.optJSONArray("items") ?: return null
        val origin = track.id.substringBefore('_')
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
            return other
        }
        return null
    }
    /** 预取一首歌的播放地址；失败仅记录，不打断播放流程 */
    suspend fun prefetch(core: NativeCoreApi, track: Track, context: Context): Boolean {
        if (track.providerId.isNotBlank() && track.providerId != PROVIDER_ID) return false
        val id = track.id
        val source = id.substringBefore('_')
        val pure = id.substringAfter('_', "")
        if (source.length != 2 || pure.isEmpty()) {
            Log.w(TAG, "无法解析歌曲来源: $id")
            return false
        }
        Log.i(TAG, "预取 $id source=$source")
        val musicInfo = buildMusicInfo(track, source, pure)
        val list = musicInfo.optJSONArray("qualitys")
        val available = (0 until (list?.length() ?: 0)).mapNotNull { list!!.optString(it) }
        val candidates = qualityOrder.filter { available.contains(it) }.ifEmpty { listOf("320k", "128k") }

        // 取到地址后再验一次（脚本有时给已失效的代理链），失败就换音质再来
        var url: String? = null
        var mimeType: String? = null
        for (quality in candidates.take(3)) {
            val raw = LxSourceEngine.musicUrlWithFallback(context, source, musicInfo, quality)
            if (raw.isNullOrBlank()) continue
            // 明文 http 会被系统网络策略拦下，优先升级成 https 再验
            val candidates = if (raw.startsWith("http://")) listOf("https://" + raw.removePrefix("http://"), raw) else listOf(raw)
            for (candidate in candidates) {
                val (ok, contentType) = LxSourceEngine.validateUrl(candidate)
                if (ok) {
                    url = candidate
                    mimeType = contentType
                    break
                }
            }
            if (url != null) break
            Log.w(TAG, "脚本返回的地址不可用，换音质重试: $raw")
            kotlinx.coroutines.delay(300)
        }
        if (url.isNullOrBlank()) {
            // 换源同曲：同一个脚本，用其它平台的同一首歌再试
            val other = findOtherSource(core, track)
            if (other != null) {
                val otherSource = other.id.substringBefore('_')
                val otherPure = other.id.substringAfter('_', "")
                val otherInfo = buildMusicInfo(other, otherSource, otherPure)
                for (quality in candidates.take(2)) {
                    val otherUrl = LxSourceEngine.musicUrlWithFallback(context, otherSource, otherInfo, quality)
                    if (otherUrl.isNullOrBlank()) continue
                    val (ok, contentType) = LxSourceEngine.validateUrl(otherUrl)
                    if (!ok) continue
                    url = otherUrl
                    mimeType = contentType
                    break
                }
            }
        }
        runCatching {
            core.invoke(
                "provider_extension",
                JSONObject().put("providerId", PROVIDER_ID).put("profileId", "default")
                    .put("action", "put_url")
                    .put("params", JSONObject().put("trackId", id).put("url", url).put("ttlSeconds", 600)
                        .put("headers", JSONObject().put("User-Agent", LxSourceEngine.DEFAULT_UA))
                        .put("mimeType", mimeType ?: JSONObject.NULL)),
                host = true,
            )
            Log.i(TAG, "已注入播放地址: $id")
        }.onFailure { Log.w(TAG, "注入失败: ${it.message}") }
        return true
    }
}
