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
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.grid.GridCells
import androidx.compose.foundation.lazy.grid.LazyVerticalGrid
import androidx.compose.foundation.shape.RoundedCornerShape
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
@Composable
internal fun LxSonglistSquare(model: NativeViewModel) {
    var source by remember { mutableStateOf("wy") }
    var sort by remember { mutableStateOf("hot") }
    var tag by remember { mutableStateOf("") }
    val sorts = remember { mutableStateListOf<Pair<String, String>>() }
    val tags = remember { mutableStateListOf<Pair<String, String>>() }
    val items = remember { mutableStateListOf<JSONObject>() }
    var loading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    fun loadTags() {
        scope.launch {
            runCatching {
                model.core.objectResult(
                    "provider_extension",
                    JSONObject().put("providerId", "lx").put("profileId", "default")
                        .put("action", "songlist_tags").put("params", JSONObject().put("source", source)),
                    host = true,
                )
            }.onSuccess { value ->
                sorts.clear()
                value.optJSONArray("sorts")?.objects()?.forEach { sorts += it.text("id") to it.text("name") }
                if (sorts.isEmpty()) sorts += "hot" to "最热"
                tag = ""
                tags.clear()
                value.optJSONArray("hotTag")?.objects()?.forEach { tags += it.text("id") to it.text("name") }
                if (tags.isEmpty()) {
                    value.optJSONArray("tags")?.objects()?.forEach { group ->
                        group.optJSONArray("list")?.objects()?.take(10)?.forEach { tags += it.text("id") to it.text("name") }
                    }
                }
                sort = sorts.first().first
            }
        }
    }

    fun loadPage(reset: Boolean) {
        scope.launch {
            loading = true
            error = null
            runCatching {
                model.core.objectResult(
                    "provider_extension",
                    JSONObject().put("providerId", "lx").put("profileId", "default")
                        .put("action", "songlist_list")
                        .put("params", JSONObject().put("source", source).put("sort", sort).put("tag", tag).put("page", 1)),
                    host = true,
                )
            }.onSuccess { value ->
                if (reset) items.clear()
                value.optJSONArray("items")?.objects()?.forEach { item -> if (items.none { it.text("id") == item.text("id") }) items += item }
            }.onFailure { error = it.message ?: "加载失败" }
            loading = false
        }
    }

    LaunchedEffect(source) { loadTags() }
    LaunchedEffect(source, sort, tag) { loadPage(reset = true) }

    Column(Modifier.fillMaxSize()) {
        Spacer(Modifier.height(4.dp))
        SourceChips(source) { picked -> if (picked != source) source = picked }
        Spacer(Modifier.height(6.dp))
        LazyRow(contentPadding = PaddingValues(horizontal = 20.dp), horizontalArrangement = Arrangement.spacedBy(8.dp)) {
            items(sorts.size) { index ->
                val (id, name) = sorts[index]
                FilterChip(selected = sort == id, onClick = { sort = id }, label = { Text(name) })
            }
            item {
                FilterChip(selected = tag.isEmpty(), onClick = { tag = "" }, label = { Text("全部") })
            }
            items(tags.size) { index ->
                val (id, name) = tags[index]
                FilterChip(selected = tag == id, onClick = { tag = if (tag == id) "" else id }, label = { Text(name) })
            }
        }
        Spacer(Modifier.height(8.dp))
        Box(Modifier.fillMaxSize()) {
            LazyVerticalGrid(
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
            if (loading && items.isEmpty()) Text("加载中…", Modifier.align(Alignment.Center), color = MaterialTheme.colorScheme.onSurfaceVariant)
            error?.let { Text(it, Modifier.align(Alignment.Center), color = MaterialTheme.colorScheme.error) }
            if (!loading && items.isEmpty() && error == null) {
                Text("暂无内容", Modifier.align(Alignment.Center), color = MaterialTheme.colorScheme.onSurfaceVariant)
            }
        }
    }
}

/** 发现：桌面端风格排行榜（5 源切换 + 渐变色块卡片） */
@Composable
internal fun LxCharts(model: NativeViewModel) {
    var source by remember { mutableStateOf("wy") }
    val boards = remember { mutableStateListOf<JSONObject>() }
    var loading by remember { mutableStateOf(true) }
    var error by remember { mutableStateOf<String?>(null) }
    val scope = rememberCoroutineScope()

    LaunchedEffect(source) {
        scope.launch {
            loading = true
            error = null
            runCatching {
                model.core.objectResult(
                    "provider_extension",
                    JSONObject().put("providerId", "lx").put("profileId", "default")
                        .put("action", "leaderboards").put("params", JSONObject().put("source", source)),
                    host = true,
                )
            }.onSuccess { value ->
                boards.clear()
                value.optJSONArray("items")?.objects()?.forEach { boards += it }
            }.onFailure { error = it.message ?: "加载失败" }
            loading = false
        }
    }

    Column(Modifier.fillMaxSize()) {
        Spacer(Modifier.height(4.dp))
        SourceChips(source) { picked -> if (picked != source) source = picked }
        Spacer(Modifier.height(10.dp))
        Box(Modifier.fillMaxSize()) {
            LazyVerticalGrid(
                columns = GridCells.Fixed(columns()),
                contentPadding = PaddingValues(horizontal = 20.dp, vertical = 8.dp),
                horizontalArrangement = Arrangement.spacedBy(14.dp),
                verticalArrangement = Arrangement.spacedBy(18.dp),
            ) {
                items(boards.size) { index ->
                    val board = boards[index]
                    ChartCard(
                        title = board.text("name"),
                        platform = board.text("platform"),
                        accent = index,
                        onClick = { model.navigate(NativeRoute("playlist", id = board.text("id"))) },
                    )
                }
            }
            if (loading && boards.isEmpty()) Text("加载中…", Modifier.align(Alignment.Center), color = MaterialTheme.colorScheme.onSurfaceVariant)
            error?.let { Text(it, Modifier.align(Alignment.Center), color = MaterialTheme.colorScheme.error) }
        }
    }
}

/** 媒体库：四个大色块入口 */
@Composable
internal fun LxLibrary(model: NativeViewModel) {
    data class LibraryCard(val title: String, val icon: Painter, val color: Color, val action: () -> Unit)
    val cards = listOf(
        LibraryCard("我喜欢的音乐", painterResource(R.drawable.ic_favorite_line), Color(0xFFE83469)) { model.navigate(NativeRoute("favorites")) },
        LibraryCard("新建歌单", painterResource(R.drawable.ic_playlist_add_line), Color(0xFF3B7BE8)) { model.notify(R.string.native_lx_coming_soon) },
        LibraryCard("下载", painterResource(R.drawable.ic_download_line), Color(0xFF1F9E6E)) { model.notify(R.string.native_lx_coming_soon) },
        LibraryCard("最近播放", painterResource(R.drawable.ic_history_line), Color(0xFF8E5BE8)) { model.navigate(NativeRoute("recent")) },
    )
    LazyVerticalGrid(
        columns = GridCells.Fixed(if (columns() >= 5) 2 else 2),
        contentPadding = PaddingValues(20.dp),
        horizontalArrangement = Arrangement.spacedBy(16.dp),
        verticalArrangement = Arrangement.spacedBy(16.dp),
        modifier = Modifier.fillMaxSize(),
    ) {
        items(cards.size) { index ->
            val card = cards[index]
            Box(
                Modifier.fillMaxWidth().aspectRatio(2.1f).clip(RoundedCornerShape(20.dp))
                    .background(Brush.linearGradient(listOf(card.color, card.color.copy(alpha = 0.72f))))
                    .clickable(onClick = card.action),
            ) {
                Icon(card.icon, null, Modifier.align(Alignment.TopStart).padding(20.dp).size(34.dp), tint = Color.White)
                Text(
                    card.title,
                    Modifier.align(Alignment.BottomStart).padding(20.dp),
                    color = Color.White,
                    style = MaterialTheme.typography.titleLarge,
                    fontWeight = FontWeight.Bold,
                )
            }
        }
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

private val chartPalette = listOf(
    Color(0xFF7C5CE0), Color(0xFF35C072), Color(0xFF3BB6E8), Color(0xFFF2637F), Color(0xFF8C93AE),
    Color(0xFF5FBF6E), Color(0xFFE4635F), Color(0xFFF0708F), Color(0xFF5486E8), Color(0xFF3FBF6A),
)

@Composable
private fun ChartCard(title: String, platform: String, accent: Int, onClick: () -> Unit) {
    val color = chartPalette[accent % chartPalette.size]
    Column(Modifier.clickable(onClick = onClick)) {
        Box(
            Modifier.fillMaxWidth().aspectRatio(1.18f).clip(RoundedCornerShape(14.dp))
                .background(Brush.linearGradient(listOf(color, color.copy(alpha = 0.78f)))),
        ) {
            Text(
                title,
                Modifier.align(Alignment.Center).padding(12.dp),
                color = Color.White,
                style = MaterialTheme.typography.headlineSmall,
                fontWeight = FontWeight.Bold,
                maxLines = 2,
                overflow = TextOverflow.Ellipsis,
            )
        }
        Spacer(Modifier.height(8.dp))
        Text(title, maxLines = 1, overflow = TextOverflow.Ellipsis, style = MaterialTheme.typography.bodyMedium)
        Text(platform, color = MaterialTheme.colorScheme.onSurfaceVariant, style = MaterialTheme.typography.bodySmall)
    }
}
