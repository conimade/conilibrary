package com.vplib.ui.library3d

import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class SpineTitleOrientationTest {
    @Test
    fun englishAndMixedTitlesUseRotatedTopToBottomSpineLayout() {
        assertTrue(isRotatedSpineTitle("Harry Potter"))
        assertTrue(isRotatedSpineTitle("The Great Gatsby"))
        assertTrue(isRotatedSpineTitle("Sapiens: A Brief History of Humankind"))
        assertTrue(isRotatedSpineTitle("Python编程：从入门到实践"))
        assertTrue(isRotatedSpineTitle("Kotlin 实战"))
    }

    @Test
    fun chineseAndSymbolOnlyTitlesKeepStackedGlyphLayout() {
        assertFalse(isRotatedSpineTitle("活着"))
        assertFalse(isRotatedSpineTitle("明朝那些事儿"))
        assertFalse(isRotatedSpineTitle("9787505722587"))
        assertFalse(isRotatedSpineTitle(""))
    }
}
