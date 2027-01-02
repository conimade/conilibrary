package com.vplib.ui.library3d

import android.graphics.BitmapFactory
import androidx.compose.foundation.Image
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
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
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.Button
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Switch
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.produceState
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.ImageBitmap
import androidx.compose.ui.graphics.asImageBitmap
import androidx.compose.ui.layout.ContentScale
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import com.vplib.data.parser.CategoryRule
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.withContext
import kotlin.math.roundToInt

/** One occupied spine slot in the 3D shelf preview state. */
data class ShelfBookSlot(
    val slotIndex: Int,
    val book: LibraryBook,
    val categoryId: Int,
    val zone: String,
    val colorHex: String,
)

/** All spine slots belonging to one of the 21 category shelves. */
data class CategoryShelfState(
    val category: CategoryRule,
    /** Books packed into each tier-major bay cell; a cell holds many spines. */
    val slots: Map<Int, List<ShelfBookSlot>>,
) {
    val spines: List<ShelfBookSlot>
        get() = slots.toSortedMap().values.flatten()

    fun isSlotOccupied(slotIndex: Int): Boolean = !slots[slotIndex].isNullOrEmpty()
}

/**
 * Pure Kotlin model of the 21-category shelf slots consumed by the 3D scene.
 *
 * Each category owns up to [slotCapacity] slots (mirroring the 5x6 bay from
 * T15/T18). Moving a book to another category clears its old slot and places
 * it into the first free slot of the target category with that category's
 * A~E zone colour, so the renderer can update immediately.
 */
