package com.vplib.ui.library3d

import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.LazyRow
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.FilterChip
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.vplib.data.parser.CategoryRule
import kotlinx.coroutines.delay
import java.util.Locale

enum class SearchField {
    TITLE,
    AUTHOR,
    ISBN,
    NOTE,
}

/** One search hit enriched with which metadata/note fields matched. */
data class LibrarySearchResult(
    val book: LibraryBook,
    val matchedFields: Set<SearchField>,
    val noteSnippet: String?,
)

/**
 * Pure search implementation backing the service desk. Supports case-insensitive
 * title / author / ISBN / note matches, with normalized ISBN digits and optional
 * category filtering.
 */
object LibrarySearch {
    fun search(
        books: List<LibraryBook>,
        notes: List<LibraryNote>,
        query: String,
        categoryId: Int? = null,
    ): List<LibrarySearchResult> {
        val trimmed = query.trim()
        if (trimmed.isEmpty()) return emptyList()
        val needle = trimmed.lowercase(Locale.ROOT)
        val isbnDigits = normalizeIsbn(trimmed)
        val notesByBook = notes.groupBy { it.bookId }

        return books.asSequence()
            .filter { categoryId == null || it.categoryId == categoryId }
            .mapNotNull { book ->
                val matched = LinkedHashSet<SearchField>()
                if (book.title.contains(needle, ignoreCase = true)) matched.add(SearchField.TITLE)
                if (book.author.contains(needle, ignoreCase = true)) matched.add(SearchField.AUTHOR)
                if (book.isbn.isNotBlank()) {
                    val isbnMatch = book.isbn.contains(needle, ignoreCase = true) ||
                        (isbnDigits.length >= 4 && normalizeIsbn(book.isbn).contains(isbnDigits))
                    if (isbnMatch) matched.add(SearchField.ISBN)
                }
                var snippet: String? = null
                for (note in notesByBook[book.id].orEmpty()) {
                    val selectedHit = note.selectedText.contains(needle, ignoreCase = true)
                    val bodyHit = note.noteText.contains(needle, ignoreCase = true)
                    if (selectedHit || bodyHit) {
                        matched.add(SearchField.NOTE)
                        if (snippet == null) {
                            val raw = if (bodyHit) note.noteText else note.selectedText
                            snippet = raw.trim().replace(Regex("\\s+"), " ").take(90)
                        }
                        break
                    }
                }
                if (matched.isEmpty()) {
                    null
                } else {
                    LibrarySearchResult(book, matched, snippet)
                }
            }
            .sortedWith(compareBy({ it.book.title.lowercase(Locale.ROOT) }, { it.book.id }))
            .toList()
    }

    private fun normalizeIsbn(value: String): String =
        value.filter { it.isDigit() || it == 'x' || it == 'X' }.uppercase(Locale.ROOT)
}

/**
 * Service desk global search overlay.
 *
 * The text field is debounced by [debounceMillis] so rapid typing never blocks
 * the UI thread with repeated filtering passes. Results navigate to the 3D
 * shelf through [onBookSelected].
 */
