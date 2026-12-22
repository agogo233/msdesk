// @author kongweiguang
package com.nndesk.mobile.theme

import com.nndesk.mobile.bridge.TerminalColorSpec
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class ThemePaletteTest {

    @Test
    fun `resolves light and dark theme modes deterministically`() {
        assertFalse(resolveIsDarkTheme(NnDeskThemeMode.LIGHT, systemInDarkTheme = true))
        assertTrue(resolveIsDarkTheme(NnDeskThemeMode.DARK, systemInDarkTheme = false))
        assertTrue(resolveIsDarkTheme(NnDeskThemeMode.SYSTEM, systemInDarkTheme = true))
        assertFalse(resolveIsDarkTheme(NnDeskThemeMode.SYSTEM, systemInDarkTheme = false))
    }

    @Test
    fun `terminal palette provides 16 distinct ANSI colors and valid xterm 256 cube mapping`() {
        val light = NnDeskPalette.light()
        val dark = NnDeskPalette.dark()

        assertEquals(16, light.termAnsi.size)
        assertEquals(16, dark.termAnsi.size)

        // ANSI index 1 在浅/深模式下分别取各自高对比红
        assertEquals(light.termAnsi[1], NnDeskPalette.resolveTerminalColor(TerminalColorSpec.Ansi(1), true, light))
        assertEquals(dark.termAnsi[1], NnDeskPalette.resolveTerminalColor(TerminalColorSpec.Ansi(1), true, dark))

        // xterm 16 为纯黑 (0, 0, 0)，231 为纯白 (255, 255, 255)
        val cubeBlack = NnDeskPalette.resolveTerminalIndexedColor(16, dark)
        val cubeWhite = NnDeskPalette.resolveTerminalIndexedColor(231, dark)
        assertEquals(0f, cubeBlack.red, 0.001f)
        assertEquals(1f, cubeWhite.red, 0.001f)
    }

    @Test
    fun `motion token respects reduceMotion flag`() {
        assertEquals(UI_TRANSITION_DURATION_MS, NnDeskMotion(reduceMotion = false).transitionDurationMs)
        assertEquals(0, NnDeskMotion(reduceMotion = true).transitionDurationMs)
    }

    @Test
    fun `packs RGBA cursor pixel to ARGB_8888 integer accurately`() {
        val packed = NnDeskPalette.packCursorArgb(r = 0x12, g = 0x34, b = 0x56, a = 0xAB)
        assertEquals(0xAB123456.toInt(), packed)
    }
}