data class LibraryShelfLayout(
    val shelves: Map<Int, CategoryShelfState>,
    val slotCapacity: Int = SHELF_SLOT_CAPACITY,
) {
    fun shelf(categoryId: Int): CategoryShelfState? = shelves[categoryId]

    fun placementOf(bookId: ULong): ShelfBookSlot? =
        shelves.values.asSequence()
            .flatMap { it.slots.values.asSequence() }
            .flatten()
            .firstOrNull { it.book.id == bookId }

    fun isSlotOccupied(categoryId: Int, slotIndex: Int): Boolean =
        shelves[categoryId]?.isSlotOccupied(slotIndex) == true

    fun updateBook(book: LibraryBook): LibraryShelfLayout {
        val current = placementOf(book.id) ?: return this
        val shelf = shelves[current.categoryId] ?: return this
        val updatedSlots = shelf.slots.toMutableMap()
        updatedSlots[current.slotIndex] = updatedSlots[current.slotIndex]
            .orEmpty()
            .map { if (it.book.id == book.id) it.copy(book = book) else it }
        return copy(
            shelves = shelves + (current.categoryId to shelf.copy(slots = updatedSlots.toMap())),
        )
    }

    fun moveBookCategory(
        book: LibraryBook,
        newCategoryId: Int,
        categories: List<CategoryRule>,
    ): LibraryShelfLayout {
        val targetRule = categories.firstOrNull { it.id == newCategoryId } ?: return this
        val current = placementOf(book.id)
        val sourceCategoryId = current?.categoryId
        val existingTargetShelf = shelves[newCategoryId]
        val existingTargetSlots = existingTargetShelf?.slots ?: emptyMap()

        val targetSlotIndex: Int
        if (current != null && sourceCategoryId == newCategoryId) {
            targetSlotIndex = current.slotIndex
        } else {
            targetSlotIndex = (0 until slotCapacity)
                .firstOrNull { existingTargetSlots[it].isNullOrEmpty() }
                ?: return this
        }

        val updatedBook = book.copy(
            categoryId = newCategoryId,
            shelfId = newCategoryId.toULong(),
        )
        val targetSlots = existingTargetSlots.toMutableMap()
        targetSlots[targetSlotIndex] = targetSlots[targetSlotIndex].orEmpty() + ShelfBookSlot(
            slotIndex = targetSlotIndex,
            book = updatedBook,
            categoryId = targetRule.id,
            zone = targetRule.zone,
            colorHex = targetRule.colorHex,
        )

        val updatedShelves = shelves.toMutableMap()
        updatedShelves[newCategoryId] = CategoryShelfState(
            category = targetRule,
            slots = targetSlots.toMap(),
        )

        if (current != null && sourceCategoryId != null && sourceCategoryId != newCategoryId) {
            val sourceShelf = shelves[sourceCategoryId]
            if (sourceShelf != null) {
                val sourceSlots = sourceShelf.slots.toMutableMap()
                val remaining = sourceSlots[current.slotIndex]
                    .orEmpty()
                    .filterNot { it.book.id == book.id }
                if (remaining.isEmpty()) {
                    sourceSlots.remove(current.slotIndex)
                } else {
                    sourceSlots[current.slotIndex] = remaining
                }
                updatedShelves[sourceCategoryId] = sourceShelf.copy(slots = sourceSlots.toMap())
            }
        }

        return copy(shelves = updatedShelves)
    }

    /**
     * Moves [book] to an explicit tier-major bay slot [targetSlotIndex]
     * (0..slotCapacity-1), preserving its category. A bay cell packs multiple
     * spines side by side, so any books already in the target cell stay there
     * and the dragged book is appended after them. Invalid indices or unknown
     * books are no-ops.
     */
    fun moveBookToSlot(book: LibraryBook, targetSlotIndex: Int): LibraryShelfLayout {
        if (targetSlotIndex !in 0 until slotCapacity) return this
        val current = placementOf(book.id) ?: return this
        val shelf = shelves[current.categoryId] ?: return this
        if (current.slotIndex == targetSlotIndex) return this
        if (shelf.slots[targetSlotIndex].orEmpty().size >= BOOKS_PER_SLOT) return this

        val updatedSlots = shelf.slots.toMutableMap()
        val source = updatedSlots[current.slotIndex].orEmpty()
        val remaining = source.filterNot { it.book.id == book.id }
        if (remaining.isEmpty()) {
            updatedSlots.remove(current.slotIndex)
        } else {
            updatedSlots[current.slotIndex] = remaining
        }
        updatedSlots[targetSlotIndex] = updatedSlots[targetSlotIndex].orEmpty() + ShelfBookSlot(
            slotIndex = targetSlotIndex,
            book = book.copy(shelfSlot = targetSlotIndex),
            categoryId = shelf.category.id,
            zone = shelf.category.zone,
            colorHex = shelf.category.colorHex,
        )
        return copy(
            shelves = shelves + (
                current.categoryId to shelf.copy(slots = updatedSlots.toMap())
                ),
        )
    }

    companion object {
        const val SHELF_COLUMNS = 15
        const val SHELF_TIERS = 15
        const val BOOKS_PER_SLOT = 20
        const val SHELF_SLOT_CAPACITY = SHELF_COLUMNS * SHELF_TIERS

        fun build(
            books: List<LibraryBook>,
            categories: List<CategoryRule>,
            slotCapacity: Int = SHELF_SLOT_CAPACITY,
        ): LibraryShelfLayout {
            val orderedCategories = categories.sortedBy { it.id }
            val rulesById = orderedCategories.associateBy { it.id }
            val slotsByCategory = orderedCategories.associate { category ->
                category.id to sortedMapOf<Int, MutableList<ShelfBookSlot>>()
            }.toMutableMap()

            for (book in books) {
                val rule = rulesById[book.categoryId] ?: continue
                val slots = slotsByCategory.getValue(rule.id)
                if (slots.values.any { placed -> placed.any { it.book.id == book.id } }) continue
                val preferred = book.shelfSlot
                    ?.takeIf { it in 0 until slotCapacity }
                val targetSlot = preferred
                    ?: (0 until slotCapacity).firstOrNull { slots[it].isNullOrEmpty() }
                    ?: continue
                slots.getOrPut(targetSlot) { mutableListOf() }.add(
                    ShelfBookSlot(
                        slotIndex = targetSlot,
                        book = book,
                        categoryId = rule.id,
                        zone = rule.zone,
                        colorHex = rule.colorHex,
                    ),
                )
            }

            val shelves = orderedCategories.associate { rule ->
                rule.id to CategoryShelfState(
                    category = rule,
                    slots = slotsByCategory.getValue(rule.id)
                        .mapValues { (_, placed) -> placed.toList() },
                )
            }
            return LibraryShelfLayout(shelves = shelves, slotCapacity = slotCapacity)
        }
    }
}

/**
 * Detail and category-adjustment sheet shown after Rust calls
 * on_book_selected(book_id) from the L2 shelf.
 *
 * Displays the cover thumbnail, title, author, reading progress and 21-category
 * badge. Provides "开始阅读" (open_book_in_reader), a pinned-book switch feeding
 * the central "常用书架" strip, and a 21-category reassignment list that
 * immediately updates [LibraryShelfLayout].
 */
