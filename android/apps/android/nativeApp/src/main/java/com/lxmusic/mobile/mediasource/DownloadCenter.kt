package com.lxmusic.mobile.mediasource

import android.content.Context
import android.os.Environment
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.sync.Semaphore
import kotlinx.coroutines.sync.withPermit
import kotlinx.coroutines.withContext
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.util.concurrent.ConcurrentHashMap

/**
 * 下载中心。
 *
 * 设计要点（参考 LX-anz / lx-service 的踩坑记录）：
 * - **复用缓存**：播放时已注入的地址、已下好的文件都直接用，不重复下载
 * - **按目标音质重新取链**：降级链 flac24bit → flac → 320k → 192k → 128k，
 *   以脚本实际交付的档位为准（不再固定用最高档请求）
 * - **魔数校验**：上游偶尔交付坏流（.mp3 实为垃圾数据），读 16 字节魔数判定真实格式
 * - **原子落盘**：先写 .part，校验通过后再移动到正式位置
 * - **失败分类**：network / noSource / noSpace / badContent / unknown
 */
internal object DownloadCenter {
    private const val TAG = "LX-Download"

    /** 音质降级链（与洛雪一致） */
    val QUALITY_CHAIN = listOf("flac24bit", "flac", "320k", "192k", "128k")

    enum class State { Waiting, Running, Done, Failed }

