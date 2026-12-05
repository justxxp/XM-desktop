package org.yaqmc.android.nativeui

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.aspectRatio
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.lazy.grid.rememberLazyGridState
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.ui.graphics.painter.Painter
import androidx.compose.ui.res.painterResource
import org.yaqmc.android.R
import androidx.compose.material3.FilterChip
import androidx.compose.material3.Icon
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableIntStateOf
import androidx.compose.runtime.mutableStateListOf
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Brush
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import coil3.compose.AsyncImage
import kotlinx.coroutines.launch
import org.json.JSONObject

/** 五个内置音源（可切换） */
private data class LxSource(val id: String, val name: String)

private val lxSources = listOf(
    LxSource("kw", "酷我"),
    LxSource("kg", "酷狗"),
    LxSource("tx", "QQ音乐"),
    LxSource("wy", "网易云"),
    LxSource("mg", "咪咕"),
)

/**
 * 页面级缓存（带有效期）。
 * 榜单/歌单每天才变，默认 1 小时内不重复请求；只有下拉刷新才强制拉取。
 */
private const val LX_CACHE_TTL_MS = 60L * 60L * 1000L // 1 小时

private class LxEntry(val at: Long, val payload: JSONObject, val items: MutableList<JSONObject>)

private object LxCache {
    val charts = mutableMapOf<String, LxEntry>()
    val squareTags = mutableMapOf<String, LxEntry>()
    val square = mutableMapOf<String, LxEntry>()

    fun fresh(entry: LxEntry?): Boolean =
        entry != null && System.currentTimeMillis() - entry.at < LX_CACHE_TTL_MS
}

private fun applyTags(value: JSONObject, sorts: MutableList<Pair<String, String>>, tags: MutableList<Pair<String, String>>) {
    sorts.clear()
    value.optJSONArray("sorts")?.objects()?.forEach { sorts += it.text("id") to it.text("name") }
    if (sorts.isEmpty()) sorts += "hot" to "最热"
    tags.clear()
    value.optJSONArray("hotTag")?.objects()?.forEach { tags += it.text("id") to it.text("name") }
    if (tags.isEmpty()) {
        value.optJSONArray("tags")?.objects()?.forEach { group ->
            group.optJSONArray("list")?.objects()?.take(10)?.forEach { tags += it.text("id") to it.text("name") }
        }
    }
}

@Composable
private fun columns(): Int = if (LocalConfiguration.current.screenWidthDp >= 720) 5 else 2

