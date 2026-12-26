package com.vplib.ui.library3d

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SpineTitleOrientationTest {
    @Test
    fun englishTitlesUseRotatedTopToBottomSpineLayout() {
        assertTrue(isEnglishSpineTitle("Harry Potter"))
        assertTrue(isEnglishSpineTitle("The Great Gatsby"))
        assertTrue(isEnglishSpineTitle("Sapiens: A Brief History of Humankind"))
    }

    @Test
    fun chineseMixedAndSymbolOnlyTitlesKeepStackedGlyphLayout() {
        assertFalse(isEnglishSpineTitle("活着"))
        assertFalse(isEnglishSpineTitle("Python编程：从入门到实践"))
        assertFalse(isEnglishSpineTitle("Kotlin 实战"))
        assertFalse(isEnglishSpineTitle("明朝那些事儿"))
        assertFalse(isEnglishSpineTitle("9787505722587"))
        assertFalse(isEnglishSpineTitle(""))
    }
}
