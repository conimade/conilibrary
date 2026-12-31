package com.vplib.ui.library3d

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.material3.MaterialTheme
import androidx.compose.ui.Modifier
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.hasTestTag
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollToNode
import androidx.compose.ui.test.performTextInput
import androidx.test.core.app.ApplicationProvider
import com.vplib.data.parser.CategoryClassifier
import com.vplib.data.parser.CategoryRule
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class LibraryScreenTest {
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
        ),
        LibraryBook(
            id = 102uL,
            title = "明朝那些事儿",
            author = "当年明月",
            isbn = "9787505722587",
            categoryId = 2,
        ),
        LibraryBook(
            id = 103uL,
            title = "被讨厌的勇气",
            author = "岸见一郎",
            categoryId = 18,
        ),
    )

    private val sampleNotes = listOf(
        LibraryNote(
            bookId = 103uL,
            selectedText = "课题分离",
            noteText = "阿德勒心理学的核心概念：课题分离与共同体感觉。",
        ),
    )

    @Test
    fun rustCallbackOpensDebouncedServiceDeskAndNavigatesToShelf() {
        val navigations = ArrayList<Pair<ULong, ULong?>>()
        val bus = LibraryEventBus()
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = sampleBooks,
                    notes = sampleNotes,
                    categories = categories(),
                    pinnedBookIds = setOf(102uL),
                    navigator = LibraryNavigator { shelfId, bookId ->
                        navigations.add(shelfId to bookId)
                    },
                    eventBus = bus,
                    debounceMillis = 250L,
                    surfaceContent = { modifier -> Box(modifier) },
                )
            }
        }

        // Central pinned shelf is maintained from pinned ids / isPinned books.
        composeRule.onNodeWithTag("pinned_shelf").assertIsDisplayed()
        composeRule.onNodeWithTag("pinned_shelf_count", useUnmergedTree = true).assertTextContains("1 本")
        composeRule.onNodeWithTag("pinned_book_102", useUnmergedTree = true).assertIsDisplayed()
        composeRule.onNodeWithTag("pinned_shelf_empty", useUnmergedTree = true).assertDoesNotExist()

        // Cold-start buffered callback (before UI is ready) still opens service desk.
        val rustCallback = bus.asRustCallback()
        composeRule.runOnIdle {
            rustCallback.onLandmarkClicked("service_desk")
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("service_desk_dialog")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("service_desk_dialog").assertIsDisplayed()
        composeRule.onNodeWithTag("service_desk_hint").assertIsDisplayed()

        composeRule.onNodeWithTag("service_desk_search_input").performTextInput("Python")
        // Input debounce: immediately after typing, the old empty-query state remains
        // and the pending indicator is shown until the debounce window elapses.
        composeRule.onNodeWithTag("service_desk_pending").assertIsDisplayed()
        composeRule.onNodeWithTag("service_desk_hint").assertIsDisplayed()
        composeRule.onAllNodesWithTag("search_result_101").assertCountEquals(0)

        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("search_result_101")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("search_result_101").assertIsDisplayed()
        composeRule.onNodeWithTag("service_desk_pending").assertDoesNotExist()
        composeRule.onNodeWithTag("service_desk_hint").assertDoesNotExist()

        composeRule.onNodeWithTag("search_result_101").performClick()
        composeRule.waitForIdle()
        composeRule.onAllNodesWithTag("service_desk_dialog").assertCountEquals(0)
        assertEquals(listOf(13uL to 101uL), navigations.toList())

        // The result tap closes the overlay, enters the target L2 shelf and
        // highlights the matching spine without auto-opening book details.
        composeRule.onNodeWithTag("l2_shelf").assertIsDisplayed()
        composeRule.onNodeWithTag("l2_book_highlight_101", useUnmergedTree = true).assertExists()
        composeRule.onAllNodesWithTag("book_detail_sheet").assertCountEquals(0)
        composeRule.onNodeWithTag("l2_book_101")
            .performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("book_detail_sheet").assertIsDisplayed()
    }

    @Test
    fun serviceDeskSearchesByIsbnAndNoteAndFiltersByCategory() {
        val navigations = ArrayList<Pair<ULong, ULong?>>()
        val bus = LibraryEventBus()
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = sampleBooks,
                    notes = sampleNotes,
                    categories = categories(),
                    navigator = LibraryNavigator { shelfId, bookId ->
                        navigations.add(shelfId to bookId)
                    },
                    eventBus = bus,
                    debounceMillis = 0L,
                    surfaceContent = { modifier -> Box(modifier) },
                )
            }
        }

        fun openServiceDesk() {
            // Search results enter the target L2 shelf, so return to L1 first.
            if (composeRule.onAllNodesWithTag("l2_shelf").fetchSemanticsNodes().isNotEmpty()) {
                composeRule.onNodeWithTag("l2_back_button").performClick()
                composeRule.waitForIdle()
            }
            composeRule.runOnIdle { bus.landmarkClicked("service_desk") }
            composeRule.waitUntil(timeoutMillis = 5_000) {
                composeRule.onAllNodesWithTag("service_desk_dialog")
                    .fetchSemanticsNodes().isNotEmpty()
            }
        }

        // ISBN lookup with dashes / spaces normalized.
        openServiceDesk()
        composeRule.onNodeWithTag("service_desk_search_input")
            .performTextInput("978 7-115-42802-8")
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("search_result_101")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onAllNodesWithTag("search_result_102").assertCountEquals(0)
        composeRule.onNodeWithTag("search_result_101").performClick()
        composeRule.waitForIdle()
        composeRule.onAllNodesWithTag("service_desk_dialog").assertCountEquals(0)
        assertEquals(listOf(13uL to 101uL), navigations.toList())

        // Reading-note text search returns the annotated book.
        openServiceDesk()
        composeRule.onNodeWithTag("service_desk_search_input").performTextInput("课题分离")
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("search_result_103")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onAllNodesWithTag("search_result_101").assertCountEquals(0)
        composeRule.onNodeWithTag("search_result_103").performClick()
        composeRule.waitForIdle()
        assertEquals(listOf(13uL to 101uL, 18uL to 103uL), navigations.toList())

        // Category chip filters results to the selected 21-category bucket.
        openServiceDesk()
        composeRule.onNodeWithTag("service_desk_category_18").performClick()
        composeRule.onNodeWithTag("service_desk_search_input").performTextInput("的")
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("search_result_103")
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onAllNodesWithTag("search_result_101").assertCountEquals(0)
        composeRule.onAllNodesWithTag("search_result_102").assertCountEquals(0)
        composeRule.onNodeWithTag("search_result_103").performClick()
        composeRule.waitForIdle()
        assertEquals(
            listOf(13uL to 101uL, 18uL to 103uL, 18uL to 103uL),
            navigations.toList(),
        )
    }

    @Test
    fun categoryIndexShows21StatsFiltersBooksAndNavigates() {
        val navigations = ArrayList<Pair<ULong, ULong?>>()
        val books = listOf(
            LibraryBook(id = 201uL, title = "Kotlin 实战", author = "Dmitry", categoryId = 13),
            LibraryBook(id = 202uL, title = "算法导论", author = "Cormen", categoryId = 13),
            LibraryBook(id = 203uL, title = "活着", author = "余华", categoryId = 1),
            LibraryBook(id = 204uL, title = "内科学", author = "葛均波", categoryId = 17),
        )
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = books,
                    categories = categories(),
                    navigator = LibraryNavigator { shelfId, bookId ->
                        navigations.add(shelfId to bookId)
                    },
                    debounceMillis = 0L,
                    surfaceContent = { modifier -> Box(modifier) },
                )
            }
        }

        composeRule.onNodeWithTag("category_index_button").assertIsDisplayed().performClick()
        composeRule.onNodeWithTag("category_index_sheet").assertIsDisplayed()
        composeRule.onNodeWithTag("category_index_summary")
            .assertTextContains("21 类藏书统计 · 共 4 本")

        composeRule.onNodeWithTag("category_count_1", useUnmergedTree = true)
            .assertTextContains("1 本")
        composeRule.onNodeWithTag("category_index_list")
            .performScrollToNode(hasTestTag("category_row_13"))
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("category_count_13", useUnmergedTree = true)
            .assertTextContains("2 本")
        composeRule.onNodeWithTag("category_row_13")
            .performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("category_filtered_card").assertIsDisplayed()
        composeRule.onNodeWithTag("category_filtered_title", useUnmergedTree = true)
            .assertTextContains("已筛选：计算机与互联网")
        composeRule.onNodeWithTag("category_book_201").assertIsDisplayed()
        composeRule.onNodeWithTag("category_book_202").assertIsDisplayed()
        composeRule.onNodeWithTag("category_book_203").assertDoesNotExist()
        composeRule.onNodeWithTag("category_book_204").assertDoesNotExist()

        composeRule.onNodeWithTag("category_book_201")
            .performSemanticsAction(SemanticsActions.OnClick)
        composeRule.waitForIdle()
        composeRule.onAllNodesWithTag("category_index_sheet").assertCountEquals(0)
        assertEquals(listOf(13uL to 201uL), navigations.toList())
    }

    @Test
    fun settingsDialogShowsUserDataStorageLocations() {
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = sampleBooks,
                    categories = categories(),
                    surfaceContent = { modifier -> Box(modifier) },
                )
            }
        }
        composeRule.onNodeWithTag("settings_button").assertIsDisplayed().performClick()
        composeRule.onNodeWithTag("storage_settings_dialog").assertIsDisplayed()
        composeRule.onNodeWithTag("storage_database").assertIsDisplayed()
        composeRule.onNodeWithTag("storage_books").assertIsDisplayed()
        composeRule.onNodeWithTag("storage_covers").assertIsDisplayed()
        composeRule.onNodeWithTag("storage_settings_close").performClick()
        composeRule.onAllNodesWithTag("storage_settings_dialog").assertCountEquals(0)
    }

    @Test
    fun importFolderButtonIsShownWhenFolderImportIsAvailable() {
        composeRule.setContent {
            MaterialTheme {
                LibraryScreen(
                    books = sampleBooks,
                    categories = categories(),
                    surfaceContent = { modifier -> Box(modifier) },
                    onImportFolder = {},
                    importStatus = "已导入 2 本，跳过重复 1 本",
                )
            }
        }
        composeRule.onNodeWithTag("import_books_button").assertDoesNotExist()
        composeRule.onNodeWithTag("import_folder_button").assertIsDisplayed().performClick()
        composeRule.onNodeWithTag("import_status_text")
            .assertIsDisplayed()
            .assertTextContains("已导入 2 本，跳过重复 1 本")
    }

    @Test
    fun librarySearchMatchesTitleAuthorIsbnNotesAndCategory() {
        val resultsByTitle = LibrarySearch.search(sampleBooks, sampleNotes, "python")
        assertEquals(listOf(101uL), resultsByTitle.map { it.book.id })
        assertTrue(SearchField.TITLE in resultsByTitle.single().matchedFields)

        val byAuthor = LibrarySearch.search(sampleBooks, sampleNotes, "当年明月")
        assertEquals(listOf(102uL), byAuthor.map { it.book.id })
        assertTrue(SearchField.AUTHOR in byAuthor.single().matchedFields)

        val byIsbn = LibrarySearch.search(sampleBooks, sampleNotes, "9787115428028")
        assertEquals(listOf(101uL), byIsbn.map { it.book.id })
        assertTrue(SearchField.ISBN in byIsbn.single().matchedFields)

        val byNote = LibrarySearch.search(sampleBooks, sampleNotes, "课题分离")
        assertEquals(listOf(103uL), byNote.map { it.book.id })
        assertTrue(SearchField.NOTE in byNote.single().matchedFields)
        assertNotNull(byNote.single().noteSnippet)
        assertTrue(byNote.single().noteSnippet!!.contains("课题分离"))

        val filtered = LibrarySearch.search(sampleBooks, sampleNotes, "的", categoryId = 18)
        assertEquals(listOf(103uL), filtered.map { it.book.id })
        assertTrue(LibrarySearch.search(sampleBooks, sampleNotes, "  ").isEmpty())
    }
}
