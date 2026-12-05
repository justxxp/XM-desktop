package com.lxmusic.mobile.mediasource

import android.content.Context
import android.util.Base64
import android.util.Log
import com.whl.quickjs.android.QuickJSLoader
import com.whl.quickjs.wrapper.JSCallFunction
import com.whl.quickjs.wrapper.JSObject
import com.whl.quickjs.wrapper.QuickJSContext
import kotlinx.coroutines.CompletableDeferred
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import kotlinx.coroutines.withTimeoutOrNull
import org.json.JSONArray
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.KeyFactory
import java.security.MessageDigest
import java.security.spec.X509EncodedKeySpec
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import javax.crypto.Cipher
import javax.crypto.spec.IvParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlin.coroutines.resume

/**
 * 洛雪自定义源运行时。
 *
 * 宿主协议移植自 lx-music-mobile（android/.../userApi/QuickJS.java + assets/script/user-api-preload.js）：
 * - preload 用官方脚本，本文件只实现它需要的宿主能力
 * - JS → 宿主：__lx_native_call__(key, action, data)；action: request / response / init
 * - 宿主 → JS：__lx_native__(key, action, data)；action: request（派发事件）/ response（HTTP 回包）
 * - 事件派发：宿主调用 __lx_native__(key,'request',{requestKey,data:{source,action,info}})
 *   脚本 Promise 完成后回调 nativeCall('response',{requestKey,status,result})
 *
 * 线程模型：QuickJSContext 只能单线程访问，所有 JS 调用都在 engine 单线程里执行；
 * HTTP 在独立线程做，完成后投递回引擎线程再注入。
 */
internal object LxSourceEngine {
    private const val TAG = "LX-Source"
    private const val KEY = "lxam"
    private const val HTTP_CONNECT_TIMEOUT_MS = 15_000
    private const val HTTP_READ_TIMEOUT_MS = 30_000
    private const val EVENT_TIMEOUT_MS = 20_000L
    private const val TASK_TIMEOUT_MS = 30_000L
    internal const val DEFAULT_UA = "Mozilla/5.0 (Windows NT 10.0; Win64; x64) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/120.0.0.0 Safari/537.36"

    private val engine = Executors.newSingleThreadExecutor { r ->
        Thread(r, "lx-source-engine").apply { isDaemon = true }
    }

    @Volatile private var ctx: QuickJSContext? = null
    @Volatile private var global: JSObject? = null
    @Volatile private var scriptPath: String? = null
    @Volatile private var initialized: Boolean = false

    /** 脚本 init 信息：{ info: { sources: { kw: {...} } } } */
    @Volatile var lastInit: JSONObject? = null
        private set

    /** 最近一次加载错误（设置页可见） */
    @Volatile var lastError: String? = null
        private set

    /** 最近一次取流结果说明（设置页可见） */
    @Volatile var lastResult: String? = null
        private set

    private val eventDeferreds = ConcurrentHashMap<String, CompletableDeferred<JSONObject>>()

    /** 每个脚本支持哪些平台（init 时记录），兜底时跳过不支持的脚本 */
    private val scriptSources = ConcurrentHashMap<String, Set<String>>()

    @Volatile private var appContext: Context? = null

    /** 调试日志：同时写 Logcat 与 files/lx-debug.log */
    private fun trace(message: String) {
        Log.i(TAG, message)
        runCatching {
            val ctx = appContext ?: return
            val file = File(ctx.filesDir, "lx-debug.log")
            if (file.length() > 256 * 1024) file.delete()
            file.appendText(message.replace("\n", " ") + "\n")
        }
    }

    // ================= 脚本库（filesDir/lx-scripts + index.json） =================

    data class ScriptEntry(val file: String, val name: String, val version: String, val author: String)

    private const val PREFS = "lx_source"
    private const val KEY_FILE = "script_file"
    private const val DIR = "lx-scripts"
    private const val INDEX = "index.json"