    data class Task(
        val id: String,
        val title: String,
        val artist: String,
        val album: String,
        val quality: String = "",
        val platform: String = "",
        val script: String = "",
        val songInfo: org.json.JSONObject = org.json.JSONObject(),
        val coverUrl: String? = null,
        val state: State = State.Waiting,
        val totalBytes: Long = -1,
        val downloadedBytes: Long = 0,
        val error: String? = null,
        val errorCode: String? = null,
        val savedPath: String? = null,
        val queuedAt: Long = System.currentTimeMillis(),
    ) {
        val progress: Float
            get() = if (totalBytes > 0) (downloadedBytes.toFloat() / totalBytes).coerceIn(0f, 1f) else 0f
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _tasks = MutableStateFlow<List<Task>>(emptyList())
    val tasks: StateFlow<List<Task>> = _tasks

    private val jobs = mutableMapOf<String, Job>()
    private val gate = Semaphore(2) // 并发上限 2
    private var appContext: Context? = null

    /** 标签写入器（由 ViewModel 注入，底层走 Rust lofty） */
    var tagWriter: (suspend (path: String, title: String, artist: String, album: String, cover: ByteArray?, mime: String, lyric: String?) -> Unit)? = null

    /** 播放地址缓存：trackId|quality → url（避免重复取链） */
    private val urlCache = ConcurrentHashMap<String, String>()

    fun attach(context: Context) {
        appContext = context.applicationContext
    }

    fun exists(id: String): Boolean =
        _tasks.value.any { it.id == id && (it.state == State.Running || it.state == State.Done) }

    /** 记录播放时已取到的地址，下载时可直接复用 */
    fun rememberUrl(trackId: String, quality: String, url: String) {
        urlCache["$trackId|$quality"] = url
    }

    fun cachedUrl(trackId: String, quality: String): String? = urlCache["$trackId|$quality"]

    fun start(task: Task) {
        if (exists(task.id)) return
        _tasks.value = _tasks.value + task
        jobs[task.id] = scope.launch { run(task) }
    }

    fun remove(id: String) {
        jobs.remove(id)?.cancel()
        _tasks.value = _tasks.value.filterNot { it.id == id }
    }

    private fun update(id: String, block: (Task) -> Task) {
        _tasks.value = _tasks.value.map { if (it.id == id) block(it) else it }
    }

    private suspend fun run(task: Task) {
        update(task.id) { it.copy(state = State.Running, error = null, errorCode = null) }
        try {
            gate.withPermit { execute(task) }
        } catch (e: Exception) {
            Log.e(TAG, "下载失败: ${task.title}", e)
            update(task.id) {
                it.copy(state = State.Failed, error = e.message ?: "下载失败", errorCode = classify(e))
            }
        }
    }

    private fun classify(error: Throwable): String = when (error) {
        is BadContentException -> "badContent"
        is NoSpaceException -> "noSpace"
        is NoSourceException -> "noSource"
        is java.net.SocketTimeoutException, is java.net.UnknownHostException, is java.io.IOException -> "network"
        else -> "unknown"
    }

    private suspend fun execute(task: Task) {
        val ctx = appContext ?: throw IllegalStateException("下载未初始化")

        // 1) 已有文件 → 直接标记完成（不重复下载）
        findExisting(ctx, task)?.let { existing ->
            Log.i(TAG, "已存在，跳过下载: ${task.title}")
            update(task.id) { it.copy(state = State.Done, savedPath = existing, totalBytes = 0) }
            return
        }

        // 2) 空间检查
        if (ctx.filesDir.usableSpace < 100L * 1024 * 1024) throw NoSpaceException("存储空间不足")

        // 3) 取链：优先复用缓存，其次按降级链重新取
        val (url, actualQuality) = resolveUrl(task)
        val temp = File(ctx.cacheDir, "dl_${task.id.hashCode()}.part")
        try {
            val (total, realFormat) = fetchTo(task, url, temp)
            // 4) 魔数校验 + 按真实格式落位
            val ext = realFormat?.extension ?: extensionFor(url)
            val target = targetFile(ctx, task, ext)
            if (!temp.renameTo(target)) temp.copyTo(target, overwrite = true)
            // 5) 写标签（歌名/歌手/专辑/封面/歌词），失败只丢封面不丢歌词
            writeTags(task, target)
            update(task.id) {
                it.copy(
                    state = State.Done,
                    quality = actualQuality.ifBlank { task.quality },
                    totalBytes = total,
                    downloadedBytes = total,
                    savedPath = target.absolutePath,
                )
            }
            Log.i(TAG, "下载完成: ${task.title} -> ${target.absolutePath}")
        } finally {
            if (temp.exists()) temp.delete()
        }
    }

    /** 已有文件：按「歌手 - 歌名」在下载目录找 */
    private fun findExisting(ctx: Context, task: Task): String? {
        val prefix = sanitize(task.artist).ifBlank { "未知歌手" } + " - " + sanitize(task.title).ifBlank { "未知歌曲" }
        val hit = downloadDir(ctx).listFiles { f -> f.name.startsWith(prefix) }?.maxByOrNull { it.length() }
        return hit?.takeIf { it.length() > 32 * 1024 }?.absolutePath
    }

    /** 取链：缓存优先，否则按降级链逐级请求脚本 */
    private suspend fun resolveUrl(task: Task): Pair<String, String> {
        cachedUrl(task.id, task.quality)?.let { return it to task.quality }
        for (quality in QUALITY_CHAIN) {
            val url = LxSourceEngine.musicUrl(task.platform, task.songInfo, quality)
            if (!url.isNullOrBlank()) {
                rememberUrl(task.id, quality, url)
                return url to quality
            }
        }
        throw NoSourceException("没有可用的下载链接")
    }

    /** 下载到临时文件，返回 (总字节, 真实格式) */
    private suspend fun fetchTo(task: Task, url: String, temp: File): Pair<Long, AudioFormat?> =
        withContext(Dispatchers.IO) {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 15_000
                readTimeout = 30_000
                instanceFollowRedirects = true
                setRequestProperty("User-Agent", LxSourceEngine.DEFAULT_UA)
            }
            val code = conn.responseCode
            if (code !in 200..299) throw java.io.IOException("HTTP $code")
            val total = conn.contentLengthLong
            update(task.id) { it.copy(totalBytes = total) }
            temp.outputStream().use { out ->
                conn.inputStream.use { input ->
                    val buffer = ByteArray(64 * 1024)
                    var read = 0L
                    while (true) {
                        val n = input.read(buffer)
                        if (n < 0) break
                        out.write(buffer, 0, n)
                        read += n
                        update(task.id) { it.copy(downloadedBytes = read) }
                    }
                }
            }
            val head = ByteArray(16)
            val read = temp.inputStream().use { it.read(head) }
            if (read <= 0) throw BadContentException("下载内容为空")
            val format = AudioFormat.sniff(head)
            if (format == null) throw BadContentException("下载内容不是有效的音频")
            if (format == AudioFormat.Jpeg) throw BadContentException("下载内容是损坏的音频流")
            Pair(total, format)
        }

    /** 写标签：文本 + 封面 + 歌词（分步容错，封面失败不影响歌词） */
    private suspend fun writeTags(task: Task, file: File) {
        val cover = downloadCover(task)
        val lyric = LxSourceEngine.lyricText(task.platform, task.songInfo)
        runCatching {
            tagWriter?.invoke(
                file.absolutePath,
                task.title,
                task.artist,
                task.album,
                cover?.first,
                cover?.second ?: "image/jpeg",
                lyric,
            )
        }.onFailure { Log.e(TAG, "写标签失败: ${task.title}", it) }
    }

