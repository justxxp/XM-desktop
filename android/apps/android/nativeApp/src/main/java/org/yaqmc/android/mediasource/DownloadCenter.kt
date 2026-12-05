package org.yaqmc.android.mediasource

import android.content.ContentValues
import android.content.Context
import android.net.Uri
import android.os.Build
import android.os.Environment
import android.provider.MediaStore
import android.util.Log
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.Job
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.io.File
import java.net.HttpURLConnection
import java.net.URL

/**
 * 下载中心：把播放地址下载到本地（MediaStore /Music），并对外暴露任务进度。
 */
internal object DownloadCenter {
    private const val TAG = "LX-Download"

    enum class State { Waiting, Running, Done, Failed }

    data class Task(
        val id: String,
        val title: String,
        val artist: String,
        val album: String,
        val quality: String,
        val platform: String,
        val script: String,
        val url: String,
        val mimeType: String,
        val totalBytes: Long = -1,
        val downloadedBytes: Long = 0,
        val state: State = State.Waiting,
        val error: String? = null,
        val savedPath: String? = null,
    ) {
        val progress: Float
            get() = if (totalBytes > 0) (downloadedBytes.toFloat() / totalBytes).coerceIn(0f, 1f) else 0f
    }

    private val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
    private val _tasks = MutableStateFlow<List<Task>>(emptyList())
    val tasks: StateFlow<List<Task>> = _tasks

    private val jobs = mutableMapOf<String, Job>()

    /** 已经开始下载的歌（同 id 不重复） */
    fun exists(id: String): Boolean = _tasks.value.any { it.id == id && (it.state == State.Running || it.state == State.Done) }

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
        update(task.id) { it.copy(state = State.Running, error = null) }
        try {
            val result = withContext(Dispatchers.IO) { downloadFile(task) }
            update(task.id) {
                it.copy(state = State.Done, downloadedBytes = it.totalBytes.coerceAtLeast(it.downloadedBytes), savedPath = result)
            }
            Log.i(TAG, "下载完成: ${task.title} -> $result")
        } catch (e: Exception) {
            Log.e(TAG, "下载失败: ${task.title}", e)
            update(task.id) { it.copy(state = State.Failed, error = e.message ?: "下载失败") }
        }
    }

    private fun downloadFile(task: Task): String {
        val appContext = taskContext ?: throw IllegalStateException("下载未初始化")
        val conn = (URL(task.url).openConnection() as HttpURLConnection).apply {
            requestMethod = "GET"
            connectTimeout = 15_000
            readTimeout = 30_000
            instanceFollowRedirects = true
            setRequestProperty("User-Agent", LxSourceEngine.DEFAULT_UA)
        }
        val code = conn.responseCode
        if (code !in 200..299) throw IllegalStateException("HTTP $code")
        val total = conn.contentLengthLong
        update(task.id) { it.copy(totalBytes = total) }
        val ext = extensionFor(task.mimeType, task.url)
        val fileName = "${sanitize(task.artist)} - ${sanitize(task.title)}$ext"

        if (Build.VERSION.SDK_INT >= Build.VERSION_CODES.Q) {
            val values = ContentValues().apply {
                put(MediaStore.Audio.Media.DISPLAY_NAME, fileName)
                put(MediaStore.Audio.Media.MIME_TYPE, task.mimeType.ifBlank { mimeFor(ext) })
                put(MediaStore.Audio.Media.RELATIVE_PATH, "${Environment.DIRECTORY_MUSIC}/洛雪音乐")
                put(MediaStore.Audio.Media.IS_PENDING, 1)
            }
            val resolver = appContext.contentResolver
            val uri: Uri = resolver.insert(MediaStore.Audio.Media.EXTERNAL_CONTENT_URI, values)
                ?: throw IllegalStateException("无法创建文件")
            resolver.openOutputStream(uri)?.use { out ->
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
            values.clear()
            values.put(MediaStore.Audio.Media.IS_PENDING, 0)
            resolver.update(uri, values, null, null)
            return uri.toString()
        }

        @Suppress("DEPRECATION")
        val dir = File(Environment.getExternalStoragePublicDirectory(Environment.DIRECTORY_MUSIC), "洛雪音乐")
        dir.mkdirs()
        val file = File(dir, fileName)
        file.outputStream().use { out ->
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
        return file.absolutePath
    }

    // 任务上下文（下载时需要 contentResolver）
    private var taskContext: Context? = null
    fun attach(context: Context) {
        taskContext = context.applicationContext
    }

    private fun extensionFor(mimeType: String, url: String): String {
        val mime = mimeType.lowercase()
        return when {
            mime.contains("flac") -> ".flac"
            mime.contains("mp4") || mime.contains("aac") || mime.contains("m4a") -> ".m4a"
            mime.contains("wav") -> ".wav"
            mime.contains("ogg") -> ".ogg"
            mime.contains("mpeg") || mime.contains("mp3") -> ".mp3"
            url.contains(".flac") -> ".flac"
            url.contains(".m4a") -> ".m4a"
            url.contains(".mp3") -> ".mp3"
            else -> ".mp3"
        }
    }

    private fun mimeFor(ext: String): String = when (ext) {
        ".flac" -> "audio/flac"
        ".m4a" -> "audio/mp4"
        ".wav" -> "audio/wav"
        ".ogg" -> "audio/ogg"
        else -> "audio/mpeg"
    }

    private fun sanitize(text: String): String =
        text.replace(Regex("[\\\\/:*?\"<>|]"), "_").trim().ifBlank { "未知" }.take(60)
}
