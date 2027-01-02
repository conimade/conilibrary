package com.vplib.ui.library3d

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performScrollToNode
import androidx.test.core.app.ApplicationProvider
import com.vplib.data.parser.CategoryClassifier
import com.vplib.data.parser.CategoryRule
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class BookDetailBottomSheetTest {
    @get:Rule
    val composeRule = createComposeRule()

    private fun categories(): List<CategoryRule> =
        CategoryClassifier.fromAssets(ApplicationProvider.getApplicationContext<Context>()).categories

    private val sampleBooks = listOf(
        LibraryBook(
            id = 101uL,
            title = "Python编程：从入门到实践",
            author = "Eric Matthes",
            isbn = "978-7-115-42802-8",
            categoryId = 13,
            progress = 42.0,
        ),
        LibraryBook(
            id = 102uL,
            title = "Kotlin 实战",
            author = "Dmitry Jemerov",
            categoryId = 13,
            progress = 0.0,
        ),
        LibraryBook(
            id = 103uL,
            title = "活着",
            author = "余华",
            categoryId = 1,
            progress = 100.0,
        ),
    )

    private fun openBookDetail(bookId: ULong, bus: LibraryEventBus) {
        composeRule.runOnIdle {
            bus.asRustCallback().onBookSelected(bookId)
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("book_detail_sheet")
                .fetchSemanticsNodes().isNotEmpty()
        }
    }

    @Test
    fun rustBookSelectedOpensDetailAndStartReadingInvokesReaderBridge() {
        val openedReaderBooks = ArrayList<ULong>()
        val selectedFromScene = ArrayList<ULong>()
        val bus = LibraryEventBus()
        val allCategories = categories()
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = sampleBooks,
                    categories = allCategories,
                    eventBus = bus,
                    readerOpener = LibraryReaderOpener { bookId -> openedReaderBooks.add(bookId) },
                    onBookSelectedFromScene = { bookId -> selectedFromScene.add(bookId) },
                    debounceMillis = 0L,
                    surfaceContent = { modifier -> Box(modifier) },
                )
            }
        }

        openBookDetail(101uL, bus)
        composeRule.onNodeWithTag("book_detail_scrim").assertIsDisplayed()
        composeRule.onNodeWithTag("book_detail_cover").assertIsDisplayed()
        composeRule.onNodeWithTag("book_detail_title")
            .assertTextContains("Python编程：从入门到实践")
        composeRule.onNodeWithTag("book_detail_author").assertTextContains("Eric Matthes")
        composeRule.onNodeWithTag("book_detail_progress").assertTextContains("42%")
        composeRule.onNodeWithTag("book_detail_category_tag")
            .assertTextContains("计算机与互联网 · D 区")
        assertEquals(listOf(101uL), selectedFromScene.toList())

        composeRule.onNodeWithTag("book_detail_start_reading").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        assertEquals(listOf(101uL), openedReaderBooks.toList())
        composeRule.onAllNodesWithTag("book_detail_sheet").assertCountEquals(0)

        // A second selection can be dismissed via the close button / scrim.
        openBookDetail(103uL, bus)
        composeRule.onNodeWithTag("book_detail_title").assertTextContains("活着")
        composeRule.onNodeWithTag("book_detail_close").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onAllNodesWithTag("book_detail_sheet").assertCountEquals(0)

        openBookDetail(102uL, bus)
        composeRule.onNodeWithTag("book_detail_scrim").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onAllNodesWithTag("book_detail_sheet").assertCountEquals(0)
    }

    @Test
    fun pinSwitchUpdatesPinnedShelfBarAndNotifiesPersistenceCallback() {
        val pinnedChanges = ArrayList<Pair<ULong, Boolean>>()
        val bus = LibraryEventBus()
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = sampleBooks,
                    categories = categories(),
                    eventBus = bus,
                    onBookPinnedChanged = { book, pinned ->
                        pinnedChanges.add(book.id to pinned)
                    },
                    debounceMillis = 0L,
                    surfaceContent = { modifier -> Box(modifier) },
                )
            }
        }

        composeRule.onNodeWithTag("pinned_shelf_empty", useUnmergedTree = true).assertIsDisplayed()
        openBookDetail(101uL, bus)
        composeRule.onNodeWithTag("book_detail_pin_switch").assertIsOff()

        composeRule.onNodeWithTag("book_detail_pin_switch").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("book_detail_pin_switch").assertIsOn()
        composeRule.onNodeWithTag("pinned_shelf_count", useUnmergedTree = true).assertTextContains("1 本")
        composeRule.onNodeWithTag("pinned_book_101", useUnmergedTree = true).assertIsDisplayed()
        assertEquals(listOf(101uL to true), pinnedChanges.toList())

        composeRule.onNodeWithTag("book_detail_pin_switch").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("book_detail_pin_switch").assertIsOff()
        composeRule.onNodeWithTag("pinned_shelf_count", useUnmergedTree = true).assertTextContains("0 本")
        composeRule.onNodeWithTag("pinned_shelf_empty", useUnmergedTree = true).assertIsDisplayed()
        assertEquals(listOf(101uL to true, 101uL to false), pinnedChanges.toList())
    }

    @Test
    fun categoryChangeMovesBookToNewColoredShelfAndClearsOldSlot() {
        val categoryChanges = ArrayList<Pair<ULong, Int>>()
        var latestLayout: LibraryShelfLayout? = null
        val bus = LibraryEventBus()
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = sampleBooks,
                    categories = categories(),
                    eventBus = bus,
                    onBookCategoryChanged = { book, newCategoryId ->
                        categoryChanges.add(book.id to newCategoryId)
                    },
                    onShelfLayoutChanged = { layout -> latestLayout = layout },
                    debounceMillis = 0L,
                    surfaceContent = { modifier -> Box(modifier) },
                )
            }
        }

        openBookDetail(101uL, bus)
        composeRule.onNodeWithTag("book_detail_change_category").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("book_detail_category_list")
            .performScrollToNode(hasTestTag("book_category_option_1"))
        composeRule.onNodeWithTag("book_category_option_1").performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()

        // Returns to detail view showing the new 21-category badge.
        composeRule.onNodeWithTag("book_detail_sheet").assertIsDisplayed()
        composeRule.onNodeWithTag("book_detail_category_tag")
            .assertTextContains("文学与小说 · A 区")
        assertEquals(listOf(101uL to 1), categoryChanges.toList())

        composeRule.runOnIdle {
            val layout = latestLayout
            assertNotNull(layout)
            layout!!
            // Old category 13 shelf had book 101 at slot 0 and book 102 at slot 1.
            assertFalse(layout.isSlotOccupied(13, 0))
            val remaining = layout.placementOf(102uL)
            assertNotNull(remaining)
            assertEquals(13, remaining!!.categoryId)
            assertEquals(1, remaining.slotIndex)
            assertNull(layout.shelf(13)!!.spines.firstOrNull { it.book.id == 101uL })

            // New category 1 shelf immediately receives the book with zone A colour.
            val moved = layout.placementOf(101uL)
            assertNotNull(moved)
            moved!!
            assertEquals(1, moved.categoryId)
            assertEquals(1, moved.slotIndex)
            assertEquals("A", moved.zone)
            assertEquals("#D97706", moved.colorHex)
            assertTrue(layout.shelf(1)!!.spines.any { it.book.id == 101uL && it.colorHex == A_COLOR })
            assertEquals(1, moved.book.categoryId)
            assertEquals(1uL, moved.book.shelfId)
        }
    }

    @Test
    fun shelfLayoutModelClearsOldSlotAndAssignsTargetCategoryColor() {
        val allCategories = categories()
        val layout = LibraryShelfLayout.build(sampleBooks, allCategories)
        val before = layout.placementOf(101uL)
        assertNotNull(before)
        assertEquals(13, before!!.categoryId)
        assertEquals(0, before.slotIndex)
        assertEquals("D", before.zone)
        assertEquals("#7C3AED", before.colorHex)
        assertEquals(1, layout.placementOf(102uL)!!.slotIndex)
        assertEquals(0, layout.placementOf(103uL)!!.slotIndex)

        val moved = layout.moveBookCategory(sampleBooks.first(), 1, allCategories)
        assertFalse(moved.isSlotOccupied(13, 0))
        assertTrue(moved.isSlotOccupied(13, 1))
        val movedBook = moved.placementOf(101uL)
        assertNotNull(movedBook)
        assertEquals(1, movedBook!!.categoryId)
        assertEquals(1, movedBook.slotIndex)
        assertEquals("A", movedBook.zone)
        assertEquals("#D97706", movedBook.colorHex)
        assertEquals("文学与小说", moved.shelf(1)!!.category.name)
        assertEquals(2, moved.shelf(1)!!.spines.size)

        val unknownCategory = layout.moveBookCategory(sampleBooks.first(), 999, allCategories)
        assertEquals(layout, unknownCategory)

        // Full target shelf keeps the book in its original shelf rather than dropping it.
        val tiny = LibraryShelfLayout.build(sampleBooks, allCategories, slotCapacity = 1)
        val fullTarget = tiny.moveBookCategory(sampleBooks.first(), 1, allCategories)
        assertEquals(tiny, fullTarget)
        assertEquals(13, fullTarget.placementOf(101uL)!!.categoryId)
    }

    @Test
    fun shelfLayoutHonorsExplicitShelfSlotAndPacksMovedBookIntoOccupiedCell() {
        val allCategories = categories()
        val positioned = listOf(
            sampleBooks[0].copy(shelfSlot = 17),
            sampleBooks[1].copy(shelfSlot = 7),
        )
        val layout = LibraryShelfLayout.build(positioned, allCategories)
        assertEquals(17, layout.placementOf(101uL)!!.slotIndex)
        assertEquals(7, layout.placementOf(102uL)!!.slotIndex)

        val dragged = positioned[0]
        val movedLayout = layout.moveBookToSlot(dragged, 7)
        val moved = movedLayout.placementOf(101uL)!!
        assertEquals(7, moved.slotIndex)
        assertEquals(7, moved.book.shelfSlot)
        val occupant = movedLayout.placementOf(102uL)!!
        assertEquals(7, occupant.slotIndex)
        assertEquals(7, occupant.book.shelfSlot)
        assertEquals(2, movedLayout.shelf(13)!!.slots[7]!!.size)
        assertFalse(movedLayout.isSlotOccupied(13, 17))

        // Out-of-range or unknown moves are no-ops.
        assertEquals(movedLayout, movedLayout.moveBookToSlot(dragged, 225))
        assertEquals(movedLayout, movedLayout.moveBookToSlot(dragged, -1))
        assertEquals(movedLayout, movedLayout.moveBookToSlot(dragged.copy(id = 999uL), 7))

        // An out-of-range stored slot falls back to automatic placement.
        val fallback = LibraryShelfLayout.build(
            listOf(sampleBooks[0].copy(shelfSlot = 999)),
            allCategories,
        )
        assertEquals(0, fallback.placementOf(101uL)!!.slotIndex)
    }

    companion object {
        private const val A_COLOR = "#D97706"
    }
}