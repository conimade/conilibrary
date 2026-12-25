package com.vplib.ui.reader

import androidx.compose.foundation.background
import androidx.compose.foundation.gestures.detectHorizontalDragGestures
import androidx.compose.foundation.gestures.detectTapGestures
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.input.pointer.pointerInput
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.vplib.data.parser.ReaderPage

/** Parchment reading palette used by the L3 reader page renderer. */
val READER_PARCHMENT = Color(0xFFF3E7D3)
val READER_INK = Color(0xFF2B2118)

/**
 * L3 page renderer: parchment page with chapter title, paginated body text,
 * page indicator, tap zones and horizontal swipe page turns.
 */
@Composable
fun ReaderContentScreen(
    bookTitle: String,
    pages: List<ReaderPage>,
    pageIndex: Int,
    loading: Boolean,
    error: String?,
    onPageChange: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val changePage by rememberUpdatedState(onPageChange)
    val safeIndex = if (pages.isEmpty()) 0 else pageIndex.coerceIn(0, pages.size - 1)
    val page = pages.getOrNull(safeIndex)

    Box(
        modifier = modifier
            .fillMaxSize()
            .background(READER_PARCHMENT)
            .testTag("reader_content_page")
            .pointerInput(safeIndex, pages.size) {
                var totalDrag = 0f
                detectHorizontalDragGestures(
                    onDragStart = { totalDrag = 0f },
                    onDragEnd = {
                        if (totalDrag < -80f) changePage(1)
                        else if (totalDrag > 80f) changePage(-1)
                        totalDrag = 0f
                    },
                    onHorizontalDrag = { _, amount -> totalDrag += amount },
                )
            }
            .pointerInput(safeIndex, pages.size) {
                detectTapGestures { offset ->
                    if (offset.x < size.width * 0.28f) changePage(-1)
                    else if (offset.x > size.width * 0.72f) changePage(1)
                }
            },
    ) {
        when {
            loading -> {
                Column(
                    modifier = Modifier.align(Alignment.Center),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    CircularProgressIndicator(color = Color(0xFF7A5230))
                    Spacer(Modifier.height(12.dp))
                    Text(
                        text = "正在排版正文…",
                        color = READER_INK,
                        fontSize = 15.sp,
                        modifier = Modifier.testTag("reader_loading_text"),
                    )
                }
            }
            error != null -> {
                Column(
                    modifier = Modifier.align(Alignment.Center).padding(28.dp),
                    horizontalAlignment = Alignment.CenterHorizontally,
                ) {
                    Text(
                        text = "无法打开正文",
                        color = READER_INK,
                        fontSize = 20.sp,
                        fontWeight = FontWeight.SemiBold,
                    )
                    Spacer(Modifier.height(8.dp))
                    Text(
                        text = error,
                        color = Color(0xFF7A3B2E),
                        fontSize = 14.sp,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.testTag("reader_error_text"),
                    )
                }
            }
            page != null -> {
                Column(
                    modifier = Modifier
                        .fillMaxSize()
                        .padding(top = 78.dp, start = 24.dp, end = 24.dp, bottom = 14.dp),
                ) {
                    Text(
                        text = page.chapterTitle.ifBlank { bookTitle },
                        color = Color(0xFF7A5230),
                        fontSize = 14.sp,
                        fontWeight = FontWeight.SemiBold,
                        maxLines = 1,
                        modifier = Modifier.testTag("reader_chapter_title"),
                    )
                    Spacer(Modifier.height(10.dp))
                    Text(
                        text = page.text,
                        color = READER_INK,
                        fontSize = 17.sp,
                        lineHeight = 28.sp,
                        modifier = Modifier
                            .weight(1f)
                            .fillMaxWidth()
                            .testTag("reader_page_text"),
                    )
                    Row(
                        modifier = Modifier.fillMaxWidth(),
                        horizontalArrangement = Arrangement.SpaceBetween,
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        TextButton(
                            onClick = { changePage(-1) },
                            enabled = safeIndex > 0,
                            modifier = Modifier.testTag("reader_prev_page"),
                        ) {
                            Text("上一页", color = Color(0xFF7A5230), fontSize = 12.sp)
                        }
                        Text(
                            text = "第 ${safeIndex + 1} / ${pages.size} 页",
                            color = Color(0xFF7A5230),
                            fontSize = 12.sp,
                            modifier = Modifier.testTag("reader_page_indicator"),
                        )
                        TextButton(
                            onClick = { changePage(1) },
                            enabled = safeIndex < pages.size - 1,
                            modifier = Modifier.testTag("reader_next_page"),
                        ) {
                            Text("下一页", color = Color(0xFF7A5230), fontSize = 12.sp)
                        }
                    }
                }
            }
        }
    }
}