@Composable
fun BookDetailBottomSheet(
    book: LibraryBook,
    categories: List<CategoryRule>,
    onDismiss: () -> Unit,
    onStartReading: (LibraryBook) -> Unit,
    onTogglePinned: (Boolean) -> Unit,
    onChangeCategory: (Int) -> Unit,
    modifier: Modifier = Modifier,
) {
    val sortedCategories = remember(categories) { categories.sortedBy { it.id } }
    val categoryRule = remember(book.categoryId, sortedCategories) {
        sortedCategories.firstOrNull { it.id == book.categoryId }
    }
    val categoryName = categoryRule?.name ?: ("分类 " + book.categoryId)
    val zoneCode = categoryRule?.zone ?: "?"
    val categoryColor = parseHexColor(categoryRule?.colorHex ?: "#9E9E9E")
    val progressPercent = book.progress.roundToInt().coerceIn(0, 100)
    val progressFraction = (progressPercent / 100f).coerceIn(0f, 1f)
    var choosingCategory by remember(book.id) { mutableStateOf(false) }

    Box(modifier = modifier.fillMaxSize().testTag("book_detail_overlay")) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .background(Color.Black.copy(alpha = 0.38f))
                .clickable(onClick = onDismiss)
                .testTag("book_detail_scrim"),
        )
        Surface(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .heightIn(max = 560.dp)
                .testTag("book_detail_sheet"),
            shape = RoundedCornerShape(topStart = 24.dp, topEnd = 24.dp),
            tonalElevation = 12.dp,
            shadowElevation = 12.dp,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 18.dp, vertical = 14.dp),
            ) {
                if (choosingCategory) {
                    CategoryPickerContent(
                        categories = sortedCategories,
                        currentCategoryId = book.categoryId,
                        currentCategoryName = categoryName,
                        onBack = { choosingCategory = false },
                        onDismiss = onDismiss,
                        onSelectCategory = { categoryId ->
                            onChangeCategory(categoryId)
                            choosingCategory = false
                        },
                    )
                } else {
                    BookDetailContent(
                        book = book,
                        categoryName = categoryName,
                        zoneCode = zoneCode,
                        categoryColor = categoryColor,
                        progressPercent = progressPercent,
                        progressFraction = progressFraction,
                        onDismiss = onDismiss,
                        onStartReading = { onStartReading(book) },
                        onTogglePinned = onTogglePinned,
                        onChangeCategoryClick = { choosingCategory = true },
                    )
                }
            }
        }
    }
}

@Composable
private fun BookDetailContent(
    book: LibraryBook,
    categoryName: String,
    zoneCode: String,
    categoryColor: Color,
    progressPercent: Int,
    progressFraction: Float,
    onDismiss: () -> Unit,
    onStartReading: () -> Unit,
    onTogglePinned: (Boolean) -> Unit,
    onChangeCategoryClick: () -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "书籍详情",
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f),
            )
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.testTag("book_detail_close"),
            ) {
                Text("关闭")
            }
        }
        Spacer(Modifier.height(2.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.Top,
        ) {
            BookCoverThumbnail(
                book = book,
                fallbackColor = categoryColor,
                modifier = Modifier
                    .width(84.dp)
                    .height(116.dp),
            )
            Spacer(Modifier.width(14.dp))
            Column(modifier = Modifier.weight(1f)) {
                Text(
                    text = book.title,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 2,
                    modifier = Modifier.testTag("book_detail_title"),
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    text = book.author.ifBlank { "佚名" },
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    modifier = Modifier.testTag("book_detail_author"),
                )
                Spacer(Modifier.height(8.dp))
                Surface(
                    shape = RoundedCornerShape(8.dp),
                    color = categoryColor.copy(alpha = 0.18f),
                ) {
                    Row(
                        modifier = Modifier.padding(horizontal = 8.dp, vertical = 5.dp),
                        verticalAlignment = Alignment.CenterVertically,
                    ) {
                        Box(
                            modifier = Modifier
                                .size(8.dp)
                                .background(categoryColor, CircleShape),
                        )
                        Spacer(Modifier.width(6.dp))
                        Text(
                            text = categoryName + " · " + zoneCode + " 区",
                            style = MaterialTheme.typography.labelMedium,
                            maxLines = 1,
                            modifier = Modifier.testTag("book_detail_category_tag"),
                        )
                    }
                }
            }
        }
        Spacer(Modifier.height(12.dp))
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "阅读进度",
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.weight(1f),
            )
            Text(
                text = progressPercent.toString() + "%",
                style = MaterialTheme.typography.labelLarge,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.testTag("book_detail_progress"),
            )
        }
        Spacer(Modifier.height(4.dp))
        Box(
            modifier = Modifier
                .fillMaxWidth()
                .height(8.dp)
                .clip(RoundedCornerShape(4.dp))
                .background(MaterialTheme.colorScheme.surfaceVariant),
        ) {
            Box(
                modifier = Modifier
                    .fillMaxWidth(progressFraction)
                    .height(8.dp)
                    .background(categoryColor),
            )
        }
        Spacer(Modifier.height(12.dp))
        Surface(
            modifier = Modifier
                .fillMaxWidth()
                .testTag("book_detail_pin_row"),
            shape = RoundedCornerShape(12.dp),
            color = MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.42f),
        ) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(horizontal = 12.dp, vertical = 6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                Column(modifier = Modifier.weight(1f)) {
                    Text(
                        text = "置顶到常用书架",
                        style = MaterialTheme.typography.titleSmall,
                        fontWeight = FontWeight.Medium,
                    )
                    Text(
                        text = if (book.isPinned) "已置顶" else "显示在屏幕中央常用书架",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
                Switch(
                    checked = book.isPinned,
                    onCheckedChange = onTogglePinned,
                    modifier = Modifier.testTag("book_detail_pin_switch"),
                )
            }
        }
        Spacer(Modifier.height(8.dp))
        Button(
            onClick = onStartReading,
            modifier = Modifier
                .fillMaxWidth()
                .testTag("book_detail_start_reading"),
        ) {
            Text("开始阅读")
        }
        Spacer(Modifier.height(4.dp))
        OutlinedButton(
            onClick = onChangeCategoryClick,
            modifier = Modifier
                .fillMaxWidth()
                .testTag("book_detail_change_category"),
        ) {
            Text("更改分类")
        }
    }
}

