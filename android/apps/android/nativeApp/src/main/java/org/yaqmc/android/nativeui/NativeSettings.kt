package org.yaqmc.android.nativeui

import androidx.compose.foundation.clickable
import androidx.compose.foundation.combinedClickable
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.selection.selectable
import androidx.compose.foundation.selection.selectableGroup
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.selection.toggleable
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.filled.KeyboardArrowRight
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.semantics.Role
import androidx.compose.ui.unit.dp
import androidx.lifecycle.Lifecycle
import androidx.lifecycle.compose.LocalLifecycleOwner
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import androidx.lifecycle.repeatOnLifecycle
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.ui.platform.LocalContext
import kotlinx.coroutines.launch
import org.yaqmc.android.mediasource.LxSourceEngine
import androidx.media3.common.util.UnstableApi
import org.yaqmc.android.R

@OptIn(androidx.compose.foundation.ExperimentalFoundationApi::class)
@UnstableApi
@Composable
internal fun Settings(model: NativeViewModel) {
    val lifecycle = LocalLifecycleOwner.current.lifecycle
    LaunchedEffect(model, lifecycle) {
        lifecycle.repeatOnLifecycle(Lifecycle.State.STARTED) { model.loadSettingsQuality() }
    }
    val preferences by model.preferences.collectAsStateWithLifecycle()
    val quality by model.quality.collectAsStateWithLifecycle()
    val qualityBusy by model.qualityBusy.collectAsStateWithLifecycle()
    var qualityDialog by rememberSaveable { mutableStateOf(false) }
    val scope = rememberCoroutineScope()
    val context = LocalContext.current
    var sourceList by remember { mutableStateOf(LxSourceEngine.scripts(context)) }
    var sourceStatus by remember { mutableStateOf(LxSourceEngine.currentName(context)) }
    var sourceBusy by remember { mutableStateOf(false) }
    var sourceDialog by remember { mutableStateOf(false) }
    var linkDialog by remember { mutableStateOf(false) }
    var linkText by remember { mutableStateOf("") }
    // 实时刷新引擎状态（取流是异步的，行内要能实时看到结果）
    LaunchedEffect(Unit) {
        while (true) {
            sourceStatus = LxSourceEngine.currentName(context) + " · " + LxSourceEngine.status()
            kotlinx.coroutines.delay(1000)
        }
    }
    fun refreshScripts() {
        sourceList = LxSourceEngine.scripts(context)
        sourceStatus = LxSourceEngine.currentName(context)
    }
    val picker = rememberLauncherForActivityResult(androidx.activity.result.contract.ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) {
            sourceBusy = true
            scope.launch {
                val bytes = runCatching {
                    context.contentResolver.openInputStream(uri)?.use { it.readBytes() } ?: error("无法读取文件")
                }.getOrNull()
                val err = if (bytes == null) "无法读取文件" else LxSourceEngine.import(context, bytes, uri.lastPathSegment?.substringAfterLast('/') ?: "")
                sourceStatus = err ?: LxSourceEngine.currentName(context) + " · " + LxSourceEngine.status()
                refreshScripts()
                sourceBusy = false
            }
        }
    }
    LazyColumn(Modifier.fillMaxSize().testTag("settings-list"), contentPadding = PaddingValues(vertical = 8.dp)) {
        item { SettingsSection(stringResource(R.string.native_settings_playback)) }
        item { NativeSettingRow(stringResource(R.string.native_default_quality), stringResource(NativePlayback.qualityLabel(quality)), "settings-quality", !qualityBusy) { qualityDialog = true } }
        item {
            ListItem(headlineContent = { Text(stringResource(R.string.native_allow_concurrent_playback)) },
                supportingContent = { Text(stringResource(R.string.native_allow_concurrent_playback_summary)) },
                trailingContent = { Switch(checked = preferences.allowConcurrentPlayback, onCheckedChange = null) },
                colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.background),
                modifier = Modifier.fillMaxWidth().testTag("settings-concurrent-playback")
                    .toggleable(preferences.allowConcurrentPlayback, role = Role.Switch, onValueChange = model::setAllowConcurrentPlayback))
        }
        item { NativeSettingRow(stringResource(R.string.native_lyric_settings), "歌词样式、字体与逐字歌词", "settings-lyrics") { model.navigate(NativeRoute("lyric-settings")) } }
        item {
            NativeSettingRow(
                title = "音源脚本",
                summary = if (sourceBusy) "处理中…" else "$sourceStatus · 共 ${sourceList.size} 个脚本",
                tag = "settings-lx-source",
            ) { sourceDialog = true }
        }
        item { SettingsSection(stringResource(R.string.native_settings_personalization)) }
        item { NativeSettingRow(stringResource(R.string.native_appearance), nativeThemeLabel(preferences.theme), "settings-appearance") { model.navigate(NativeRoute("appearance-settings")) } }
        item { SettingsSection(stringResource(R.string.native_settings_maintenance)) }
        item { NativeSettingRow(stringResource(R.string.native_plugins), "已安装插件与插件市场", "settings-plugins") { model.navigate(NativeRoute("plugins")) } }
        item { NativeSettingRow(stringResource(R.string.native_cache_breakdown), "歌曲、封面与歌词缓存占用", "settings-storage") { model.navigate(NativeRoute("storage-settings")) } }
        item { NativeSettingRow(stringResource(R.string.native_diag_title), "错误日志、诊断信息与反馈", "settings-diagnostics") { model.navigate(NativeRoute("diagnostics")) } }
        item { NativeSettingRow(stringResource(R.string.native_about_title), "版本信息与开源许可", "settings-about") { model.navigate(NativeRoute("about")) } }
    }
    if (linkDialog) NativeAlertDialog(
        onDismissRequest = { linkDialog = false },
        title = { Text("从链接导入脚本") },
        text = {
            Column {
                Text("填入 .js 直链（支持 gh-proxy 等加速地址）", style = MaterialTheme.typography.bodySmall)
                Spacer(Modifier.height(8.dp))
                OutlinedTextField(
                    value = linkText,
                    onValueChange = { linkText = it },
                    singleLine = true,
                    placeholder = { Text("https://…/latest.js") },
                    modifier = Modifier.fillMaxWidth(),
                )
            }
        },
        confirmButton = {
            TextButton(onClick = {
                val url = linkText.trim()
                if (url.isNotEmpty()) {
                    linkDialog = false
                    sourceBusy = true
                    scope.launch {
                        val err = LxSourceEngine.importUrl(context, url)
                        sourceStatus = if (err == null) LxSourceEngine.currentName(context) + " · " + LxSourceEngine.status() else err
                        refreshScripts()
                        sourceBusy = false
                    }
                }
            }) { Text("导入") }
        },
        dismissButton = { TextButton(onClick = { linkDialog = false }) { Text(stringResource(R.string.native_cancel)) } },
    )
    if (sourceDialog) NativeAlertDialog(
        onDismissRequest = { sourceDialog = false },
        title = { Text("选择音源脚本") },
        text = {
            Column(Modifier.heightIn(max = 360.dp).verticalScroll(rememberScrollState())) {
                if (sourceList.isEmpty()) {
                    Text("暂无脚本，请从链接或文件导入", Modifier.padding(vertical = 12.dp), style = MaterialTheme.typography.bodySmall)
                }
                Text(
                    "从链接导入…",
                    Modifier.fillMaxWidth().clickable {
                        sourceDialog = false
                        linkDialog = true
                    }.padding(vertical = 12.dp),
                    color = MaterialTheme.colorScheme.primary,
                )
                Text(
                    "从文件导入…",
                    Modifier.fillMaxWidth().clickable {
                        sourceDialog = false
                        picker.launch(arrayOf("*/*"))
                    }.padding(vertical = 12.dp),
                    color = MaterialTheme.colorScheme.primary,
                )
                sourceList.forEach { script ->
                    Text(
                        "${script.name} ${script.version}（长按删除）",
                        Modifier.fillMaxWidth().combinedClickable(
                            onClick = {
                                sourceDialog = false
                                sourceBusy = true
                                scope.launch {
                                    val ok = LxSourceEngine.load(context, script)
                                    sourceStatus = if (ok) LxSourceEngine.currentName(context) + " · " + LxSourceEngine.status()
                                    else LxSourceEngine.status()
                                    sourceBusy = false
                                }
                            },
                            onLongClick = {
                                LxSourceEngine.delete(context, script)
                                refreshScripts()
                                sourceStatus = "已删除 ${script.name}"
                                sourceDialog = false
                            },
                        ).padding(vertical = 12.dp),
                    )
                }
            }
        },
        confirmButton = { TextButton(onClick = { sourceDialog = false }) { Text(stringResource(R.string.native_cancel)) } },
    )
    if (qualityDialog) NativeAlertDialog(onDismissRequest = { qualityDialog = false }, title = { Text(stringResource(R.string.native_default_quality)) },
        text = { Column { QualityChoices(quality, null) { qualityDialog = false; model.changeQuality(it) } } },
        confirmButton = { TextButton(onClick = { qualityDialog = false }) { Text(stringResource(R.string.native_cancel)) } })
}

