package com.vplib.ui.sync

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.mutableStateMapOf
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import uniffi.vplib.SyncConflictDto
import java.text.SimpleDateFormat
import java.util.Date
import java.util.Locale

/** Which side's value the user keeps for a conflicting field. */
enum class ConflictChoice {
    LOCAL,
    REMOTE,
}

/** One adjudicated conflict emitted when the user presses "应用裁决". */
data class ConflictDecision(
    val conflict: SyncConflictDto,
    val choice: ConflictChoice,
)

private fun formatConflictTime(epochMillis: Long): String {
    if (epochMillis <= 0L) return "未知时间"
    return SimpleDateFormat("MM-dd HH:mm", Locale.getDefault()).format(Date(epochMillis))
}

/**
 * Conflict resolution dialog for divergent reading-progress fields emitted by
 * the merge engine (`AskUser` policy). The user picks local or remote per
 * conflict; "稍后处理" dismisses without discarding the provisional merge.
 */
@Composable
fun ConflictResolveDialog(
    conflicts: List<SyncConflictDto>,
    onApply: (List<ConflictDecision>) -> Unit,
    onLater: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val selections = remember(conflicts) {
        mutableStateMapOf<Int, ConflictChoice>()
    }

    Box(modifier = modifier.fillMaxSize()) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .background(Color.Black.copy(alpha = 0.42f))
                .clickable(onClick = onLater)
                .testTag("conflict_dialog_scrim"),
        )
        Surface(
            modifier = Modifier
                .align(Alignment.Center)
                .padding(16.dp)
                .widthIn(max = 460.dp)
                .fillMaxWidth()
                .testTag("conflict_resolve_dialog"),
            shape = RoundedCornerShape(20.dp),
            tonalElevation = 8.dp,
            shadowElevation = 12.dp,
        ) {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "阅读进度冲突",
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = "请为每本书选择保留本机或对端的阅读位置",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    TextButton(
                        onClick = onLater,
                        modifier = Modifier.testTag("conflict_close_button"),
                    ) {
                        Text("稍后")
                    }
                }

                if (conflicts.isNotEmpty()) {
                    Row(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        OutlinedButton(
                            onClick = {
                                conflicts.indices.forEach { selections[it] = ConflictChoice.LOCAL }
                            },
                            modifier = Modifier.testTag("conflict_all_local"),
                        ) {
                            Text("全部保留本机")
                        }
                        OutlinedButton(
                            onClick = {
                                conflicts.indices.forEach { selections[it] = ConflictChoice.REMOTE }
                            },
                            modifier = Modifier.testTag("conflict_all_remote"),
                        ) {
                            Text("全部采用远端")
                        }
                    }
                }

                if (conflicts.isEmpty()) {
                    Text(
                        text = "没有待裁决的冲突",
                        style = MaterialTheme.typography.bodyMedium,
                        modifier = Modifier.testTag("conflict_empty"),
                    )
                } else {
                    conflicts.forEachIndexed { index, conflict ->
                        val selected = selections[index]
                        Surface(
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("conflict_item_$index"),
                            shape = RoundedCornerShape(12.dp),
                            color = MaterialTheme.colorScheme.surfaceVariant,
                        ) {
                            Column(
                                modifier = Modifier.padding(12.dp),
                                verticalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Text(
                                    text = "${conflict.bookTitle} · ${conflict.fieldName}",
                                    style = MaterialTheme.typography.titleSmall,
                                    fontWeight = FontWeight.SemiBold,
                                    modifier = Modifier.testTag("conflict_title_$index"),
                                )

                                // Local option
                                val localSelected = selected == ConflictChoice.LOCAL
                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable { selections[index] = ConflictChoice.LOCAL }
                                        .testTag("conflict_local_$index"),
                                    shape = RoundedCornerShape(10.dp),
                                    color = if (localSelected) {
                                        MaterialTheme.colorScheme.primaryContainer
                                    } else {
                                        MaterialTheme.colorScheme.surface
                                    },
                                    border = BorderStroke(
                                        width = if (localSelected) 2.dp else 1.dp,
                                        color = if (localSelected) {
                                            MaterialTheme.colorScheme.primary
                                        } else {
                                            MaterialTheme.colorScheme.outlineVariant
                                        },
                                    ),
                                ) {
                                    Column(modifier = Modifier.padding(10.dp)) {
                                        Row(verticalAlignment = Alignment.CenterVertically) {
                                            Text(
                                                text = "本机 · ${conflict.localDevice}",
                                                style = MaterialTheme.typography.labelMedium,
                                                fontWeight = FontWeight.Medium,
                                                modifier = Modifier.weight(1f),
                                            )
                                            Text(
                                                text = formatConflictTime(conflict.localUpdatedAt),
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                        Text(
                                            text = conflict.localValue,
                                            style = MaterialTheme.typography.bodySmall,
                                            modifier = Modifier.testTag(
                                                "conflict_local_value_$index",
                                            ),
                                        )
                                        if (localSelected) {
                                            Text(
                                                text = "✓ 已选择本机",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.primary,
                                                modifier = Modifier.testTag(
                                                    "conflict_local_selected_$index",
                                                ),
                                            )
                                        }
                                    }
                                }

                                // Remote option
                                val remoteSelected = selected == ConflictChoice.REMOTE
                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable { selections[index] = ConflictChoice.REMOTE }
                                        .testTag("conflict_remote_$index"),
                                    shape = RoundedCornerShape(10.dp),
                                    color = if (remoteSelected) {
                                        MaterialTheme.colorScheme.primaryContainer
                                    } else {
                                        MaterialTheme.colorScheme.surface
                                    },
                                    border = BorderStroke(
                                        width = if (remoteSelected) 2.dp else 1.dp,
                                        color = if (remoteSelected) {
                                            MaterialTheme.colorScheme.primary
                                        } else {
                                            MaterialTheme.colorScheme.outlineVariant
                                        },
                                    ),
                                ) {
                                    Column(modifier = Modifier.padding(10.dp)) {
                                        Row(verticalAlignment = Alignment.CenterVertically) {
                                            Text(
                                                text = "远端 · ${conflict.remoteDevice}",
                                                style = MaterialTheme.typography.labelMedium,
                                                fontWeight = FontWeight.Medium,
                                                modifier = Modifier.weight(1f),
                                            )
                                            Text(
                                                text = formatConflictTime(conflict.remoteUpdatedAt),
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            )
                                        }
                                        Text(
                                            text = conflict.remoteValue,
                                            style = MaterialTheme.typography.bodySmall,
                                            modifier = Modifier.testTag(
                                                "conflict_remote_value_$index",
                                            ),
                                        )
                                        if (remoteSelected) {
                                            Text(
                                                text = "✓ 已选择远端",
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.primary,
                                                modifier = Modifier.testTag(
                                                    "conflict_remote_selected_$index",
                                                ),
                                            )
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    OutlinedButton(
                        onClick = onLater,
                        modifier = Modifier
                            .weight(1f)
                            .testTag("conflict_later_button"),
                    ) {
                        Text("稍后处理")
                    }
                    Button(
                        onClick = {
                            val decisions = conflicts.mapIndexed { index, conflict ->
                                ConflictDecision(conflict, selections.getValue(index))
                            }
                            onApply(decisions)
                        },
                        enabled = conflicts.isNotEmpty() && selections.size == conflicts.size,
                        modifier = Modifier
                            .weight(1f)
                            .testTag("conflict_apply_button"),
                    ) {
                        Text("应用裁决")
                    }
                }
            }
        }
    }
}
