package com.vplib.ui.reader

import android.content.Context
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.click
import androidx.compose.ui.test.doubleClick
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.longClick
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performTouchInput
import androidx.compose.ui.test.pinch
import androidx.compose.ui.test.swipeLeft
import androidx.compose.ui.test.swipeRight
import androidx.test.core.app.ApplicationProvider
import com.vplib.data.parser.ReaderFontStore
import com.vplib.data.parser.ReaderPage
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35])
class ReaderContentScreenTest {
    @get:Rule
    val composeRule = createComposeRule()

    private val samplePages = listOf(
        ReaderPage(chapterIndex = 0, startCharOffset = 0, chapterTitle = "第一章", text = "第一页正文"),
        ReaderPage(chapterIndex = 1, startCharOffset = 0, chapterTitle = "第二章", text = "第二页正文"),
        ReaderPage(chapterIndex = 1, startCharOffset = 420, chapterTitle = "第二章", text = "第三页正文"),
    )

    @Test
    fun chapterTitleAndTopPaddingAreRemovedFromReaderPage() {
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "测试书",
                    pages = samplePages,
                    pageIndex = 0,
                    loading = false,
                    error = null,
                    onPageChange = {},
                )
            }
        }
        composeRule.onAllNodesWithTag("reader_chapter_title").fetchSemanticsNodes().let {
            assertTrue("chapter title must not be rendered at the top of the page", it.isEmpty())
        }
        val bodyTop = composeRule.onNodeWithTag("reader_page_prose")
            .fetchSemanticsNode().boundsInRoot.top
        assertTrue(
            "body must start below the default one-line top blank space (got $bodyTop)",
            bodyTop >= 20f,
        )
    }

    @Test
    @Config(sdk = [35], qualifiers = "w900dp-h420dp-land")
    fun landscapeTabletShowsDualPageSpreadAndTurnsByTwoPages() {
        var pageIndex by mutableStateOf(0)
        var lastDelta = 0
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "测试书",
                    pages = samplePages,
                    pageIndex = pageIndex,
                    loading = false,
                    error = null,
                    onPageChange = { delta ->
                        lastDelta = delta
                        pageIndex = (pageIndex + delta).coerceIn(0, samplePages.lastIndex)
                    },
                )
            }
        }

        composeRule.onNodeWithTag("reader_spine_gutter").assertIsDisplayed()
        composeRule.onAllNodesWithTag("reader_page_prose").fetchSemanticsNodes().let {
            assertEquals("dual-page spread renders two page columns", 2, it.size)
        }
        assertTrue(
            "footer row must stay hidden by default for immersive reading",
            composeRule.onAllNodesWithTag("reader_page_indicator").fetchSemanticsNodes().isEmpty(),
        )

        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            swipeLeft(startX = width * 0.6f, endX = width * 0.2f, durationMillis = 200)
        }
        composeRule.waitForIdle()
        assertEquals(2, lastDelta)
        assertEquals(2, pageIndex)
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            click(Offset(width * 0.5f, height * 0.5f))
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_settings_menu").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_prev_page").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_page_indicator")
            .assertTextContains("第 3 / 3 页", substring = true)
    }

    @Test
    fun centerMenuExpandsBookIndexAndJumpsToChapter() {
        var pageIndex by mutableStateOf(0)
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "测试书",
                    pages = samplePages,
                    pageIndex = pageIndex,
                    loading = false,
                    error = null,
                    onPageChange = { delta ->
                        pageIndex = (pageIndex + delta).coerceIn(0, samplePages.lastIndex)
                    },
                )
            }
        }

        assertTrue(
            "footer row must stay hidden until the index panel opens",
            composeRule.onAllNodesWithTag("reader_page_indicator").fetchSemanticsNodes().isEmpty(),
        )
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            click(Offset(width * 0.5f, height * 0.5f))
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_settings_menu").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_page_indicator")
            .assertTextContains("第 1 / 3 页 · 本章 1 / 1 页")
        composeRule.onNodeWithTag("reader_index_title").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_index_list").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_index_entry_0").assertIsDisplayed()
        composeRule.onAllNodesWithTag("reader_settings_title").fetchSemanticsNodes().let {
            assertTrue(it.isEmpty())
        }

        // Gear at top-right of the index opens the typography settings page.
        composeRule.onNodeWithTag("reader_settings_gear").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_settings_gear").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_settings_title").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_settings_title").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_font_size_up").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_settings_tab_import_font").performClick()
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reader_import_font").assertIsDisplayed()
        composeRule.onNodeWithTag("reader_settings_tab_typography").performClick()
        composeRule.waitForIdle()
        composeRule.onAllNodesWithTag("reader_index_list").fetchSemanticsNodes().let {
            assertTrue(it.isEmpty())
        }

        // Back returns to the index; tapping a chapter jumps to its first page.
        composeRule.onNodeWithTag("reader_settings_back").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_index_list").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_index_entry_1").performClick()
        composeRule.waitForIdle()

        assertEquals(1, pageIndex)
        composeRule.onAllNodesWithTag("reader_settings_menu").fetchSemanticsNodes().let {
            assertTrue(it.isEmpty())
        }
        assertTrue(
            "footer row hides again after the index panel closes",
            composeRule.onAllNodesWithTag("reader_page_indicator").fetchSemanticsNodes().isEmpty(),
        )
    }

    @Test
    fun pinchZoomsReaderCanvasAndDoubleTapResets() {
        var pageIndex by mutableStateOf(0)
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "测试书",
                    pages = samplePages,
                    pageIndex = pageIndex,
                    loading = false,
                    error = null,
                    onPageChange = { delta ->
                        pageIndex = (pageIndex + delta).coerceIn(0, samplePages.lastIndex)
                    },
                )
            }
        }
        composeRule.onNodeWithTag("reader_zoom_hint").assertDoesNotExist()

        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            pinch(
                start0 = Offset(width * 0.4f, height * 0.5f),
                end0 = Offset(width * 0.2f, height * 0.5f),
                start1 = Offset(width * 0.6f, height * 0.5f),
                end1 = Offset(width * 0.8f, height * 0.5f),
                durationMillis = 300,
            )
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reader_zoom_hint").assertIsDisplayed()

        // While zoomed, a single-finger horizontal drag pans the canvas
        // instead of turning the page.
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            swipeLeft(startX = width * 0.6f, endX = width * 0.2f, durationMillis = 200)
        }
        composeRule.waitForIdle()
        assertEquals(0, pageIndex)

        // Double tap returns the zoomed page canvas to normal.
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            doubleClick(Offset(width * 0.5f, height * 0.5f))
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("reader_zoom_hint").assertDoesNotExist()

        // Normal page swipe still turns pages after resetting zoom.
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            swipeLeft(startX = width * 0.5f, endX = width * 0.2f, durationMillis = 200)
        }
        composeRule.waitForIdle()
        assertEquals(1, pageIndex)
    }

    @Test
    fun clampReaderPanKeepsZoomedCanvasCoveringViewport() {
        val clamped = clampReaderPan(Offset(120f, -50f), 2f, 400f, 300f)
        assertEquals(0f, clamped.x, 0.001f)
        assertEquals(-50f, clamped.y, 0.001f)
        val far = clampReaderPan(Offset(-2000f, 2000f), 2f, 400f, 300f)
        assertEquals(-400f, far.x, 0.001f)
        assertEquals(0f, far.y, 0.001f)
        assertEquals(Offset.Zero, clampReaderPan(Offset(-20f, 30f), 1f, 400f, 300f))
    }

    @Test
    fun bodyHorizontalSwipesTurnPages() {
        var pageIndex by mutableStateOf(1)
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "测试书",
                    pages = samplePages,
                    pageIndex = pageIndex,
                    loading = false,
                    error = null,
                    onPageChange = { delta ->
                        pageIndex = (pageIndex + delta).coerceIn(0, samplePages.lastIndex)
                    },
                )
            }
        }

        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            swipeLeft(startX = width * 0.5f, endX = width * 0.2f, durationMillis = 200)
        }
        composeRule.waitForIdle()
        assertEquals(2, pageIndex)
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            swipeRight(startX = width * 0.2f, endX = width * 0.6f, durationMillis = 200)
        }
        composeRule.waitForIdle()
        assertEquals(1, pageIndex)
    }

    @Test
    fun longPressOnCodeBlockSelectsWholeCleanedCodeForCopy() {
        val codeBody = "fn main() {\n    println!(\"hi\");\n    let x = 1;\n    let y = 2;\n    return x + y;\n}"
        val codePage = ReaderPage(
            chapterIndex = 0,
            startCharOffset = 40,
            chapterTitle = "第一章",
            text = "```rust\n$codeBody\n```",
        )
        var selectedText: String? = null
        var startOffset = -1
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "代码之书",
                    pages = listOf(codePage),
                    pageIndex = 0,
                    loading = false,
                    error = null,
                    onPageChange = {},
                    onTextSelected = { selection ->
                        selectedText = selection.selectedText
                        startOffset = selection.startCharOffset.toInt()
                    },
                )
            }
        }
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            longClick(Offset(width * 0.5f, height * 0.45f))
        }
        composeRule.waitForIdle()
        assertNotNull("long press inside code block must notify selection", selectedText)
        assertEquals(codeBody, selectedText)
        assertEquals(40 + "```rust\n".length, startOffset)
    }

    @Test
    fun rightEdgeSwipeLeftExitsReader() {
        var exitCount by mutableStateOf(0)
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "测试书",
                    pages = samplePages,
                    pageIndex = 1,
                    loading = false,
                    error = null,
                    onPageChange = {},
                    onExitReader = { exitCount += 1 },
                )
            }
        }

        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            swipeLeft(startX = width - 1f, endX = width * 0.4f, durationMillis = 200)
        }
        composeRule.waitForIdle()
        assertEquals(1, exitCount)
    }

    @Test
    fun settingsSwitchesPersistCodeWrapAndLineNumberToggles() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(ReaderFontStore.PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().clear().commit()
        try {
            composeRule.setContent {
                MaterialTheme {
                    ReaderContentScreen(
                        bookTitle = "测试书",
                        pages = samplePages,
                        pageIndex = 0,
                        loading = false,
                        error = null,
                        onPageChange = {},
                    )
                }
            }
            composeRule.onNodeWithTag("reader_content_page").performTouchInput {
                click(Offset(width * 0.5f, height * 0.5f))
            }
            composeRule.waitUntil(timeoutMillis = 5_000) {
                composeRule.onAllNodesWithTag("reader_settings_gear").fetchSemanticsNodes().isNotEmpty()
            }
            composeRule.onNodeWithTag("reader_settings_gear").performClick()
            composeRule.waitUntil(timeoutMillis = 5_000) {
                composeRule.onAllNodesWithTag("reader_settings_title").fetchSemanticsNodes().isNotEmpty()
            }

            composeRule.onNodeWithTag("reader_settings_tab_import_font").performClick()
            composeRule.waitForIdle()
            composeRule.onNodeWithTag("reader_import_font").assertIsDisplayed()
            composeRule.onNodeWithTag("reader_settings_tab_code").performClick()
            composeRule.waitForIdle()
            composeRule.onNodeWithTag("reader_code_block_wrap_switch").performScrollTo()
            composeRule.onNodeWithTag("reader_code_block_wrap_state").assertTextContains("当前：折行")
            composeRule.onNodeWithTag("reader_code_line_numbers_state").assertTextContains("当前：隐藏")
            composeRule.onNodeWithTag("reader_code_block_wrap_switch").assertIsOn()
            composeRule.onNodeWithTag("reader_code_line_numbers_switch").assertIsOff()

            composeRule.onNodeWithTag("reader_code_block_wrap_switch").performClick()
            composeRule.waitForIdle()
            composeRule.onNodeWithTag("reader_code_block_wrap_state").assertTextContains("当前：横向滚动")
            composeRule.onNodeWithTag("reader_code_block_wrap_switch").assertIsOff()
            assertFalse(prefs.getBoolean(ReaderFontStore.KEY_CODE_BLOCK_WRAP, true))

            composeRule.onNodeWithTag("reader_code_line_numbers_switch").performScrollTo()
            composeRule.onNodeWithTag("reader_code_line_numbers_switch").performClick()
            composeRule.waitForIdle()
            composeRule.onNodeWithTag("reader_code_line_numbers_state").assertTextContains("当前：显示")
            composeRule.onNodeWithTag("reader_code_line_numbers_switch").assertIsOn()
            assertTrue(prefs.getBoolean(ReaderFontStore.KEY_SHOW_CODE_LINE_NUMBERS, false))
        } finally {
            prefs.edit().clear().commit()
        }
    }

    @Test
    fun settingsSubPagesFillFullSettingsPanelHeight() {
        composeRule.setContent {
            MaterialTheme {
                ReaderContentScreen(
                    bookTitle = "测试书",
                    pages = samplePages,
                    pageIndex = 0,
                    loading = false,
                    error = null,
                    onPageChange = {},
                )
            }
        }
        composeRule.onNodeWithTag("reader_content_page").performTouchInput {
            click(Offset(width * 0.5f, height * 0.5f))
        }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_settings_gear").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("reader_settings_gear").performClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("reader_settings_title").fetchSemanticsNodes().isNotEmpty()
        }

        val menuBounds = composeRule.onNodeWithTag("reader_settings_menu").fetchSemanticsNode().boundsInRoot
        val density = composeRule.density.density
        val pages = listOf(
            "typography" to "reader_settings_page_typography",
            "font" to "reader_settings_page_font",
            "import_font" to "reader_settings_page_import_font",
            "code" to "reader_settings_page_code",
            "appearance" to "reader_appearance_panel",
        )
        for ((tab, tag) in pages) {
            composeRule.onNodeWithTag("reader_settings_tab_$tab").performClick()
            composeRule.waitForIdle()
            val bounds = composeRule.onNodeWithTag(tag).fetchSemanticsNode().boundsInRoot
            assertTrue(
                "settings sub-page $tag must stretch to fill the panel (pageHeight=${bounds.height}, panelHeight=${menuBounds.height})",
                bounds.height >= menuBounds.height * 0.5f,
            )
            val bottomGap = menuBounds.bottom - bounds.bottom
            assertTrue(
                "settings sub-page $tag must reach the bottom padding of the panel (gap=$bottomGap px)",
                bottomGap >= 0f && bottomGap <= 26f * density,
            )
        }

        // Appearance page: preview is compact so the controls below can show
        // all presets/textures/sliders without scrolling.
        val appearanceBounds = composeRule.onNodeWithTag("reader_appearance_panel")
            .fetchSemanticsNode().boundsInRoot
        val previewBounds = composeRule.onNodeWithTag("appearance_preview")
            .fetchSemanticsNode().boundsInRoot
        val controlsBounds = composeRule.onNodeWithTag("appearance_controls")
            .fetchSemanticsNode().boundsInRoot
        assertTrue(
            "appearance preview must stay compact (preview=${previewBounds.height}, panel=${appearanceBounds.height})",
            previewBounds.height <= appearanceBounds.height * 0.35f,
        )
        assertTrue(
            "appearance controls must get most of the panel (controls=${controlsBounds.height}, panel=${appearanceBounds.height})",
            controlsBounds.height >= appearanceBounds.height * 0.65f,
        )
    }

    @Test
    fun globalTypographySettingsReloadWhenSwitchingToNewBook() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(ReaderFontStore.PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().clear()
            .putInt(ReaderFontStore.KEY_FONT_SIZE, 23)
            .putString(ReaderFontStore.KEY_FONT_ID, "system:serif")
            .commit()
        try {
            var bookId by mutableStateOf(1uL)
            composeRule.setContent {
                MaterialTheme {
                    ReaderContentScreen(
                        bookTitle = "全局设置测试",
                        pages = samplePages,
                        pageIndex = 0,
                        loading = false,
                        error = null,
                        onPageChange = {},
                        bookId = bookId,
                    )
                }
            }
            composeRule.onNodeWithTag("reader_content_page").performTouchInput {
                click(Offset(width * 0.5f, height * 0.5f))
            }
            composeRule.waitUntil(timeoutMillis = 5_000) {
                composeRule.onAllNodesWithTag("reader_settings_gear").fetchSemanticsNodes().isNotEmpty()
            }
            composeRule.onNodeWithTag("reader_settings_gear").performClick()
            composeRule.waitUntil(timeoutMillis = 5_000) {
                composeRule.onAllNodesWithTag("reader_settings_title").fetchSemanticsNodes().isNotEmpty()
            }
            composeRule.onNodeWithTag("reader_font_size_value").assertTextContains("23sp")

            // Opening another book in the same composition reloads the latest
            // persisted global settings instead of keeping defaults.
            prefs.edit().putInt(ReaderFontStore.KEY_FONT_SIZE, 25).commit()
            bookId = 2uL
            composeRule.waitForIdle()
            composeRule.onNodeWithTag("reader_font_size_value").assertTextContains("25sp")
        } finally {
            prefs.edit().clear().commit()
        }
    }

    @Test
    fun longPressOnCodeBlockStillSelectsCleanedCodeWithNumbersAndNoWrap() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val prefs = context.getSharedPreferences(ReaderFontStore.PREFS_NAME, Context.MODE_PRIVATE)
        prefs.edit().clear()
            .putBoolean(ReaderFontStore.KEY_CODE_BLOCK_WRAP, false)
            .putBoolean(ReaderFontStore.KEY_SHOW_CODE_LINE_NUMBERS, true)
            .commit()
        try {
            val codeBody = "fn main() {\n    println!(\"hi\");\n    let x = 1;\n    let y = 2;\n    return x + y;\n}"
            val codePage = ReaderPage(
                chapterIndex = 0,
                startCharOffset = 40,
                chapterTitle = "第一章",
                text = "```rust\n$codeBody\n```",
            )
            var selectedText: String? = null
            var startOffset = -1
            var endOffset = -1
            composeRule.setContent {
                MaterialTheme {
                    ReaderContentScreen(
                        bookTitle = "代码之书",
                        pages = listOf(codePage),
                        pageIndex = 0,
                        loading = false,
                        error = null,
                        onPageChange = {},
                        onTextSelected = { selection ->
                            selectedText = selection.selectedText
                            startOffset = selection.startCharOffset.toInt()
                            endOffset = selection.endCharOffset.toInt()
                        },
                    )
                }
            }
            composeRule.onNodeWithTag("reader_code_line_numbers").assertIsDisplayed()
            composeRule.onAllNodesWithTag("reader_code_line").fetchSemanticsNodes().let {
                assertEquals(6, it.size)
            }
            composeRule.onNodeWithTag("reader_content_page").performTouchInput {
                longClick(Offset(width * 0.5f, height * 0.45f))
            }
            composeRule.waitForIdle()
            assertNotNull("long press inside code block must notify selection", selectedText)
            assertEquals(codeBody, selectedText)
            assertEquals(40 + "```rust\n".length, startOffset)
            assertEquals(startOffset + codeBody.length, endOffset)
        } finally {
            prefs.edit().clear().commit()
        }
    }
}
