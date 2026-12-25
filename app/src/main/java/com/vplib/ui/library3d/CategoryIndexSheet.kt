package com.vplib.ui.library3d

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.vplib.data.parser.CategoryRule

/**
 * 21-category collection statistics drawer.
 *
 * Every fixed category is listed with its zone colour and live book count.
 * Tapping a category applies a filter that shows only that category's books;
 * tapping a filtered book navigates back to the 3D shelf position.
 */
@Composable
fun CategoryIndexSheet(
    categories: List<CategoryRule>,
    books: List<LibraryBook>,
    onDismiss: () -> Unit,
    onBookSelected: (LibraryBook) -> Unit,
    onCategorySelected: ((Int?) -> Unit)? = null,
    modifier: Modifier = Modifier,
) {
    var selectedCategoryId by remember { mutableStateOf<Int?>(null) }
    val counts = remember(books) {
        books.groupingBy { it.categoryId }.eachCount()
    }
    val sortedCategories = remember(categories) { categories.sortedBy { it.id } }
    val selectedCategory = remember(selectedCategoryId, sortedCategories) {
        sortedCategories.firstOrNull { it.id == selectedCategoryId }
    }
    val filteredBooks = remember(books, selectedCategoryId) {
        val target = selectedCategoryId ?: return@remember emptyList()
        books.filter { it.categoryId == target }
            .sortedWith(compareBy({ it.title.lowercase() }, { it.id }))
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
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
                    .heightIn(max = 700.dp)
                    .testTag("category_index_sheet"),
                shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
                tonalElevation = 10.dp,
                shadowElevation = 12.dp,
            ) {
                Column(modifier = Modifier.padding(18.dp)) {
                    Row(verticalAlignment = Alignment.CenterVertically) {
                        Column(modifier = Modifier.weight(1f)) {
                            Text(
                                text = "图书分类索引",
                                style = MaterialTheme.typography.titleLarge,
                                fontWeight = FontWeight.SemiBold,
                            )
                            Text(
                                text = "21 类藏书统计 · 共 ${books.size} 本",
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.testTag("category_index_summary"),
                            )
                        }
                        TextButton(
                            onClick = onDismiss,
                            modifier = Modifier.testTag("category_index_close"),
                        ) {
                            Text("关闭")
                        }
                    }
                    Spacer(Modifier.height(8.dp))
                    HorizontalDivider()
                    Spacer(Modifier.height(8.dp))

                    if (selectedCategory != null) {
                        Surface(
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("category_filtered_card"),
                            shape = RoundedCornerShape(14.dp),
                            color = parseHexColor(selectedCategory.colorHex)
                                .copy(alpha = 0.13f),
                        ) {
                            Column(modifier = Modifier.padding(12.dp)) {
                                Row(verticalAlignment = Alignment.CenterVertically) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = "已筛选：${selectedCategory.name}",
                                            style = MaterialTheme.typography.titleSmall,
                                            fontWeight = FontWeight.SemiBold,
                                            modifier = Modifier.testTag("category_filtered_title"),
                                        )
                                        Text(
                                            text = "${filteredBooks.size} 本藏书",
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    TextButton(
                                        onClick = {
                                            selectedCategoryId = null
                                            onCategorySelected?.invoke(null)
                                        },
                                        modifier = Modifier.testTag("category_filter_clear"),
                                    ) {
                                        Text("清除筛选")
                                    }
                                }
                                if (filteredBooks.isEmpty()) {
                                    Text(
                                        text = "该分类暂无藏书，可继续导入电子书。",
                                        style = MaterialTheme.typography.bodySmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        modifier = Modifier
                                            .padding(vertical = 8.dp)
                                            .testTag("category_filtered_empty"),
                                    )
                                } else {
                                    Column(
                                        modifier = Modifier
                                            .fillMaxWidth()
                                            .heightIn(max = 170.dp)
                                            .verticalScroll(rememberScrollState())
                                            .testTag("category_filtered_books"),
                                    ) {
                                        filteredBooks.forEach { book ->
                                            Surface(
                                                modifier = Modifier
                                                    .fillMaxWidth()
                                                    .padding(vertical = 3.dp)
                                                    .clip(RoundedCornerShape(9.dp))
                                                    .clickable { onBookSelected(book) }
                                                    .testTag("category_book_${book.id}"),
                                                shape = RoundedCornerShape(9.dp),
                                                color = MaterialTheme.colorScheme.surface,
                                                tonalElevation = 1.dp,
                                            ) {
                                                Row(
                                                    modifier = Modifier.padding(9.dp),
                                                    verticalAlignment = Alignment.CenterVertically,
                                                ) {
                                                    Text(
                                                        text = book.title,
                                                        style = MaterialTheme.typography.bodyMedium,
                                                        fontWeight = FontWeight.Medium,
                                                        modifier = Modifier.weight(1f),
                                                    )
                                                    Spacer(Modifier.width(8.dp))
                                                    Text(
                                                        text = book.author.ifBlank { "佚名" },
                                                        style = MaterialTheme.typography.bodySmall,
                                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                                    )
                                                }
                                            }
                                        }
                                    }
                                }
                            }
                        }
                        Spacer(Modifier.height(8.dp))
                    }

                    LazyColumn(
                        modifier = Modifier
                            .fillMaxWidth()
                            .heightIn(max = 400.dp)
                            .testTag("category_index_list"),
                        verticalArrangement = androidx.compose.foundation.layout.Arrangement.spacedBy(6.dp),
                    ) {
                        items(sortedCategories, key = { it.id }) { category ->
                            val count = counts[category.id] ?: 0
                            val color = parseHexColor(category.colorHex)
                            val selected = selectedCategoryId == category.id
                            Surface(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clip(RoundedCornerShape(11.dp))
                                    .clickable {
                                        val next = if (selected) null else category.id
                                        selectedCategoryId = next
                                        onCategorySelected?.invoke(next)
                                    }
                                    .testTag("category_row_${category.id}"),
                                shape = RoundedCornerShape(11.dp),
                                color = if (selected) {
                                    color.copy(alpha = 0.20f)
                                } else {
                                    MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f)
                                },
                                tonalElevation = if (selected) 2.dp else 0.dp,
                            ) {
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .padding(horizontal = 12.dp, vertical = 10.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Box(
                                        modifier = Modifier
                                            .size(13.dp)
                                            .background(color, CircleShape),
                                    )
                                    Spacer(Modifier.width(10.dp))
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = category.name,
                                            style = MaterialTheme.typography.titleSmall,
                                            fontWeight = if (selected) {
                                                FontWeight.Bold
                                            } else {
                                                FontWeight.Medium
                                            },
                                        )
                                        Text(
                                            text = "${category.zone} 区 · 分类 ${category.id}",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    Text(
                                        text = "$count 本",
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.Medium,
                                        modifier = Modifier.testTag("category_count_${category.id}"),
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}
