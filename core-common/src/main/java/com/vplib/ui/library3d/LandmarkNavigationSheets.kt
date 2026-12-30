package com.vplib.ui.library3d

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import kotlin.math.roundToInt

/**
 * Quick navigation sheet opened by tapping the central "常用书架" ring in L1.
 * Shows pinned books with their reading status/ribbon so a reader can jump
 * straight back to their pinned shelf.
 */
@Composable
fun PinnedShelfSheet(
    books: List<LibraryBook>,
    onDismiss: () -> Unit,
    onBookSelected: (LibraryBook) -> Unit,
    onStartReading: ((LibraryBook) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val pinned = books.filter { it.isPinned }.sortedBy { it.title.lowercase() }
    LandmarkListSheet(
        title = "常用书架",
        summary = "置顶 ${pinned.size} 本",
        emptyText = "暂无置顶图书",
        books = pinned,
        onDismiss = onDismiss,
        onBookSelected = onBookSelected,
        onStartReading = onStartReading,
        modifier = modifier.testTag("pinned_shelf_sheet"),
    )
}

/**
 * Quick navigation sheet opened by tapping the right-side "阅读区" in L1.
 * Lists books currently being read (or started), most progressed first.
 */
@Composable
fun ReadingAreaSheet(
    books: List<LibraryBook>,
    onDismiss: () -> Unit,
    onBookSelected: (LibraryBook) -> Unit,
    onStartReading: ((LibraryBook) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    val reading = books
        .filter { it.status == ReaderBookStatus.READING || it.progress > 0.0 }
        .sortedByDescending { it.progress }
    LandmarkListSheet(
        title = "阅读区",
        summary = "在读 ${reading.size} 本",
        emptyText = "暂无在读图书",
        books = reading,
        onDismiss = onDismiss,
        onBookSelected = onBookSelected,
        onStartReading = onStartReading,
        modifier = modifier.testTag("reading_area_sheet"),
    )
}

@Composable
private fun LandmarkListSheet(
    title: String,
    summary: String,
    emptyText: String,
    books: List<LibraryBook>,
    onDismiss: () -> Unit,
    onBookSelected: (LibraryBook) -> Unit,
    onStartReading: ((LibraryBook) -> Unit)?,
    modifier: Modifier = Modifier,
) {
        Box(
            modifier = Modifier
                .fillMaxSize()
                .padding(top = 48.dp),
            contentAlignment = Alignment.BottomCenter,
        ) {
            Surface(
                modifier = modifier
                    .fillMaxWidth()
                    .heightIn(max = 560.dp),
                shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
                tonalElevation = 10.dp,
                shadowElevation = 12.dp,
            ) {
                Column(modifier = Modifier.padding(18.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = title,
                                style = MaterialTheme.typography.titleLarge,
                                fontWeight = FontWeight.SemiBold,
                            )
                            Text(
                                text = summary,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                        TextButton(
                            onClick = onDismiss,
                            modifier = Modifier.testTag("landmark_sheet_close"),
                        ) {
                            Text("关闭")
                        }
                    }
                    Spacer(Modifier.height(8.dp))
                    HorizontalDivider()
                    Spacer(Modifier.height(8.dp))
                    if (books.isEmpty()) {
                        Text(
                            text = emptyText,
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.padding(vertical = 12.dp),
                        )
                    } else {
                        LazyColumn(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(max = 380.dp),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            items(books, key = { it.id.toString() }) { book ->
                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clip(RoundedCornerShape(11.dp))
                                        .clickable { onBookSelected(book) },
                                    shape = RoundedCornerShape(11.dp),
                                    color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f),
                                ) {
                                    Row(
                                        modifier = Modifier.padding(horizontal = 12.dp, vertical = 10.dp),
                                        verticalAlignment = Alignment.CenterVertically,
                                    ) {
                                        Column(modifier = Modifier.weight(1f)) {
                                            Text(
                                                text = book.title,
                                                style = MaterialTheme.typography.titleSmall,
                                                fontWeight = FontWeight.Medium,
                                                maxLines = 2,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                            Text(
                                                text = book.author.ifBlank { "佚名" },
                                                style = MaterialTheme.typography.labelSmall,
                                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                maxLines = 1,
                                                overflow = TextOverflow.Ellipsis,
                                            )
                                        }
                                        Spacer(Modifier.width(8.dp))
                                        Text(
                                            text = "${book.progress.roundToInt().coerceIn(0, 100)}%" +
                                                if (book.hasSpineRibbon) {
                                                    if (book.isFinished) " · 金书签" else " · 红书签"
                                                } else {
                                                    ""
                                                },
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                        if (onStartReading != null) {
                                            Spacer(modifier = Modifier.width(6.dp))
                                            TextButton(
                                                onClick = { onStartReading(book) },
                                                modifier = Modifier.testTag("landmark_start_reading_${book.id}"),
                                            ) {
                                                Text("开始阅读")
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }
            }
        }
}
