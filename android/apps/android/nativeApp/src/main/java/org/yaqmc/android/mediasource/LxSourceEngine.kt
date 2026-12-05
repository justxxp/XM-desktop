package org.yaqmc.android.mediasource

import android.content.Context
import android.util.Base64
import android.util.Log
import com.whl.quickjs.android.QuickJSLoader
import com.whl.quickjs.wrapper.JSCallFunction
import com.whl.quickjs.wrapper.JSObject
import com.whl.quickjs.wrapper.QuickJSContext
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.suspendCancellableCoroutine
import kotlinx.coroutines.withContext
import org.json.JSONObject
import java.io.File
import java.net.HttpURLConnection
import java.net.URL
import java.security.MessageDigest
import java.util.concurrent.ConcurrentHashMap
import java.util.concurrent.Executors
import java.util.concurrent.TimeUnit
import java.util.concurrent.TimeoutException
import javax.crypto.Cipher
import javax.crypto.spec.IvParameterSpec
import javax.crypto.spec.SecretKeySpec
import kotlin.coroutines.resume

/**
 * 洛雪自定义源运行时（QuickJS）。
 *
 * 设计要点（来自参考项目踩坑记录，见 docs/REFERENCE-NOTES.zh-CN.md）：
 * - QuickJSContext 必须单线程访问：所有 JS 操作都在 engineExecutor 里做
 * - 引擎线程内的 native 回调必须立即返回：HTTP 甩到 IO 线程，结果放 pendingHttp 再注入
 * - 每次执行脚本都重建 context（重复顶层 const 会 redeclaration）
 * - 任务 15s 看门狗，超时判定脚本卡死 → 重建引擎
 * - 脚本抛错但已 send(inited)/已注册 handler → 按洛雪规则视为初始化成功
 */
object LxSourceEngine {
    private const val TAG = "LX-Source"
    private const val TASK_TIMEOUT_MS = 20_000L
    private const val HTTP_CONNECT_TIMEOUT_MS = 15_000
    private const val HTTP_READ_TIMEOUT_MS = 30_000

    private val engine = Executors.newSingleThreadExecutor { r ->
        Thread(r, "lx-source-engine").apply { isDaemon = true }
    }

    @Volatile private var context: QuickJSContext? = null
    @Volatile private var global: JSObject? = null
    @Volatile private var scriptPath: String? = null
    @Volatile private var initialized: Boolean = false

    /** 最近一次取流的结果说明（用于设置页排查） */
    @Volatile var lastResult: String? = null
        private set

    /** 源脚本 send(inited) 的数据（含 sources 列表） */
    @Volatile var initedJson: String? = null
        private set

    private val pendingHttp = ConcurrentHashMap<String, JSONObject>()
    private val pendingTimers = ConcurrentHashMap<Long, Long>()

    private fun ctxName(): String = "source"

    /** 已安装脚本（存于 filesDir/lx-scripts，索引在 index.json） */
    data class ScriptEntry(val file: String, val name: String, val version: String, val author: String)

    private const val PREFS = "lx_source"
    private const val KEY_FILE = "script_file"
    private const val DIR = "lx-scripts"
    private const val INDEX = "index.json"

    private fun dir(context: Context): File = File(context.filesDir, DIR).apply { mkdirs() }
    private fun indexFile(context: Context): File = File(dir(context), INDEX)

    private fun readIndex(context: Context): MutableList<ScriptEntry> = runCatching {
        val arr = org.json.JSONArray(indexFile(context).readText())
        (0 until arr.length()).mapNotNull { i ->
            val o = arr.optJSONObject(i) ?: return@mapNotNull null
            val file = o.optString("file")
            if (file.isBlank() || !File(dir(context), file).exists()) return@mapNotNull null
            ScriptEntry(file, o.optString("name"), o.optString("version"), o.optString("author"))
        }.toMutableList()
    }.getOrElse { mutableListOf() }

    private fun writeIndex(context: Context, list: List<ScriptEntry>) {
        val arr = org.json.JSONArray()
        list.forEach { e ->
            arr.put(org.json.JSONObject().put("file", e.file).put("name", e.name)
                .put("version", e.version).put("author", e.author))
        }
        indexFile(context).writeText(arr.toString())
    }