    /** 封面：优先用歌曲自带地址，没有就取脚本的 pic；图片 CDN 需要平台 Referer */
    private suspend fun downloadCover(task: Task): Pair<ByteArray, String>? {
        val url = task.coverUrl?.takeIf { it.isNotBlank() }
            ?: LxSourceEngine.picUrl(task.platform, task.songInfo)
            ?: return null
        return withContext(Dispatchers.IO) {
            runCatching {
                val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                    requestMethod = "GET"
                    connectTimeout = 10_000
                    readTimeout = 20_000
                    setRequestProperty("User-Agent", LxSourceEngine.DEFAULT_UA)
                    setRequestProperty("Referer", refererFor(url))
                }
                if (conn.responseCode !in 200..299) return@runCatching null
                val bytes = conn.inputStream.use { it.readBytes() }
                if (bytes.size <= 512) return@runCatching null
                bytes to (conn.contentType?.substringBefore(';') ?: "image/jpeg")
            }.getOrNull()
        }
    }

    /** 平台 Referer（与 lx-service/download.rs 的 referer_for 同一套映射） */
    private fun refererFor(url: String): String {
        val host = runCatching { URL(url).host }.getOrDefault("")
        return when {
            host.contains("qq.com") -> "https://y.qq.com/"
            host.contains("163.com") || host.contains("126.net") -> "https://music.163.com/"
            host.contains("kuwo") -> "https://www.kuwo.cn/"
            host.contains("kugou") -> "https://www.kugou.com/"
            host.contains("migu") -> "https://music.migu.cn/"
            else -> ""
        }
    }

    // ---------------- 文件位置 ----------------

    private fun downloadDir(ctx: Context): File {
        @Suppress("DEPRECATION")
        val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MUSIC), "洛雪音乐")
        dir.mkdirs()
        return dir
    }

    private fun targetFile(ctx: Context, task: Task, ext: String): File =
        File(downloadDir(ctx), fileName(task, ext))

    private fun fileName(task: Task, ext: String): String {
        val artist = sanitize(task.artist).ifBlank { "未知歌手" }
        val title = sanitize(task.title).ifBlank { "未知歌曲" }
        return "$artist - $title$ext"
    }

    private fun sanitize(text: String): String = text.replace(Regex("[\\\\/:*?\"<>|]"), "_").trim().take(60)

    private fun extensionFor(url: String?): String = when {
        url == null -> ".mp3"
        url.contains(".flac") -> ".flac"
        url.contains(".m4a") -> ".m4a"
        url.contains(".wav") -> ".wav"
        url.contains(".ogg") -> ".ogg"
        url.contains(".mp3") -> ".mp3"
        else -> ".mp3"
    }

    // ---------------- 异常与格式 ----------------

    class NoSourceException(message: String) : Exception(message)
    class NoSpaceException(message: String) : Exception(message)
    class BadContentException(message: String) : Exception(message)

    enum class AudioFormat(val extension: String) {
        Flac(".flac"), Mp3(".mp3"), M4a(".m4a"), Wav(".wav"), Ogg(".ogg"), Jpeg(".jpg"), Unknown(".mp3");

        companion object {
            /** 读 16 字节魔数判定真实格式 */
            fun sniff(head: ByteArray): AudioFormat? {
                if (head.size < 4) return null
                fun starts(vararg bytes: Int): Boolean = head.size >= bytes.size &&
                    bytes.indices.all { head[it] == bytes[it].toByte() }
                fun ascii(offset: Int, text: String): Boolean {
                    if (head.size < offset + text.length) return false
                    return text.indices.all { head[offset + it] == text[it].code.toByte() }
                }
                return when {
                    starts(0x66, 0x4C, 0x61, 0x43) -> Flac // fLaC
                    starts(0x4F, 0x67, 0x67, 0x53) -> Ogg  // OggS
                    ascii(0, "RIFF") && ascii(8, "WAVE") -> Wav
                    ascii(4, "ftyp") -> M4a
                    starts(0xFF, 0xFB) || starts(0xFF, 0xF3) || starts(0xFF, 0xF2) -> Mp3
                    starts(0xFF, 0xD8) -> Jpeg // 混入的 JPEG 数据 → 坏流
                    else -> null
                }
            }
        }
    }
}