/** 统一的音源切换芯片行 */
@Composable
private fun SourceChips(selected: String, onSelect: (String) -> Unit) {
    LazyRow(contentPadding = PaddingValues(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
        items(lxSources.size) { index ->
            val source = lxSources[index]
            FilterChip(selected = selected == source.id, onClick = { onSelect(source.id) }, label = { Text(source.name) })
        }
    }
}

/**
 * 首页：桌面端风格歌单广场（5 源切换 + 分类标签 + 封面网格）
 */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun LxSonglistSquare(model: NativeViewModel) {
    var source by rememberSaveable { mutableStateOf("wy") }
    // 空串表示「还没从接口拿到该源的排序项」，此时不发列表请求
    var sort by rememberSaveable { mutableStateOf("") }
    var tag by rememberSaveable { mutableStateOf("") }
    var refreshTick by remember { mutableIntStateOf(0) }
    val sorts = remember(source) { mutableStateListOf<Pair<String, String>>() }
    val tags = remember(source) { mutableStateListOf<Pair<String, String>>() }
    var tagsReady by remember(source) { mutableStateOf(false) }
    // 选中项统一表示：sort:<id> / tag:（全部）/ tag:<id>
    val selectedKey = if (tag.isEmpty()) "sort:\$sort" else "tag:\$tag"
    val cacheKey = remember(source, sort, tag) { "$source|$sort|$tag" }
    val entry = remember(cacheKey) { LxCache.square[cacheKey] }
    val items = remember(cacheKey) { mutableStateListOf<JSONObject>().apply { entry?.items?.let { addAll(it) } } }
    var refreshing by remember(cacheKey) { mutableStateOf(false) }
    var error by remember(cacheKey) { mutableStateOf<String?>(null) }
    val gridState = rememberLazyGridState()

    fun adoptTags(value: JSONObject) {
        applyTags(value, sorts, tags)
        // 默认排序取该源的第一项（酷我/酷狗/咪咕/QQ 的 id 各不相同）
        if (sort.isBlank() || sorts.none { it.first == sort }) sort = sorts.firstOrNull()?.first ?: "hot"
        if (tag.isNotEmpty() && tags.none { it.first == tag }) tag = ""
        tagsReady = true
    }

    LaunchedEffect(source, refreshTick) {
        tagsReady = false
        val cached = LxCache.squareTags[source]
        if (cached != null) adoptTags(cached.payload)
        val force = refreshTick > 0
        if (!force && LxCache.fresh(cached)) return@LaunchedEffect
        runCatching {
            model.core.objectResult(
                "provider_extension",
                JSONObject().put("providerId", "lx").put("profileId", "default")
                    .put("action", "songlist_tags").put("params", JSONObject().put("source", source)),
                host = true,
            )
        }.onSuccess { value ->
            LxCache.squareTags[source] = LxEntry(System.currentTimeMillis(), value, mutableListOf())
            adoptTags(value)
        }
    }

    LaunchedEffect(cacheKey, refreshTick, tagsReady) {
        if (!tagsReady || sort.isBlank()) return@LaunchedEffect
        val cached = LxCache.square[cacheKey]
        val force = refreshTick > 0
        if (!force && LxCache.fresh(cached) && cached != null) {
            items.clear(); items.addAll(cached.items)
            error = null
            return@LaunchedEffect
        }
        refreshing = true
        runCatching {
            model.core.objectResult(
                "provider_extension",
                JSONObject().put("providerId", "lx").put("profileId", "default")
                    .put("action", "songlist_list")
                    .put("params", JSONObject().put("source", source).put("sort", sort).put("tag", tag).put("page", 1)),
                host = true,
            )
        }.onSuccess { value ->
            val fresh = value.optJSONArray("items")?.objects()?.toMutableList() ?: mutableListOf()
            if (fresh.isNotEmpty()) {
                LxCache.square[cacheKey] = LxEntry(System.currentTimeMillis(), value, fresh)
                items.clear(); items.addAll(fresh)
                error = null
            }
        }.onFailure {
            error = if (items.isEmpty()) (it.message ?: "加载失败") else "刷新失败，显示上次数据"
        }
        refreshing = false
    }

    Column(Modifier.fillMaxSize()) {
        Spacer(Modifier.height(4.dp))
        SourceChips(source) { picked ->
            if (picked != source) {
                source = picked
                // 换源后清空，等新源排序项回来再请求
                sort = ""
                tag = ""
                error = null
            }
        }
        Spacer(Modifier.height(6.dp))
        // 单行单选：排序项 + 全部 + 标签，同一时刻只有一个高亮
        LazyRow(contentPadding = PaddingValues(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            items(sorts.size) { index ->
                val (id, name) = sorts[index]
                FilterChip(
                    selected = selectedKey == "sort:\$id",
                    onClick = { sort = id; tag = "" },
                    label = { Text(name) },
                )
            }
            item {
                FilterChip(
                    selected = selectedKey == "tag:",
                    onClick = { tag = ""; sort = sorts.firstOrNull()?.first ?: sort },
                    label = { Text("全部") },
                )
            }
            items(tags.size) { index ->
                val (id, name) = tags[index]
                FilterChip(
                    selected = selectedKey == "tag:\$id",
                    onClick = { tag = id },
                    label = { Text(name) },
                )
            }
        }
        Spacer(Modifier.height(8.dp))
        Box(Modifier.fillMaxSize()) {
            androidx.compose.material3.pulltorefresh.PullToRefreshBox(
                isRefreshing = refreshing,
                onRefresh = { refreshTick += 1 },
                modifier = Modifier.fillMaxSize(),
            ) {
                LazyVerticalGrid(
                    state = gridState,
                    columns = GridCells.Fixed(columns()),
                    contentPadding = PaddingValues(horizontal = 20.dp, vertical = 8.dp),
                    horizontalArrangement = Arrangement.spacedBy(14.dp),
                    verticalArrangement = Arrangement.spacedBy(18.dp),
                ) {
                    items(items.size) { index ->
                        val item = items[index]
                        PlaylistCard(
                            title = item.text("name"),
                            subtitle = item.text("author"),
                            cover = item.text("img"),
                            badge = item.text("playCount"),
                            onClick = { model.navigate(NativeRoute("playlist", id = item.text("id"))) },
                        )
                    }
                }
            }
            if (items.isEmpty() && !refreshing) {
                Text(
                    if (!tagsReady) "加载中…" else (error ?: "暂无内容"),
                    Modifier.align(Alignment.Center),
                    color = if (error != null && tagsReady) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
            if (error != null && items.isNotEmpty()) {
                Text(error!!, Modifier.align(Alignment.BottomCenter).padding(12.dp),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** 排行：参考网易云排行榜样式（封面 + 前三首），5 源可切换 */
@OptIn(androidx.compose.material3.ExperimentalMaterial3Api::class)
@Composable
internal fun LxCharts(model: NativeViewModel) {
    var source by rememberSaveable { mutableStateOf("wy") }
    var refreshTick by remember { mutableIntStateOf(0) }
    val entry = remember(source) { LxCache.charts[source] }
    val boards = remember(source) { mutableStateListOf<JSONObject>().apply { entry?.items?.let { addAll(it) } } }
    var refreshing by remember(source) { mutableStateOf(false) }
    var error by remember(source) { mutableStateOf<String?>(null) }
    val listState = rememberLazyListState()

    LaunchedEffect(source, refreshTick) {
        val cached = LxCache.charts[source]
        val force = refreshTick > 0
        if (!force && LxCache.fresh(cached) && cached != null) {
            boards.clear(); boards.addAll(cached.items)
            error = null
            return@LaunchedEffect
        }
        refreshing = true
        runCatching {
            model.core.objectResult(
                "provider_extension",
                JSONObject().put("providerId", "lx").put("profileId", "default")
                    .put("action", "leaderboards").put("params", JSONObject().put("source", source)),
                host = true,
            )
        }.onSuccess { value ->
            val fresh = value.optJSONArray("items")?.objects()?.toMutableList() ?: mutableListOf()
            if (fresh.isNotEmpty()) {
                LxCache.charts[source] = LxEntry(System.currentTimeMillis(), value, fresh)
                boards.clear(); boards.addAll(fresh)
                error = null
            }
        }.onFailure {
            error = if (boards.isEmpty()) (it.message ?: "加载失败") else "刷新失败，显示上次数据"
        }
        refreshing = false
    }

    Column(Modifier.fillMaxSize()) {
        Spacer(Modifier.height(4.dp))
        SourceChips(source) { picked -> if (picked != source) source = picked }
        Spacer(Modifier.height(10.dp))
        Box(Modifier.fillMaxSize()) {
            androidx.compose.material3.pulltorefresh.PullToRefreshBox(
                isRefreshing = refreshing,
                onRefresh = { refreshTick += 1 },
                modifier = Modifier.fillMaxSize(),
            ) {
                LazyColumn(
                    state = listState,
                    contentPadding = PaddingValues(horizontal = 16.dp, vertical = 6.dp),
                    verticalArrangement = Arrangement.spacedBy(14.dp),
                ) {
                    items(boards.size) { index ->
                        val board = boards[index]
                        ChartBoardCard(
                            title = board.text("name"),
                            platform = board.text("platform"),
                            cover = board.text("pic"),
                            top = board.optJSONArray("top")?.objects().orEmpty(),
                            onClick = { model.navigate(NativeRoute("playlist", id = board.text("id"))) },
                        )
                    }
                }
            }
            if (boards.isEmpty() && !refreshing) {
                Text(error ?: "暂无内容", Modifier.align(Alignment.Center),
                    color = if (error != null) MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.onSurfaceVariant)
            }
            if (error != null && boards.isNotEmpty()) {
                Text(error!!, Modifier.align(Alignment.BottomCenter).padding(12.dp),
                    style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** 排行榜卡片：标题 + 封面 + 前三首（对齐网易云样式） */
@Composable
private fun ChartBoardCard(title: String, platform: String, cover: String, top: List<JSONObject>, onClick: () -> Unit) {
    val scheme = MaterialTheme.colorScheme
    Column(
        Modifier.fillMaxWidth()
            .clip(RoundedCornerShape(18.dp))
            .background(scheme.surfaceVariant.copy(alpha = 0.34f))
            .clickable(onClick = onClick)
            .padding(horizontal = 16.dp, vertical = 14.dp),
    ) {
        Row(Modifier.fillMaxWidth(), verticalAlignment = Alignment.CenterVertically) {
            Text(title, style = MaterialTheme.typography.titleLarge, fontWeight = FontWeight.Bold)
            Spacer(Modifier.weight(1f))
            Text(platform, style = MaterialTheme.typography.labelMedium, color = scheme.onSurfaceVariant)
        }
        Spacer(Modifier.height(10.dp))
        Row {
            Box(Modifier.size(76.dp).clip(RoundedCornerShape(12.dp)).background(scheme.surface.copy(alpha = 0.5f))) {
                if (cover.isNotBlank()) {
                    AsyncImage(cover, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
                } else {
                    Box(
                        Modifier.fillMaxSize().background(
                            Brush.linearGradient(listOf(Color(0xFF5B6BD6), Color(0xFF9B5BD6))),
                        ),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(title.take(1), color = Color.White, style = MaterialTheme.typography.headlineSmall, fontWeight = FontWeight.Bold)
                    }
                }
            }
            Spacer(Modifier.width(14.dp))
            Column(Modifier.weight(1f), verticalArrangement = Arrangement.spacedBy(6.dp)) {
                if (top.isEmpty()) {
                    Text("暂无数据", style = MaterialTheme.typography.bodySmall, color = scheme.onSurfaceVariant)
                }
                top.forEachIndexed { i, song ->
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Text((i + 1).toString(), Modifier.width(18.dp),
                            style = MaterialTheme.typography.bodyMedium, color = scheme.onSurfaceVariant)
                        Text(
                            buildString {
                                append(song.text("name"))
                                val artist = song.text("artist")
                                if (artist.isNotBlank()) append(" - ").append(artist)
                            },
                            maxLines = 1, overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.bodyMedium,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
    }
}

/** 媒体库：列表行样式（对齐桌面版：暗色小图标块 + 标题/副标题） */
@Composable
internal fun LxLibrary(model: NativeViewModel) {
    data class LibRow(val title: String, val subtitle: String, val icon: Painter, val action: () -> Unit)
    val rows = listOf(
        LibRow("收藏歌曲", "我喜欢的音乐", painterResource(R.drawable.ic_favorite_line)) { model.navigate(NativeRoute("favorites")) },
        LibRow("我的歌单", "新建与收藏的歌单", painterResource(R.drawable.ic_playlist_add_line)) { model.notify(R.string.native_lx_coming_soon) },
        LibRow("最近播放", "最近听过的歌曲", painterResource(R.drawable.ic_history_line)) { model.navigate(NativeRoute("recent")) },
        LibRow("下载", "离线歌曲管理", painterResource(R.drawable.ic_download_line)) { model.notify(R.string.native_lx_coming_soon) },
    )
    val scheme = MaterialTheme.colorScheme
    Column(
        Modifier.fillMaxSize().verticalScroll(rememberScrollState())
            .padding(horizontal = 20.dp, vertical = 8.dp),
        verticalArrangement = Arrangement.spacedBy(12.dp),
    ) {
        rows.forEach { row ->
            Row(
                Modifier.fillMaxWidth()
                    .clip(RoundedCornerShape(18.dp))
                    .background(scheme.surfaceVariant.copy(alpha = 0.38f))
                    .clickable(onClick = row.action)
                    .padding(horizontal = 14.dp, vertical = 16.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Box(
                    Modifier.size(46.dp).clip(RoundedCornerShape(12.dp))
                        .background(scheme.secondary.copy(alpha = 0.22f)),
                    contentAlignment = Alignment.Center,
                ) {
                    Icon(row.icon, null, Modifier.size(24.dp), tint = scheme.secondary)
                }
                Spacer(Modifier.width(14.dp))
                Column {
                    Text(row.title, style = MaterialTheme.typography.titleMedium, fontWeight = FontWeight.SemiBold)
                    Spacer(Modifier.height(2.dp))
                    Text(row.subtitle, style = MaterialTheme.typography.bodySmall, color = scheme.onSurfaceVariant)
                }
            }
        }
        Spacer(Modifier.height(8.dp))
    }
}

@Composable
private fun PlaylistCard(title: String, subtitle: String, cover: String, badge: String, onClick: () -> Unit) {
    Column(Modifier.clickable(onClick = onClick)) {
        Box(Modifier.fillMaxWidth().aspectRatio(1f).clip(RoundedCornerShape(14.dp)).background(MaterialTheme.colorScheme.surfaceVariant)) {
            if (cover.isNotBlank()) AsyncImage(cover, null, Modifier.fillMaxSize(), contentScale = ContentScale.Crop)
            if (badge.isNotBlank()) {
                Text(
                    "▶ $badge",
                    Modifier.align(Alignment.TopEnd).padding(8.dp)
                        .clip(RoundedCornerShape(10.dp)).background(Color.Black.copy(alpha = 0.45f))
                        .padding(horizontal = 8.dp, vertical = 3.dp),
                    color = Color.White,
                    style = MaterialTheme.typography.labelSmall,
                )
            }
        }
        Spacer(Modifier.height(8.dp))
        Text(title, maxLines = 2, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
        if (subtitle.isNotBlank()) {
            Text(subtitle, maxLines = 1, overflow = TextOverflow.Ellipsis, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
        }
    }
}