    /** 首次启动：把内置脚本铺到应用目录（之后一切以目录里的为准） */
    private fun seed(context: Context) {
        if (indexFile(context).exists()) return
        runCatching {
            val manifest = org.json.JSONArray(context.assets.open("lx-sources/manifest.json").bufferedReader().use { it.readText() })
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

    /** 当前存在的脚本（删除后立即反映） */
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

    private fun parseMeta(text: String, hint: String): Pair<String, String> {
        val name = Regex("@name\\s+(.+)").find(text)?.groupValues?.get(1)?.trim().orEmpty().ifBlank { hint }
        val version = Regex("@version\\s+(\\S+)").find(text)?.groupValues?.get(1)?.trim().orEmpty()
        return name to version
    }

    /** 载入某个脚本（真删之后仍在索引里才能载入） */
    suspend fun load(context: Context, entry: ScriptEntry): Boolean {
        val file = File(dir(context), entry.file)
        if (!file.exists()) return false
        scriptPath = file.absolutePath
        initialized = false
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY_FILE, entry.file).apply()
        return ensureLoaded(context)
    }

    /** 删除脚本：删文件 + 删索引项 + 清选择（不做黑名单，允许再次导入） */
    fun delete(context: Context, entry: ScriptEntry) {
        val prefs = context.getSharedPreferences(PREFS, Context.MODE_PRIVATE)
        if (selectedFile(context) == entry.file) {
            prefs.edit().remove(KEY_FILE).apply()
            reset()
        }
        runCatching { File(dir(context), entry.file).delete() }
        writeIndex(context, readIndex(context).filterNot { it.file == entry.file })
    }

    /** 导入字节流：写入目录、解析元信息、登记索引，并设为当前脚本 */
    suspend fun import(context: Context, bytes: ByteArray, hint: String): String? {
        if (bytes.isEmpty()) return "内容为空"
        seed(context)
        val name = hint.ifBlank { "导入脚本" }
        val file = "imp_" + System.currentTimeMillis() + ".js"
        val target = File(dir(context), file)
        runCatching { target.writeBytes(bytes) }.onFailure { return "写入失败：" + (it.message ?: "") }
        val text = runCatching { target.readText() }.getOrDefault("")
        val (parsedName, version) = parseMeta(text, name)
        writeIndex(context, readIndex(context) + ScriptEntry(file, parsedName, version, "导入"))
        scriptPath = target.absolutePath
        initialized = false
        context.getSharedPreferences(PREFS, Context.MODE_PRIVATE).edit().putString(KEY_FILE, file).apply()
        return if (ensureLoaded(context)) null else "脚本加载失败（语法或初始化错误）"
    }

    /** 从链接导入 */
    suspend fun importUrl(context: Context, url: String): String? = withContext(Dispatchers.IO) {
        val bytes = runCatching {
            val conn = (URL(url).openConnection() as HttpURLConnection).apply {
                connectTimeout = 15_000
                readTimeout = 30_000
                instanceFollowRedirects = true
                setRequestProperty("User-Agent", "LXAM/0.1 (Android)")
            }
            val code = conn.responseCode
            if (code !in 200..299) return@withContext "HTTP " + code
            conn.inputStream.use { it.readBytes() }
        }.getOrElse { return@withContext "下载失败：" + (it.message ?: "") }
        import(context, bytes, url.substringAfterLast('/').substringBefore('?'))
    }

    fun total(context: Context): Int = scripts(context).size

    private fun reset() {
        runCatching {
            engine.submit {
                runCatching { context?.destroy() }
                context = null
                global = null
                initialized = false
                initedJson = null
            }.get(5, TimeUnit.SECONDS)
        }
    }

    /** 在引擎线程执行并等待结果（带看门狗） */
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
                cont.cancel(e.cause ?: e)
            }
        }
    }

    private fun createContext(): QuickJSContext {
        QuickJSLoader.init()
        val ctx = QuickJSContext.create()
        val g = ctx.globalObject
        g.setProperty("__lx_native_call__", JSCallFunction { args -> handleNative(args) })
        context = ctx
        global = g
        return ctx
    }

    /** 执行脚本（幂等：已初始化则跳过） */
    suspend fun ensureLoaded(context: Context): Boolean {
        val path = scriptPath ?: return false
        val file = File(path)
        if (!file.exists()) return false
        if (initialized && scriptPath == path) return true
        return try {
            onEngine {
                val ctx = createContext()
                ctx.evaluate(PRELOAD, "lx-preload.js")
                val script = file.readText()
                initedJson = null
                // 填充 currentScriptInfo（部分源会校验脚本名/版本）
                runCatching {
                    val name = Regex("@name\\s+(.+)").find(script)?.groupValues?.get(1)?.trim().orEmpty()
                    val version = Regex("@version\\s+(\\S+)").find(script)?.groupValues?.get(1)?.trim().orEmpty()
                    val author = Regex("@author\\s+(.+)").find(script)?.groupValues?.get(1)?.trim().orEmpty()
                    global?.getJSFunction("__lx_setup__")?.call(
                        org.json.JSONObject()
                            .put("name", name)
                            .put("version", version)
                            .put("author", author)
                            .put("rawScript", script).toString(),
                    )
                }
                try {
                    ctx.evaluate(script, "lx-source.js")
                } catch (e: Exception) {
                    // 混淆源自校验会抛错，但 handler/inited 已就绪时按洛雪规则算成功
                    val hasHandler = (global?.getJSFunction("__lx_has_handler__")?.call("request") as? Boolean) ?: false
                    if (initedJson == null && !hasHandler) throw e
                    Log.w(TAG, "脚本执行抛错但已注册 handler，视为成功: ${e.message}")
                }
                scriptPath = file.absolutePath
                initialized = true
                true
            }
        } catch (e: Throwable) {
            Log.e(TAG, "加载脚本失败", e)
            false
        }
    }

    /** 源列表（来自脚本 send(inited) 的 sources） */
    fun sources(): List<Pair<String, String>> {
        val json = initedJson ?: return emptyList()
        return runCatching {
            val obj = JSONObject(json)
            val sources = obj.optJSONObject("sources") ?: return emptyList()
            sources.keys().asSequence().mapNotNull { key ->
                val name = sources.optJSONObject(key)?.optString("name").orEmpty().ifBlank { key }
                key to name
            }.toList()
        }.getOrDefault(emptyList())
    }

    /**
     * 取播放地址。
     * @param source 平台代码（kw/kg/tx/wy/mg）
     * @param songmid 该平台的纯 id（QQ 用 songmid、酷狗用 hash，不要带下划线拼接）
     */
    suspend fun musicUrl(
        source: String,
        songmid: String,
        quality: String = "320k",
        name: String = "",
        singer: String = "",
    ): String? {
        if (!initialized) return null
        val payload = JSONObject().apply {
            put("source", source)
            put("action", "musicUrl")
            put("info", JSONObject().apply {
                put("type", quality)
                put("musicInfo", JSONObject().apply {
                    put("songmid", songmid)
                    put("hash", songmid)
                    put("name", name)
                    put("singer", singer)
                    put("albumName", "")
                })
            })
        }
        return try {
            onEngine { dispatch(payload.toString()) }
        } catch (e: Throwable) {
            Log.e(TAG, "取流失败: ${e.message}", e)
            lastResult = "取流异常：" + (e.message ?: "")
            null
        }
    }

    /** 引擎线程内：调用 handler，返回 Promise resolve 的字符串 */
    private fun dispatch(dataJson: String): String? {
        val g = global ?: return null
        val fn = g.getJSFunction("__lx_dispatch__") ?: return null
        val holder = fn.call(dataJson) as? JSObject ?: return null
        val deadline = System.currentTimeMillis() + TASK_TIMEOUT_MS
        while (System.currentTimeMillis() < deadline) {
            pumpOnce()
            if (holder.getJSFunction("isDone")?.call() == true) {
                val err = holder.getJSFunction("failure")?.call()?.toString()
                val out = holder.getJSFunction("get")?.call()?.toString()
                if (out == null || out == "null" || out == "undefined") {
                    Log.w(TAG, "脚本返回空 URL，error=" + err)
                    return null
                }
                return out
            }
        }
        Log.w(TAG, "取流超时")
        return null
    }

    /** 注入已完成的 HTTP / 到期定时器，并驱动 Promise job */
    private fun pumpOnce() {
        val g = global ?: return
        val inject = g.getJSFunction("__lx_on_response__")
        if (pendingHttp.isNotEmpty()) {
            for ((key, value) in pendingHttp.entries.toList()) {
                pendingHttp.remove(key)
                runCatching { inject?.call("http", value.toString()) }
            }
        }
        val now = System.currentTimeMillis()
        val due = pendingTimers.filterValues { it <= now }.keys.toList()
        for (id in due) {
            pendingTimers.remove(id)
            runCatching { inject?.call("timer", JSONObject().put("id", id).toString()) }
        }
        runCatching { context?.evaluate("0", "pump") }
        Thread.sleep(5)
    }

    /** JS -> Kotlin */
    private fun handleNative(args: Array<out Any?>): String? {
        val action = args.getOrNull(0)?.toString().orEmpty()
        val dataJson = args.getOrNull(1)?.toString() ?: "{}"
        return try {
            when (action) {
                "request" -> {
                    val data = JSONObject(dataJson)
                    Thread {
                        val resp = httpRequest(data)
                        pendingHttp[data.optString("key")] = resp
                    }.start()
                    null
                }
                "inited" -> {
                    initedJson = dataJson
                    null
                }
                "schedule_timer" -> {
                    val data = JSONObject(dataJson)
                    pendingTimers[data.optLong("id")] = System.currentTimeMillis() + data.optLong("delay")
                    null
                }
                "clear_timer" -> {
                    pendingTimers.remove(JSONObject(dataJson).optLong("id"))
                    null
                }
                "log" -> {
                    Log.i(TAG, "[js] ${JSONObject(dataJson).optString("message")}")
                    null
                }
                "md5" -> md5(dataJson)
                "aes_encrypt" -> aes(dataJson, decrypt = false)
                "aes_decrypt" -> aes(dataJson, decrypt = true)
                "base64_encode" -> Base64.encodeToString(dataJson.toByteArray(), Base64.NO_WRAP)
                "base64_decode" -> String(Base64.decode(dataJson, Base64.NO_WRAP))
                "random_bytes" -> {
                    val n = dataJson.toIntOrNull() ?: 16
                    val bytes = ByteArray(n).also { java.security.SecureRandom().nextBytes(it) }
                    bytes.joinToString("") { "%02x".format(it) }
                }
                else -> null
            }
        } catch (e: Throwable) {
            Log.w(TAG, "native($action) 失败: ${e.message}")
            null
        }
    }

    private fun httpRequest(data: JSONObject): JSONObject {
        val key = data.optString("key")
        return try {
            val url = URL(data.optString("url"))
            val conn = (url.openConnection() as HttpURLConnection).apply {
                requestMethod = data.optString("method", "GET").uppercase()
                connectTimeout = HTTP_CONNECT_TIMEOUT_MS
                readTimeout = HTTP_READ_TIMEOUT_MS
            }
            val headers = data.optJSONObject("headers")
            headers?.keys()?.forEach { k -> conn.setRequestProperty(k, headers.optString(k)) }
            val body = data.optString("body")
            if (body.isNotBlank() && conn.requestMethod != "GET") {
                conn.doOutput = true
                conn.outputStream.use { it.write(body.toByteArray()) }
            }
            val code = conn.responseCode
            val stream = if (code in 200..299) conn.inputStream else conn.errorStream
            val text = stream?.bufferedReader()?.use { it.readText() }.orEmpty()
            JSONObject().apply {
                put("key", key)
                put("statusCode", code)
                put("body", text)
            }
        } catch (e: Exception) {
            JSONObject().apply {
                put("key", key)
                put("error", e.message ?: "request failed")
            }
        }
    }

    private fun md5(text: String): String =
        MessageDigest.getInstance("MD5").digest(text.toByteArray()).joinToString("") { "%02x".format(it) }

    private fun aes(dataJson: String, decrypt: Boolean): String {
        val data = JSONObject(dataJson)
        val input = if (decrypt) Base64.decode(data.optString("data"), Base64.NO_WRAP)
        else data.optString("data").toByteArray()
        val mode = data.optString("mode", "cbc").lowercase()
        val padding = data.optString("padding", "pkcs7")
        val transformation = buildString {
            append("AES/")
            append(if (mode == "ecb") "ECB" else "CBC")
            append("/")
            append(if (padding.contains("nopadding")) "NoPadding" else "PKCS5Padding")
        }
        val cipher = Cipher.getInstance(transformation)
        val key = SecretKeySpec(data.optString("key").toByteArray().copyOf(16), "AES")
        val iv = data.optString("iv").ifBlank { "0000000000000000" }.toByteArray().copyOf(16)
        cipher.init(if (decrypt) Cipher.DECRYPT_MODE else Cipher.ENCRYPT_MODE, key, IvParameterSpec(iv))
        val out = cipher.doFinal(input)
        return if (decrypt) String(out) else Base64.encodeToString(out, Base64.NO_WRAP)
    }

    /** 供日志/设置页显示 */
    fun status(): String = when {
        scriptPath == null -> "未导入脚本"
        !initialized -> "脚本已导入，未加载"
        else -> "已加载 · ${sources().size} 个源" + (lastResult?.let { " · ${it}" } ?: "")
    }

    private fun ctxTag(): String = ctxName()

    private const val PRELOAD = """
(function () {
  'use strict';
  var EVENT_NAMES = { request: 'request', inited: 'inited', updateAlert: 'updateAlert' };
  function nativeCall(action, data) {
    var payload = (typeof data === 'string') ? data : JSON.stringify(data || {});
    if (typeof __lx_native_call__ === 'function') return __lx_native_call__(action, payload);
    return null;
  }
  var handlers = {};
  var requestQueue = {};
  var seq = 0;
  globalThis.lx = {
    version: '2.0.0',
    env: 'mobile',
    EVENT_NAMES: EVENT_NAMES,
    currentScriptInfo: { name: '', version: '', author: '', description: '' },
    on: function (name, handler) { handlers[name] = handler; },
    send: function (name, data) {
      if (name === EVENT_NAMES.inited) nativeCall('inited', JSON.stringify(data || {}));
    },
    request: function (url, options, callback) {
      var opts = options || {};
      var key = 'r' + (++seq);
      if (typeof callback === 'function') requestQueue[key] = callback;
      nativeCall('request', {
        key: key, url: String(url), method: (opts.method || 'get'),
        headers: opts.headers || {}, body: opts.body || ''
      });
      return key;
    },
    utils: {
      crypto: {
        md5: function (s) { return nativeCall('md5', String(s)); },
        aesEncrypt: function (buffer, mode, key, iv) { return nativeCall('aes_encrypt', JSON.stringify({ data: buffer, mode: mode, key: key, iv: iv })); },
        aesDecrypt: function (buffer, mode, key, iv) { return nativeCall('aes_decrypt', JSON.stringify({ data: buffer, mode: mode, key: key, iv: iv })); },
        randomBytes: function (n) { return nativeCall('random_bytes', String(n)); }
      },
      buffer: {
        from: function (s) { return String(s); },
        bufToString: function (b) { return String(b); }
      }
    }
  };
  globalThis.setTimeout = function (fn, delay) {
    var id = Date.now() + Math.floor(Math.random() * 1000);
    nativeCall('schedule_timer', { id: id, delay: delay || 0 });
    timers[id] = fn;
    return id;
  };
  var timers = {};
  globalThis.clearTimeout = function (id) { delete timers[id]; nativeCall('clear_timer', { id: id }); };
  globalThis.__lx_setup__ = function (metaJson) {
    try {
      var meta = JSON.parse(metaJson);
      globalThis.lx.currentScriptInfo = {
        name: meta.name || '', version: meta.version || '', author: meta.author || '',
        description: meta.description || '', rawScript: meta.rawScript || ''
      };
    } catch (e) {}
  };
  globalThis.__lx_on_response__ = function (kind, payload) {
    payload = JSON.parse(payload);
    if (kind === 'http') {
      var cb = requestQueue[payload.key];
      if (cb) {
        delete requestQueue[payload.key];
        // 洛雪语义：回调是 (err, resp)，err 为 null 表示成功
        var err = payload.error ? { message: payload.error, statusCode: payload.statusCode || 0 } : null;
        var resp = { statusCode: payload.statusCode || 0, body: payload.body || '', headers: payload.headers || {} };
        try { cb(err, resp); } catch (e) {}
      }
    } else if (kind === 'timer') {
      var t = timers[payload.id];
      if (t) { delete timers[payload.id]; try { t(); } catch (e) {} }
    }
  };
  globalThis.__lx_has_handler__ = function (name) { return !!handlers[name]; };
  globalThis.__lx_dispatch__ = function (dataJson) {
    var data = JSON.parse(dataJson);
    var holder = { done: false, result: null, error: null };
    holder.isDone = function () { return holder.done; };
    holder.get = function () { return holder.result; };
    holder.failure = function () { return holder.error; };
    var handler = handlers[data.action];
    if (!handler) { holder.done = true; holder.error = 'no handler'; return holder; }
    try {
      var p = handler({ source: data.source, action: data.action, info: data.info });
      Promise.resolve(p).then(function (v) { holder.result = v; holder.done = true; },
        function (e) { holder.error = String(e); holder.done = true; });
    } catch (e) { holder.error = String(e); holder.done = true; }
    return holder;
  };
})();
"""
}