@Composable
private fun SettingsSection(title: String) {
    Text(title, Modifier.padding(start = 16.dp, end = 16.dp, top = 24.dp, bottom = 8.dp),
        style = MaterialTheme.typography.titleSmall, color = MaterialTheme.colorScheme.primary)
}

@Composable
internal fun NativeSettingRow(title: String, summary: String = "", tag: String = "", enabled: Boolean = true, click: () -> Unit) {
    ListItem(headlineContent = { Text(title) }, supportingContent = if (summary.isBlank()) null else ({ Text(summary) }),
        trailingContent = { Icon(Icons.AutoMirrored.Filled.KeyboardArrowRight, null) },
        colors = ListItemDefaults.colors(containerColor = MaterialTheme.colorScheme.background),
        modifier = Modifier.fillMaxWidth().testTag(tag).clickable(enabled = enabled, onClick = click))
}

@Composable
internal fun nativeThemeLabel(theme: String): String = stringResource(when (theme) {
    "light" -> R.string.native_light; "dark" -> R.string.native_dark; else -> R.string.native_system
})

@Composable
internal fun NativeChoiceDialog(title: String, current: String, choices: List<Pair<String, String>>, tag: String, close: () -> Unit, select: (String) -> Unit) {
    NativeAlertDialog(onDismissRequest = close, title = { Text(title) }, text = {
        Column(Modifier.selectableGroup()) {
            choices.forEach { (value, label) ->
                Row(Modifier.fillMaxWidth().heightIn(min = 56.dp).selectable(current == value, role = Role.RadioButton, onClick = { select(value); close() })
                    .testTag("$tag-$value"), verticalAlignment = Alignment.CenterVertically) {
                    RadioButton(selected = current == value, onClick = null)
                    Text(label, Modifier.padding(start = 12.dp))
                }
            }
        }
    }, confirmButton = { TextButton(onClick = close) { Text(stringResource(R.string.native_cancel)) } })
}

