// @author kongweiguang
package com.nndesk.mobile.bridge

import com.nndesk.mobile.bridge.RustCoreMappers.toCoreApp
import com.nndesk.mobile.bridge.RustCoreMappers.toUiApp
import com.nndesk.mobile.bridge.RustCoreMappers.toUiCheck
import com.nndesk.mobile.bridge.RustCoreMappers.toUiGrid
import com.nndesk.mobile.bridge.RustCoreMappers.toUiTunnel
import com.nndesk.mobile.core.MobileAuthKind
import com.nndesk.mobile.core.MobileColorKind
import com.nndesk.mobile.core.MobileException
import com.nndesk.mobile.core.MobileLocalPortCheck
import com.nndesk.mobile.core.MobilePortForwardTunnel
import com.nndesk.mobile.core.MobilePortTunnelState
import com.nndesk.mobile.core.MobileRemoteAppItem
import com.nndesk.mobile.core.MobileTerminalCell
import com.nndesk.mobile.core.MobileTerminalGridSnapshot
import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class RustCoreMappersTest {

    @Test
    fun `resolves auth kind accurately from credential format`() {
        assertEquals(MobileAuthKind.TRUSTED_PEER, RustCoreMappers.resolveAuthKind(""))
        assertEquals(MobileAuthKind.TRUSTED_PEER, RustCoreMappers.resolveAuthKind("   "))
        assertEquals(MobileAuthKind.TEMPORARY_PIN, RustCoreMappers.resolveAuthKind("847291"))
        assertEquals(MobileAuthKind.UNATTENDED_PASSWORD, RustCoreMappers.resolveAuthKind("p@ssw0rd!"))
        assertEquals(MobileAuthKind.UNATTENDED_PASSWORD, RustCoreMappers.resolveAuthKind("12345a"))
    }

    @Test
    fun `preserves explicit auth kind for six digit credentials`() {
        assertEquals(
            MobileAuthKind.UNATTENDED_PASSWORD,
            RustCoreMappers.resolveAuthKind("123456", MobileAuthKind.UNATTENDED_PASSWORD),
        )
        assertEquals(
            MobileAuthKind.TEMPORARY_PIN,
            RustCoreMappers.resolveAuthKind("123456", MobileAuthKind.TEMPORARY_PIN),
        )
    }

    @Test
    fun `unwraps clean Chinese reason from MobileException without reason prefix`() {
        val authErr = MobileException.AuthFailed("临时验证码已过期")
        assertEquals("临时验证码已过期", RustCoreMappers.readableError(authErr))
    }

    @Test
    fun `maps flat Rust terminal cells and flags bitmask into 2D grid snapshot`() {
        val boldUnderlineWide = (1 shl 0) or (1 shl 3) or (1 shl 6)
        val rawCells = listOf(
            MobileTerminalCell(
                text = "好",
                fgKind = MobileColorKind.ANSI16,
                fgAnsiIndex = 2,
                fgR = 0,
                fgG = 0,
                fgB = 0,
                bgKind = MobileColorKind.DEFAULT,
                bgAnsiIndex = 0,
                bgR = 0,
                bgG = 0,
                bgB = 0,
                flagsBitmask = boldUnderlineWide,
            ),
            MobileTerminalCell(
                text = " ",
                fgKind = MobileColorKind.DEFAULT,
                fgAnsiIndex = 0,
                fgR = 0,
                fgG = 0,
                fgB = 0,
                bgKind = MobileColorKind.RGB,
                bgAnsiIndex = 0,
                bgR = 12,
                bgG = 34,
                bgB = 56,
                flagsBitmask = 1 shl 7,
            ),
        )
        val snap = MobileTerminalGridSnapshot(
            sessionId = "s-1",
            rows = 1,
            cols = 2,
            cursorRow = 0,
            cursorCol = 1,
            cursorVisible = true,
            isAlternateScreen = false,
            scrollOffset = 3,
            scrollbackLen = 40,
            title = "pwsh",
            cells = rawCells,
        )

        val uiGrid = snap.toUiGrid()
        assertEquals(1, uiGrid.visibleLines.size)
        assertEquals(2, uiGrid.visibleLines[0].size)

        val c0 = uiGrid.visibleLines[0][0]
        assertEquals("好", c0.text)
        assertEquals(TerminalColorSpec.Ansi(2), c0.fg)
        assertTrue(c0.bold && c0.underline && c0.wide)

        val c1 = uiGrid.visibleLines[0][1]
        assertEquals(TerminalColorSpec.Rgb(12, 34, 56), c1.bg)
        assertTrue(c1.wideSpacer)
    }

    /** 验证终端网格完整保留 `isAlternateScreen` 与非 BMP Emoji / Nerd Font UTF-16 代理对字簇，杜绝单 Char 截断乱码。 */
    @Test
    fun `preserves alternate screen flag and full utf16 surrogate pair glyphs in terminal grid`() {
        val rocket = "\uD83D\uDE80" // 🚀
        val nerdIcon = "\uDB80\uDC01" // U+F0001
        val cell = { text: String, flags: Int ->
            MobileTerminalCell(
                text = text,
                fgKind = MobileColorKind.DEFAULT, fgAnsiIndex = 0, fgR = 0, fgG = 0, fgB = 0,
                bgKind = MobileColorKind.DEFAULT, bgAnsiIndex = 0, bgR = 0, bgG = 0, bgB = 0,
                flagsBitmask = flags,
            )
        }
        val snap = MobileTerminalGridSnapshot(
            sessionId = "vim-1",
            rows = 1,
            cols = 3,
            cursorRow = 0,
            cursorCol = 0,
            cursorVisible = true,
            isAlternateScreen = true,
            scrollOffset = 0,
            scrollbackLen = 0,
            title = "vim",
            cells = listOf(cell(rocket, 1 shl 6), cell("", 1 shl 7), cell(nerdIcon, 0)),
        )
        val grid = snap.toUiGrid()
        assertTrue(grid.isAlternateScreen)
        assertEquals(rocket, grid.visibleLines[0][0].text)
        assertEquals(" ", grid.visibleLines[0][1].text)
        assertEquals(nerdIcon, grid.visibleLines[0][2].text)
    }

    @Test
    fun `maps MobileRemoteAppItem and MobilePortForwardTunnel cleanly between UniFFI and UI`() {
        val coreApp = MobileRemoteAppItem(
            name = "Windows PowerShell",
            executablePath = "C:\\Program Files\\PowerShell\\7\\pwsh.exe",
            iconKey = "terminal",
            args = listOf("-NoLogo"),
        )
        val uiApp = coreApp.toUiApp()
        assertEquals("Windows PowerShell", uiApp.name)
        assertEquals(RemoteAppCategoryUi.TERMINAL, uiApp.category)
        assertEquals(listOf("-NoLogo"), uiApp.toCoreApp().args)

        val check = MobileLocalPortCheck(
            requestedPort = 22,
            available = false,
            suggestedPort = 10022,
            reason = "特权端口受限",
        ).toUiCheck()
        assertEquals(10022, check.suggestedPort)

        val tunnel = MobilePortForwardTunnel(
            ruleId = "r-1",
            name = "Web 5173",
            bindHost = "127.0.0.1",
            localPort = 5173,
            remoteHost = "127.0.0.1",
            remotePort = 5173,
            enabled = true,
            state = MobilePortTunnelState.LISTENING,
            activeConnections = 2,
            totalConnections = 9L,
            bytesTx = 1024L,
            bytesRx = 4096L,
            localUrlHint = "http://127.0.0.1:5173",
            lastError = null,
        ).toUiTunnel()
        assertEquals(PortTunnelStateUi.LISTENING, tunnel.state)
        assertTrue(tunnel.supportsBrowserPreview)
        assertEquals("http://127.0.0.1:5173", tunnel.browserPreviewUrl)
    }

    @Test
    fun accountStateUi_preservesCoreSyncSummaryAndDetectsLegacyServerMode() {
        val legacy = AccountStateUi(
            loggedIn = true,
            serverUrl = "http://47.95.236.2:18080",
            username = "kong",
            syncedDeviceCount = 4,
            syncSummary = "已同步 4 台电脑 · 兼容旧服只读列表",
        )
        assertTrue(legacy.isLegacyServerMode)
        assertEquals("已同步 4 台电脑 · 兼容旧服只读列表", legacy.displaySyncStatusLine)

        val ready = AccountStateUi(
            loggedIn = true,
            serverUrl = "http://47.95.236.2:18080",
            username = "kong",
            syncedDeviceCount = 4,
            syncSummary = "已同步 4 台电脑 · 同账号免密已就绪",
        )
        assertEquals(false, ready.isLegacyServerMode)
        assertEquals("已同步 4 台电脑 · 同账号免密已就绪", ready.displaySyncStatusLine)
    }
}
