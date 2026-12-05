package com.lxmusic.mobile.nativeui

import android.content.Context
import androidx.media3.common.util.UnstableApi
import kotlin.coroutines.resume
import kotlin.coroutines.resumeWithException
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONObject
import com.lxmusic.mobile.core.CoreManager
import com.lxmusic.mobile.media.PlaybackService

internal class CoreFailure(val code: String, message: String, val retryable: Boolean = false) : Exception(message)

/** A request deadline is a recoverable failure; parent cancellation still cancels navigation. */
internal suspend fun <T> withCoreDeadline(timeoutMs: Long = 30_000, block: suspend () -> T): T {
    val result = withTimeoutOrNull(timeoutMs) { Result.success(block()) } ?: throw CoreFailure("timeout", "")
    return result.getOrThrow()
}

internal fun decodeEnvelope(json: String): Any? {
    val envelope = JSONObject(json)
    if (!envelope.optBoolean("ok")) {
        val error = envelope.optJSONObject("error")
        throw CoreFailure(error?.text("code") ?: "core.protocol", error?.text("message").orEmpty(), error?.optBoolean("retryable") == true)
    }
    return envelope.opt("result").takeUnless { it === JSONObject.NULL }
}

internal interface NativeCoreApi {
    suspend fun invoke(method: String, params: JSONObject = JSONObject(), host: Boolean = false): Any?
    suspend fun objectResult(method: String, params: JSONObject = JSONObject(), host: Boolean = false): JSONObject =
        invoke(method, params, host) as? JSONObject ?: throw CoreFailure("core.protocol", "")
}

@UnstableApi
internal class NativeCore(private val context: Context) : NativeCoreApi {
    override suspend fun invoke(method: String, params: JSONObject, host: Boolean): Any? = withCoreDeadline(
        when {
            method == "provider_home_cached" && params.optBoolean("waitForAccount") -> 120_000
            method in setOf("plugin_install", "plugin_install_unpacked", "plugin_store_search", "plugin_store_releases") -> 120_000
            else -> 30_000
        },
    ) {
        val playbackMethod = if (method == "plugin_bridge") when (params.optJSONObject("request")?.text("method")) {
            "player.play" -> "player_play"; "player.pause" -> "player_pause"; "player.toggle" -> "player_toggle"
            "player.next" -> "player_next"; "player.previous" -> "player_previous"; else -> method
        } else method
        if (playbackMethod != method) {
            // Validate the opaque runtime before changing Android focus or user-pause policy.
            invoke("plugin_runtime_authorize", JSONObject().put("token", params.getJSONObject("request").getString("token")).put("permission", "player.control"), host = true)
        }
        if (playbackMethod == "player_pause" || playbackMethod == "player_stop") PlaybackService.noteRendererPause()
        var prepared = false
        if (PlaybackService.isPlaybackStartMethod(playbackMethod)) {
            prepared = suspendCancellableCoroutine { continuation ->
                PlaybackService.prepareRendererPlayback(context, playbackMethod) { allowed, didPrepare ->
                    if (!continuation.isActive) {
                        if (didPrepare) PlaybackService.cancelPreparedRendererPlayback()
                    } else if (allowed) continuation.resume(didPrepare)
                    else continuation.resumeWithException(CoreFailure("audio.focus", "无法获得音频焦点，请稍后重试"))
                }
            }
        }
        try {
            suspendCancellableCoroutine { continuation ->
                val id = CoreManager.invoke(method, params.toString(), origin = if (host) "host" else "main", onResponse = { json ->
                    val result = runCatching { decodeEnvelope(json) }
                    if (continuation.isActive) continuation.resumeWith(result)
                })
                continuation.invokeOnCancellation { CoreManager.forgetResponse(id) }
            }
        } catch (error: Throwable) {
            if (prepared) PlaybackService.cancelPreparedRendererPlayback()
            throw error
        }
    }

}