    private fun dir(context: Context): File = File(context.filesDir, DIR).apply { mkdirs() }
    private fun indexFile(context: Context): File = File(dir(context), INDEX)

    private fun readIndex(context: Context): MutableList<ScriptEntry> = runCatching {
        val arr = JSONArray(indexFile(context).readText())
        (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            val file = o.optString("file")
            if (file.isBlank() || !File(dir(context), file).exists()) return@mapNotNull null
            ScriptEntry(file, o.optString("name"), o.optString("version"), o.optString("author"))
        }.toMutableList()
    }.getOrElse { mutableListOf() }

    private fun writeIndex(context: Context, list: List<ScriptEntry>) {
        val arr = JSONArray()
        list.forEach { e ->
            arr.put(JSONObject().put("file", e.file).put("name", e.name)
                .put("version", e.version).put("author", e.author))
        }
        indexFile(context).writeText(arr.toString())
    }

    /** 首次启动：把内置脚本铺到应用目录 */
    private fun seed(context: Context) {
        if (indexFile(context).exists()) return
        runCatching {
            val manifest = JSONArray(context.assets.open("lx-sources/manifest.json").bufferedReader().use { it.readText() })
            val list = mutableListOf<ScriptEntry>()
            for (i in 0 until manifest.length()) {
                val o = manifest.optJSONObject(i) ?: continue
                val file = o.optString("file")
                if (file.isBlank()) continue
                val target = File(dir(context), file)
                if (!target.exists()) {
                    context.assets.open("lx-sources/" + file).use { input ->
                        target.outputStream().use { out -> input.copyTo(out) }
                    }
                }
                list += ScriptEntry(file, o.optString("name"), o.optString("version"), o.optString("author"))
            }
            writeIndex(context, list)
        }.onFailure { Log.w(TAG, "内置脚本初始化失败: ${it.message}") }
    }

    fun scripts(context: Context): List<ScriptEntry> {
        seed(context)
        return readIndex(context)
    }

