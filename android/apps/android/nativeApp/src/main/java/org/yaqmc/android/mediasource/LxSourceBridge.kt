package org.yaqmc.android.mediasource

import android.util.Log
import org.json.JSONObject
import org.yaqmc.android.nativeui.NativeCoreApi
import org.yaqmc.android.nativeui.Track

/**
 * 把「Kotlin 侧 QuickJS 算出的播放地址」注入 Rust provider：
 * 1. 取歌曲的平台与纯 id（QQ 是 songmid、酷狗是 hash，必须去掉 `_` 拼接）
 * 2. 调脚本 musicUrl 拿 URL
 * 3. 通过 provider_extension/put_url 写入 Rust 侧缓存，随后 resolve() 直接可读
 */
internal object LxSourceBridge {
    private const val TAG = "LX-Bridge"
    private const val PROVIDER_ID = "lx"

    /** 预取一首歌的播放地址；失败仅记录，不打断播放流程 */
    suspend fun prefetch(core: NativeCoreApi, track: Track, quality: String = "320k") {
        if (track.providerId.isNotBlank() && track.providerId != PROVIDER_ID) return
        val id = track.id
        val source = id.substringBefore('_')
        val pure = id.substringAfter('_', "")
        if (source.length != 2 || pure.isEmpty()) {
            Log.w(TAG, "无法解析歌曲来源: $id")
            return
        }
        val url = LxSourceEngine.musicUrl(
            source = source,
            songmid = pure,
            quality = quality,
            name = track.title,
            singer = track.artists,
        )
        if (url.isNullOrBlank()) {
            Log.w(TAG, "脚本未返回 URL: $id")
            return
        }
        runCatching {
            core.invoke(
                "provider_extension",
                JSONObject().put("providerId", PROVIDER_ID).put("profileId", "default")
                    .put("action", "put_url")
                    .put("params", JSONObject().put("trackId", id).put("url", url).put("ttlSeconds", 600)),
                host = true,
            )
            Log.i(TAG, "已注入播放地址: $id")
        }.onFailure { Log.w(TAG, "注入失败: ${it.message}") }
    }
}