@Composable
private fun CategoryPickerContent(
    categories: List<CategoryRule>,
    currentCategoryId: Int,
    currentCategoryName: String,
    onBack: () -> Unit,
    onDismiss: () -> Unit,
    onSelectCategory: (Int) -> Unit,
) {
    Column(modifier = Modifier.fillMaxWidth()) {
        Row(
            modifier = Modifier.fillMaxWidth(),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "更改分类",
                style = MaterialTheme.typography.titleLarge,
                fontWeight = FontWeight.SemiBold,
                modifier = Modifier.weight(1f),
            )
            TextButton(
                onClick = onBack,
                modifier = Modifier.testTag("book_detail_category_back"),
            ) {
                Text("返回")
            }
            TextButton(
                onClick = onDismiss,
                modifier = Modifier.testTag("book_detail_category_close"),
            ) {
                Text("关闭")
            }
        }
        Text(
            text = "当前分类：" + currentCategoryName,
            style = MaterialTheme.typography.bodySmall,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
        Spacer(Modifier.height(6.dp))
        LazyColumn(
            modifier = Modifier
                .fillMaxWidth()
                .heightIn(max = 310.dp)
                .testTag("book_detail_category_list"),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            items(categories, key = { it.id }) { option ->
                val selected = option.id == currentCategoryId
                val optionColor = parseHexColor(option.colorHex)
                Surface(
                    modifier = Modifier
                        .fillMaxWidth()
                        .clip(RoundedCornerShape(10.dp))
                        .clickable { onSelectCategory(option.id) }
                        .testTag("book_category_option_" + option.id),
                    shape = RoundedCornerShape(10.dp),
                    color = if (selected) {
                        optionColor.copy(alpha = 0.22f)
                    } else {
                        MaterialTheme.colorScheme.surfaceVariant.copy(alpha = 0.36f)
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
                                .size(12.dp)
                                .background(optionColor, CircleShape),
                        )
                        Spacer(Modifier.width(10.dp))
                        Text(
                            text = option.name,
                            style = MaterialTheme.typography.titleSmall,
                            fontWeight = if (selected) FontWeight.Bold else FontWeight.Medium,
                            modifier = Modifier.weight(1f),
                        )
                        Text(
                            text = option.zone + " 区",
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun BookCoverThumbnail(
    book: LibraryBook,
    fallbackColor: Color,
    modifier: Modifier = Modifier,
) {
    val coverBitmap by produceState<ImageBitmap?>(initialValue = null, book.coverPath) {
        val path = book.coverPath
        value = if (path.isNullOrBlank()) {
            null
        } else {
            withContext(Dispatchers.IO) {
                runCatching {
                    BitmapFactory.decodeFile(path)?.asImageBitmap()
                }.getOrNull()
            }
        }
    }
    Box(
        modifier = modifier
            .clip(RoundedCornerShape(8.dp))
            .background(fallbackColor.copy(alpha = 0.72f))
            .testTag("book_detail_cover"),
        contentAlignment = Alignment.Center,
    ) {
        val image = coverBitmap
        if (image != null) {
            Image(
                bitmap = image,
                contentDescription = "《" + book.title + "》封面",
                contentScale = ContentScale.Crop,
                modifier = Modifier.matchParentSize(),
            )
        } else {
            Column(
                horizontalAlignment = Alignment.CenterHorizontally,
                modifier = Modifier.testTag("book_detail_cover_placeholder"),
            ) {
                Text(
                    text = book.title.firstOrNull()?.toString() ?: "书",
                    style = MaterialTheme.typography.headlineMedium,
                    fontWeight = FontWeight.Bold,
                    color = Color.White,
                )
                Spacer(Modifier.height(4.dp))
                Text(
                    text = "封面",
                    style = MaterialTheme.typography.labelSmall,
                    color = Color.White.copy(alpha = 0.86f),
                )
            }
        }
    }
}