@UnstableApi
@Composable
internal fun StorageSettings(model: NativeViewModel) {
    val cache by model.cache.collectAsStateWithLifecycle()
    val busy by model.cacheBusy.collectAsStateWithLifecycle()
    val error by model.cacheError.collectAsStateWithLifecycle()
    var confirmClear by rememberSaveable { mutableStateOf(false) }
    LaunchedEffect(Unit) { model.cacheStats() }
    LazyColumn(Modifier.fillMaxSize().testTag("storage-settings"), contentPadding = PaddingValues(20.dp), verticalArrangement = Arrangement.spacedBy(16.dp)) {
        if (busy) item { LinearProgressIndicator(Modifier.fillMaxWidth()) }
        if (error) item { Text(stringResource(R.string.native_load_failed), color = MaterialTheme.colorScheme.error) }
        if (cache == null && !error) item { Text(stringResource(R.string.native_cache_loading)) }
        cache?.let { details ->
            item { Text(stringResource(R.string.native_cache_total, readableBytes(details.totalBytes)), style = MaterialTheme.typography.titleLarge) }
            item { Text(stringResource(R.string.native_cache_media, details.mediaEntries, readableBytes(details.mediaBytes))) }
            item { Text(stringResource(R.string.native_cache_artwork, details.artworkEntries, readableBytes(details.artworkBytes))) }
            item { Text(stringResource(R.string.native_cache_metadata, details.metadataEntries)) }
            item { Text(stringResource(R.string.native_cache_lyrics, details.lyricEntries)) }
            item { Text(stringResource(R.string.native_plugin_cache, details.componentEntries, readableBytes(details.componentBytes))) }
            item { Text(stringResource(R.string.native_cache_limits, readableBytes(details.mediaLimitBytes), readableBytes(details.artworkLimitBytes)), style = MaterialTheme.typography.bodySmall) }
        }
        item { FlowRow(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            OutlinedButton(onClick = { model.cacheStats() }, enabled = !busy) { Text(stringResource(R.string.native_refresh)) }
            TextButton(onClick = { confirmClear = true }, enabled = !busy) { Text(stringResource(R.string.native_clear_cache)) }
        } }
    }
    if (confirmClear) Confirm(stringResource(R.string.native_confirm_clear_cache), { confirmClear = false }) { model.cacheStats(clear = true) }
}