@Composable
fun ServiceDeskDialog(
    books: List<LibraryBook>,
    notes: List<LibraryNote>,
    categories: List<CategoryRule>,
    onDismiss: () -> Unit,
    onBookSelected: (LibraryBook) -> Unit,
    modifier: Modifier = Modifier,
    debounceMillis: Long = DEFAULT_SEARCH_DEBOUNCE_MS,
    initialQuery: String = "",
    initialCategoryId: Int? = null,
) {
    var query by remember { mutableStateOf(initialQuery) }
    var debouncedQuery by remember { mutableStateOf(initialQuery.trim()) }
    var selectedCategoryId by remember { mutableStateOf(initialCategoryId) }

    LaunchedEffect(query, debounceMillis) {
        val trimmed = query.trim()
        if (debouncedQuery != trimmed) {
            delay(debounceMillis.coerceAtLeast(0L))
            debouncedQuery = trimmed
        }
    }

    val pendingDebounce = query.trim() != debouncedQuery
    val results = remember(books, notes, debouncedQuery, selectedCategoryId) {
        LibrarySearch.search(books, notes, debouncedQuery, selectedCategoryId)
    }
    val presentCategories = remember(books, categories) {
        val activeIds = books.map { it.categoryId }.toSet()
        categories.filter { it.id in activeIds }.sortedBy { it.id }
    }
    val categoryNames = remember(categories) {
        categories.associate { it.id to it.name }
    }

    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(
            modifier = modifier
                .fillMaxWidth(0.94f)
                .heightIn(max = 620.dp)
                .testTag("service_desk_dialog"),
            shape = RoundedCornerShape(20.dp),
            tonalElevation = 8.dp,
            shadowElevation = 8.dp,
        ) {
            Column(modifier = Modifier.padding(18.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "服务台 · 全库检索",
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = "按书名、作者、ISBN 或笔记内容搜索",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    TextButton(
                        onClick = onDismiss,
                        modifier = Modifier.testTag("service_desk_close"),
                    ) {
                        Text("关闭")
                    }
                }
                Spacer(Modifier.height(10.dp))
                OutlinedTextField(
                    value = query,
                    onValueChange = { query = it },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("service_desk_search_input"),
                    singleLine = true,
                    label = { Text("搜索书名 / 作者 / ISBN / 笔记") },
                    placeholder = { Text("输入关键词…") },
                )

                if (presentCategories.isNotEmpty()) {
                    Spacer(Modifier.height(8.dp))
                    LazyRow(
                        modifier = Modifier.fillMaxWidth().testTag("service_desk_category_filters"),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        item(key = "all") {
                            FilterChip(
                                selected = selectedCategoryId == null,
                                onClick = { selectedCategoryId = null },
                                label = { Text("全部分类") },
                                modifier = Modifier.testTag("service_desk_category_all"),
                            )
                        }
                        items(presentCategories, key = { it.id }) { category ->
                            FilterChip(
                                selected = selectedCategoryId == category.id,
                                onClick = {
                                    selectedCategoryId = if (selectedCategoryId == category.id) {
                                        null
                                    } else {
                                        category.id
                                    }
                                },
                                label = { Text(category.name) },
                                modifier = Modifier.testTag("service_desk_category_${category.id}"),
                            )
                        }
                    }
                }

                if (pendingDebounce) {
                    Spacer(Modifier.height(6.dp))
                    Text(
                        text = "输入中…",
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.testTag("service_desk_pending"),
                    )
                }

                Spacer(Modifier.height(8.dp))
                HorizontalDivider()
                Spacer(Modifier.height(8.dp))

                when {
                    debouncedQuery.isBlank() -> {
                        Text(
                            text = "输入关键词开始检索馆藏图书与阅读笔记。",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier
                                .padding(vertical = 18.dp)
                                .testTag("service_desk_hint"),
                        )
                    }
                    results.isEmpty() -> {
                        Text(
                            text = "未找到与「$debouncedQuery」匹配的图书。",
                            style = MaterialTheme.typography.bodyMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier
                                .padding(vertical = 18.dp)
                                .testTag("service_desk_empty"),
                        )
                    }
                    else -> {
                        Text(
                            text = "找到 ${results.size} 条结果",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.testTag("service_desk_result_count"),
                        )
                        Spacer(Modifier.height(4.dp))
                        LazyColumn(
                            modifier = Modifier
                                .fillMaxWidth()
                                .heightIn(max = 330.dp)
                                .testTag("service_desk_results"),
                            verticalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            items(results, key = { "search_result_" + it.book.id }) { result ->
                                val book = result.book
                                val categoryName = categoryNames[book.categoryId]
                                    ?: "分类 ${book.categoryId}"
                                Surface(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable { onBookSelected(book) }
                                        .testTag("search_result_${book.id}"),
                                    shape = RoundedCornerShape(10.dp),
                                    tonalElevation = 1.dp,
                                ) {
                                    Column(modifier = Modifier.padding(10.dp)) {
                                        Text(
                                            text = book.title,
                                            style = MaterialTheme.typography.titleMedium,
                                            fontWeight = FontWeight.Medium,
                                            maxLines = 1,
                                        )
                                        Text(
                                            text = buildString {
                                                append(book.author.ifBlank { "佚名" })
                                                append(" · ")
                                                append(categoryName)
                                                if (book.isbn.isNotBlank()) {
                                                    append(" · ISBN ")
                                                    append(book.isbn)
                                                }
                                            },
                                            style = MaterialTheme.typography.bodySmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                            maxLines = 1,
                                        )
                                        if (result.noteSnippet != null) {
                                            Spacer(Modifier.height(2.dp))
                                            Text(
                                                text = "笔记：${result.noteSnippet}",
                                                style = MaterialTheme.typography.bodySmall,
                                                color = MaterialTheme.colorScheme.primary,
                                                maxLines = 2,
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
    }
}

const val DEFAULT_SEARCH_DEBOUNCE_MS: Long = 300L
