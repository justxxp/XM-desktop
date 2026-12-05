package com.lxmusic.mobile.nativeui

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.res.stringResource
import androidx.compose.ui.unit.dp
import androidx.lifecycle.compose.collectAsStateWithLifecycle
import com.lxmusic.mobile.R
import com.lxmusic.mobile.mediasource.DownloadCenter

/** 下载列表：进行中的任务 + 已完成的文件 */
@Composable
internal fun NativeDownloads(model: NativeViewModel) {
    val tasks by model.downloads.collectAsStateWithLifecycle()
    Column(Modifier.fillMaxWidth()) {
        if (tasks.isEmpty()) {
            Text(stringResource(R.string.native_downloads_empty),
                Modifier.padding(24.dp), style = MaterialTheme.typography.bodyMedium,
                color = MaterialTheme.colorScheme.onBackground.copy(alpha = 0.6f))
            return
        }
        LazyColumn(Modifier.fillMaxWidth(), contentPadding = androidx.compose.foundation.layout.PaddingValues(vertical = 8.dp)) {
            items(tasks.size) { index ->
                val task = tasks[index]
                Column(Modifier.fillMaxWidth().padding(horizontal = 20.dp, vertical = 10.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(Modifier.weight(1f)) {
                            Text(task.title, style = MaterialTheme.typography.titleSmall, maxLines = 1)
                            Text(
                                listOf(task.artist, task.quality.takeIf { it.isNotBlank() }, task.platform.takeIf { it.isNotBlank() })
                                    .filterNot { it.isNullOrBlank() }.joinToString(" · "),
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onBackground.copy(alpha = 0.6f),
                                maxLines = 1,
                            )
                        }
                        TextButton(onClick = { DownloadCenter.remove(task.id) }) { Text("删除") }
                    }
                    when (task.state) {
                        DownloadCenter.State.Running, DownloadCenter.State.Waiting -> {
                            LinearProgressIndicator(
                                progress = { task.progress },
                                modifier = Modifier.fillMaxWidth().padding(top = 6.dp),
                            )
                            Text(
                                if (task.totalBytes > 0) {
                                    "${formatSize(task.downloadedBytes)} / ${formatSize(task.totalBytes)}"
                                } else formatSize(task.downloadedBytes),
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onBackground.copy(alpha = 0.55f),
                            )
                        }
                        DownloadCenter.State.Done -> {
                            Text("已保存：${task.savedPath.orEmpty()}", style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.primary, maxLines = 2)
                        }
                        DownloadCenter.State.Failed -> {
                            Text("失败：${task.error.orEmpty()}", style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.error, maxLines = 2)
                        }
                    }
                }
            }
        }
    }
}

private fun formatSize(bytes: Long): String = when {
    bytes <= 0 -> "0 B"
    bytes < 1024 -> "$bytes B"
    bytes < 1024 * 1024 -> String.format("%.1f KB", bytes / 1024.0)
    else -> String.format("%.1f MB", bytes / 1024.0 / 1024.0)
}