    fun selectedFile(context: Context): String? =
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).getString(KEY_FILE, null)

    fun currentName(context: Context): String {
        val file = selectedFile(context) ?: return "未选择脚本"
        return scripts(context).firstOrNull { it.file == file }?.let { "${it.name} ${it.version}" } ?: "未选择脚本"
    }

    /** 当前生效脚本名 */
    fun currentScriptName(context: Context): String {
        val file = scriptPath ?: return ""
        return scripts(context).firstOrNull { it.file == file.substringAfterLast('/') }?.let { "${it.name} ${it.version}" } ?: ""
    }

    fun total(context: Context): Int = scripts(context).size

    private fun parseMeta(text: String, hint: String): Pair<String, String> {
        val name = Regex("@name\\s+(.+)").find(text)?.groupValues?.get(1)?.trim().orEmpty().ifBlank { hint }
        val version = Regex("@version\\s+(\\S+)").find(text)?.groupValues?.get(1)?.trim().orEmpty()
        return name to version
    }

    /** 确保脚本就绪（未加载则加载），供取流前调用 */
    suspend fun awaitReady(context: Context): Boolean {
        if (initialized) return true
        return autoLoad(context)
    }

    /** 启动时自动加载上次选中的脚本（否则新进程里取流会因「脚本未加载」直接跳过） */
    suspend fun autoLoad(context: Context): Boolean {
        val file = selectedFile(context) ?: return false
        val entry = scripts(context).firstOrNull { it.file == file } ?: return false
        if (initialized && scriptPath == File(dir(context), entry.file).absolutePath) return true
        scriptPath = File(dir(context), entry.file).absolutePath
        trace("自动加载脚本 " + entry.name)
        return ensureLoaded(context, entry)
    }

    /** 载入脚本 */
    suspend fun load(context: Context, entry: ScriptEntry): Boolean {
        val file = File(dir(context), entry.file)
        if (!file.exists()) return false
        scriptPath = file.absolutePath
        initialized = false
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY_FILE, entry.file).apply()
        return ensureLoaded(context, entry)
    }

    /** 删除脚本：删文件 + 删索引项 + 清选择（无黑名单，可再次导入） */
    fun delete(context: Context, entry: ScriptEntry) {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (selectedFile(context) == entry.file) {
            prefs.edit().remove(KEY_FILE).apply()
            reset()
        }
        runCatching { File(dir(context), entry.file).delete() }
        writeIndex(context, readIndex(context).filterNot { it.file == entry.file })
    }

    /** 导入字节流 → 落盘 → 解析元信息 → 登记索引 → 加载 */
    suspend fun import(context: Context, bytes: ByteArray, hint: String): String? {
        if (bytes.isEmpty()) return "内容为空"
        seed(context)
        val file = "imp_" + System.currentTimeMillis() + ".js"
        val target = File(dir(context), file)
        runCatching { target.writeBytes(bytes) }.onFailure { return "写入失败：" + (it.message ?: "") }
        val text = runCatching { target.readText() }.getOrDefault("")
        val (parsedName, version) = parseMeta(text, hint.ifBlank { "导入脚本" })
        val entry = ScriptEntry(file, parsedName, version, "导入")
        writeIndex(context, readIndex(context) + entry)
        scriptPath = target.absolutePath
        initialized = false
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY_FILE, file).apply()
        return if (ensureLoaded(context, entry)) null
        else "脚本加载失败" + (lastError?.let { "：$it" } ?: "")
    }

    /** 从链接导入 */
    suspend fun importUrl(context: Context, url: String): String? = withContext(Dispatchers.IO) {
        val bytes = runCatching {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                connectTimeout = 15_000
                readTimeout = 30_000
                instanceFollowRedirects = true
                setRequestProperty("User-Agent", "Mozilla/5.0 (Windows NT 10.0; Win64; x64) LXAM/0.1")
            }
            val code = conn.responseCode
            if (code !in 200..299) return@withContext "HTTP " + code
            conn.inputStream.use { it.readBytes() }
        }.getOrElse { return@withContext "下载失败：" + (it.message ?: "") }
        import(context, bytes, url.substringAfterLast('/').substringBefore('?'))
    }

    // ================= 引擎 =================

    private fun reset() {
        runCatching {
            engine.submit {
                runCatching { ctx?.destroy() }
                ctx = null
                global = null
                initialized = false
                lastInit = null
            }.get(5, TimeUnit.SECONDS)
        }
    }

    private suspend fun <T> onEngine(block: () -> T): T = withContext(Dispatchers.IO) {
        suspendCancellableCoroutine { cont ->
            val future = engine.submit<T> { block() }
            cont.invokeOnCancellation { future.cancel(true) }
            try {
                cont.resume(future.get(TASK_TIMEOUT_MS, TimeUnit.MILLISECONDS))
            } catch (e: TimeoutException) {
                Log.e(TAG, "引擎任务超时，重建引擎")
                runCatching { engine.shutdownNow() }
                try {
                    cont.resume(block())
                } catch (t: Throwable) {
                    cont.cancel(t)
                }
            } catch (e: Throwable) {
                // 用 resumeWithException 而不是 cancel：否则真实异常会被吞成 CancellationException
                cont.resumeWith(Result.failure(e.cause ?: e))
            }
        }
    }

    /** 执行脚本：官方 preload + lx_setup + 脚本本体 */
    suspend fun ensureLoaded(context: Context, entry: ScriptEntry): Boolean {
        val path = scriptPath ?: return false
        val file = File(path)
        if (!file.exists()) return false
        if (initialized && scriptPath == path) return true
        return try {
            val raw = file.readText()
            onEngine {
                runCatching { ctx?.destroy() }
                QuickJSLoader.init()
                val c = QuickJSContext.create()
                c.setConsole(object : QuickJSContext.Console {
                    override fun log(message: String) { Log.d(TAG, "[js] " + message) }
                    override fun info(message: String) { Log.i(TAG, "[js] " + message) }
                    override fun warn(message: String) { Log.w(TAG, "[js] " + message) }
                    override fun error(message: String) { Log.e(TAG, "[js] " + message) }
                })
                val g = c.globalObject
                g.setProperty("__lx_native_call__", JSCallFunction { args ->
                    if (args.size >= 3 && args[0]?.toString() == KEY) {
                        handleNative(args[1]?.toString().orEmpty(), args[2]?.toString() ?: "{}")
                    }
                    null
                })
                g.setProperty("__lx_native_call__utils_str2b64", JSCallFunction { args ->
                    Base64.encodeToString(args.firstOrNull()?.toString()?.toByteArray() ?: ByteArray(0), Base64.NO_WRAP)
                })
                g.setProperty("__lx_native_call__utils_b642buf", JSCallFunction { args ->
                    val bytes = Base64.decode(args.firstOrNull()?.toString() ?: "", Base64.NO_WRAP)
                    bytes.joinToString(",") { (it.toInt() and 0xff).toString() }.let { "[$it]" }
                })
                g.setProperty("__lx_native_call__utils_str2md5", JSCallFunction { args ->
                    val rawArg = args.firstOrNull()?.toString() ?: ""
                    val decoded = runCatching { java.net.URLDecoder.decode(rawArg, "UTF-8") }.getOrDefault(rawArg)
                    md5Hex(decoded)
                })
                g.setProperty("__lx_native_call__utils_aes_encrypt", JSCallFunction { args ->
                    runCatching {
                        aesEncrypt(
                            args.getOrNull(0)?.toString() ?: "",
                            args.getOrNull(1)?.toString() ?: "",
                            args.getOrNull(2)?.toString() ?: "",
                            args.getOrNull(3)?.toString() ?: "",
                        )
                    }.getOrDefault("")
                })
                g.setProperty("__lx_native_call__utils_rsa_encrypt", JSCallFunction { args ->
                    runCatching {
                        rsaEncrypt(
                            args.getOrNull(0)?.toString() ?: "",
                            args.getOrNull(1)?.toString() ?: "",
                            args.getOrNull(2)?.toString() ?: "",
                        )
                    }.getOrDefault("")
                })
                g.setProperty("__lx_native_call__set_timeout", JSCallFunction { args ->
                    val id = (args.getOrNull(0) as? Number)?.toLong() ?: 0L
                    val delay = (args.getOrNull(1) as? Number)?.toInt() ?: 0
                    engine.execute { runCatching { callJs("__set_timeout__", JSONObject().put("id", id)) } }
                    null
                })
                ctx = c
                global = g
                appContext = context.applicationContext
                trace("引擎已创建")
                val preload = context.assets.open("lx-sources/user-api-preload.js").bufferedReader().use { it.readText() }
                c.evaluate(preload, "user-api-preload.js")
                trace("官方 preload 已执行")
                g.getJSFunction("lx_setup")?.call(KEY, entry.file, entry.name, "", entry.version, entry.author, "", raw)
                trace("lx_setup 已调用")
                try {
                    c.evaluate(raw, "lx-source.js")
                } catch (e: Exception) {
                    // 混淆源自校验会抛错，但 init 已就绪时按洛雪规则算成功
                    if (lastInit == null) {
                        lastError = describe(e)
                        Log.e(TAG, "脚本执行失败", e)
                        throw e
                    }
                    Log.w(TAG, "脚本执行抛错但已初始化，视为成功: ${e.message}")
                }
                initialized = true
                trace("脚本执行完成")
                true
            }
        } catch (e: Throwable) {
            Log.e(TAG, "加载脚本失败", e)
            if (lastError == null) lastError = describe(e)
            false
        }
    }

    /** 宿主 → JS */
    private fun callJs(action: String, data: JSONObject?) {
        val fn = global?.getJSFunction("__lx_native__") ?: return
        val payload = data?.toString() ?: "null"
        fn.call(KEY, action, payload)
    }

    /** JS → 宿主 */
    private fun handleNative(action: String, dataJson: String) {
        when (action) {
            "request" -> {
                val data = runCatching { JSONObject(dataJson) }.getOrNull() ?: return
                val requestKey = data.optString("requestKey")
                val url = data.optString("url")
                val options = data.optJSONObject("options") ?: JSONObject()
                Thread {
                    trace("脚本请求 HTTP " + url)
                    val (error, response) = httpRequest(url, options)
                    engine.execute {
                        runCatching {
                            callJs("response", JSONObject().put("requestKey", requestKey)
                                .put("error", error).put("response", response))
                        }
                    }
                }.start()
            }
            "response" -> {
                val data = runCatching { JSONObject(dataJson) }.getOrNull() ?: return
                trace("脚本回包 status=" + data.optBoolean("status") + " error=" + data.optString("errorMessage") + " url=" + data.optJSONObject("result")?.optJSONObject("data")?.optString("url").orEmpty())
                eventDeferreds.remove(data.optString("requestKey"))?.complete(data)
            }
            "init" -> {
                lastInit = runCatching { JSONObject(dataJson) }.getOrNull()
                lastInit?.optJSONObject("info")?.optJSONObject("sources")?.keys()?.asSequence()?.forEach { key ->
                    scriptSources[scriptPath ?: ""] = (scriptSources[scriptPath ?: ""] ?: emptySet()) + key
                }
                trace("脚本 init sources=" + (lastInit?.optJSONObject("info")?.optJSONObject("sources")?.length() ?: 0))
            }
            "showUpdateAlert" -> Unit
            "log" -> Log.i(TAG, "[js] $dataJson")
            else -> Log.d(TAG, "native action: $action")
        }
    }

    /** 派发事件给脚本并等结果 */
    private suspend fun dispatchEvent(source: String, action: String, info: JSONObject): JSONObject? {
        val requestKey = "req" + System.nanoTime()
        val deferred = CompletableDeferred<JSONObject>()
        eventDeferreds[requestKey] = deferred
        try {
            trace("派发事件 source=" + source + " action=" + action + " info=" + info.toString().take(300))
            onEngine {
                callJs("request", JSONObject().put("requestKey", requestKey)
                    .put("data", JSONObject().put("source", source).put("action", action).put("info", info)))
            }
            val result = withTimeoutOrNull(EVENT_TIMEOUT_MS) { deferred.await() }
            if (result == null) {
                lastResult = "取流超时（20s）"
                return null
            }
            if (!result.optBoolean("status")) {
                lastResult = "脚本返回失败：" + result.optString("errorMessage")
                return null
            }
            return result.optJSONObject("result")
        } finally {
            eventDeferreds.remove(requestKey)
        }
    }

    /**
     * 取播放地址。
     * @param musicInfo 完整歌曲信息（洛雪约定：songmid/hash/rid/id 等平台字段都要给）
     */
    suspend fun musicUrl(source: String, musicInfo: JSONObject, quality: String): String? {
        if (!initialized) {
            lastResult = "脚本未加载"
            return null
        }
        val info = JSONObject().put("type", quality).put("musicInfo", musicInfo)
        val result = dispatchEvent(source, "musicUrl", info) ?: return null
        val url = result.optJSONObject("data")?.optString("url").orEmpty()
        if (url.isBlank() || !url.startsWith("http")) {
            lastResult = "脚本返回的地址无效"
            return null
        }
        lastResult = "取流成功：" + source
        return url
    }

    /** 取歌词（脚本 lyric 动作），失败返回 null */
    suspend fun lyricText(source: String, musicInfo: JSONObject): String? {
        if (!initialized) return null
        val result = dispatchEvent(source, "lyric", JSONObject().put("musicInfo", musicInfo)) ?: return null
        val data = result.optJSONObject("data") ?: return null
        val lyric = data.optString("lyric").ifBlank { data.optString("lrc") }.ifBlank { data.optString("text") }
        return lyric.ifBlank { null }
    }

    /** 取封面地址（脚本 pic 动作） */
    suspend fun picUrl(source: String, musicInfo: JSONObject): String? {
        if (!initialized) return null
        val result = dispatchEvent(source, "pic", JSONObject().put("musicInfo", musicInfo)) ?: return null
        val data = result.optJSONObject("data") ?: return null
        val url = data.optString("url").ifBlank { data.optString("pic") }.ifBlank { data.optString("cover") }
        return url.takeIf { it.startsWith("http") }
    }

    /** 校验播放地址：发一个 Range 请求，确认真的能取到音频（脚本有时给已失效的代理链） */
    suspend fun validateUrl(url: String): Pair<Boolean, String?> = withContext(Dispatchers.IO) {
        try {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = "GET"
                connectTimeout = 3_000
                readTimeout = 3_000
                instanceFollowRedirects = true
                setRequestProperty("Range", "bytes=0-511")
                setRequestProperty("User-Agent", DEFAULT_UA)
            }
            val code = conn.responseCode
            val type = (conn.contentType ?: "").lowercase()
            conn.inputStream.use { it.readNBytes(512) }
            if (code !in 200..299) {
                Log.w(TAG, "地址校验失败 HTTP " + code + " " + url.take(120))
                return@withContext (false to null)
            }
            val ok = type.startsWith("audio") || type.contains("octet-stream") ||
                type.startsWith("video") || type.startsWith("application/ogg") || type.startsWith("application/x-")
            if (!ok) Log.w(TAG, "地址校验失败 content-type=" + type + " " + url.take(120))
            (ok to type.ifBlank { null })
        } catch (e: Exception) {
            Log.w(TAG, "地址校验异常: " + (e.message ?: "") + " " + url.take(120))
            (false to null)
        }
    }

    /**
     * 取流 + 自动兜底：首选脚本失败时依次尝试其它已安装脚本。
     * 某些源的上游会时好时坏（QQ 503、酷我部分歌曲只支持手机端），
     * 换脚本往往就能拿到可用地址。
     */
    suspend fun musicUrlWithFallback(
        context: Context,
        source: String,
        musicInfo: JSONObject,
        quality: String,
        maxScripts: Int = 8,
    ): String? {
        musicUrl(source, musicInfo, quality)?.let { return it }
        val candidates = scripts(context)
            .filter { it.file != selectedFile(context) }
            .filter { candidate ->
                // 已知不支持该平台的脚本直接跳过（未知的一律试）
                val known = scriptSources[candidate.file]
                known == null || known.contains(source)
            }
            .take(maxScripts - 1)
        for (candidate in candidates) {
            trace("兜底换脚本：" + candidate.name)
            val ok = runCatching { load(context, candidate) }.getOrDefault(false)
            if (!ok) continue
            val url = musicUrl(source, musicInfo, quality)
            if (!url.isNullOrBlank()) {
                trace("兜底成功：" + candidate.name)
                // 兜底脚本保持加载状态，后续歌曲优先用它
                return url
            }
        }
        return null
    }

    /** 脚本支持的源（来自 init 信息） */
    fun sources(): List<Pair<String, String>> {
        val info = lastInit?.optJSONObject("info")?.optJSONObject("sources") ?: return emptyList()
        return info.keys().asSequence().map { it to info.optJSONObject(it)?.optString("type").orEmpty() }.toList()
    }

    fun status(): String = when {
        scriptPath == null -> "未导入脚本"
        !initialized -> "未加载" + (lastError?.let { "：$it" } ?: "")
        else -> "已加载 · ${sources().size} 个源" + (lastResult?.let { " · $it" } ?: "")
    }

    // ================= 工具 =================

    /** 与官方一致：body 尽量解析成对象；headers 用小写键；带 statusCode/statusMessage/url/ok */
    private fun httpRequest(url: String, options: JSONObject): Pair<String?, JSONObject> {
        return try {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                requestMethod = (options.optString("method", "get")).uppercase()
                connectTimeout = HTTP_CONNECT_TIMEOUT_MS
                readTimeout = HTTP_READ_TIMEOUT_MS
                instanceFollowRedirects = true
                setRequestProperty("User-Agent", DEFAULT_UA)
                setRequestProperty("Accept", "*/*")
            }
            val headers = options.optJSONObject("headers")
            headers?.keys()?.forEach { k -> conn.setRequestProperty(k, headers.optString(k)) }
            val body = options.optString("body")
            if (body.isNotBlank() && conn.requestMethod != "GET") {
                conn.doOutput = true
                conn.outputStream.use { it.write(body.toByteArray()) }
            }
            val code = conn.responseCode
            val text = (if (code in 200..299) conn.inputStream else conn.errorStream)
                ?.bufferedReader()?.use { it.readText() }.orEmpty()
            val headerJson = JSONObject()
            conn.headerFields.forEach { (k, v) -> if (k != null) headerJson.put(k.lowercase(), v.joinToString(", ")) }
            // 官方实现会尽量把 body 解析成 JSON 对象，脚本据此取 token 等字段
            val parsed = runCatching { org.json.JSONTokener(text).nextValue() }.getOrNull()
            val bodyValue = if (parsed != null && (parsed is JSONObject || parsed is JSONArray)) parsed else text
            null to JSONObject().put("statusCode", code)
                .put("statusMessage", conn.responseMessage ?: "")
                .put("headers", headerJson)
                .put("body", bodyValue)
                .put("url", conn.url.toString())
                .put("ok", code in 200..299)
        } catch (e: Exception) {
            (e.message ?: "request failed") to JSONObject()
        }
    }

    /** 把异常转成一句人话 */
    private fun describe(e: Throwable): String {
        val cause = e.cause
        val msg = (cause?.message ?: e.message)?.takeIf { it.isNotBlank() }
        val first = e.stackTrace.firstOrNull()?.toString()?.trim()
        return listOfNotNull(msg, first?.takeIf { it.isNotBlank() && !it.contains("at org.yaqmc") })
            .joinToString(" | ")
            .ifBlank { e.javaClass.simpleName }
    }

    private fun md5Hex(text: String): String =
        MessageDigest.getInstance("MD5").digest(text.toByteArray()).joinToString("") { "%02x".format(it) }

    /** AES 加密（入参出参 base64），mode: AES/CBC/PKCS7Padding 或 AES（ECB/NoPadding） */
    private fun aesEncrypt(dataB64: String, keyB64: String, ivB64: String, mode: String): String {
        val cipher = Cipher.getInstance(if (mode.contains("CBC")) "AES/CBC/PKCS7Padding" else "AES/ECB/NoPadding")
        val key = SecretKeySpec(Base64.decode(keyB64, Base64.NO_WRAP), "AES")
        if (mode.contains("CBC")) {
            cipher.init(Cipher.ENCRYPT_MODE, key, IvParameterSpec(Base64.decode(ivB64, Base64.NO_WRAP)))
        } else {
            cipher.init(Cipher.ENCRYPT_MODE, key)
        }
        val out = cipher.doFinal(Base64.decode(dataB64, Base64.NO_WRAP))
        return Base64.encodeToString(out, Base64.NO_WRAP)
    }

    /** RSA 加密（NoPadding），key 为 base64 公钥 */
    private fun rsaEncrypt(dataB64: String, keyB64: String, padding: String): String {
        val pub = KeyFactory.getInstance("RSA")
            .generatePublic(X509EncodedKeySpec(Base64.decode(keyB64, Base64.NO_WRAP)))
        val cipher = Cipher.getInstance(
            if (padding.contains("OAEP")) "RSA/ECB/OAEPWithSHA1AndMGF1Padding" else "RSA/ECB/NoPadding",
        )
        cipher.init(Cipher.ENCRYPT_MODE, pub)
        val out = cipher.doFinal(Base64.decode(dataB64, Base64.NO_WRAP))
        return Base64.encodeToString(out, Base64.NO_WRAP)
    }
}
