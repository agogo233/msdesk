// @author kongweiguang
package com.nndesk.mobile.bridge

import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class AppsAndPortForwardBridgeTest {
    /** 旧请求在断线时结束，也要保留下一次上线刷新的机会。 */
    @Test
    fun `catalog refresh waits for pending work and does not spin after failure`() {
        val initial = DeviceAppsSectionUi()
        assertTrue(initial.needsAutomaticRefresh(false))
        assertFalse(initial.copy(loading = true).needsAutomaticRefresh(true))
        val failed = initial.copy(errorMessage = "offline")
        assertFalse(failed.needsAutomaticRefresh(false))
        assertTrue(failed.needsAutomaticRefresh(true))
        assertFalse(initial.copy(hasLoadedOnce = true).needsAutomaticRefresh(false))
        assertTrue(initial.copy(hasLoadedOnce = true).needsAutomaticRefresh(true))
    }


    @Test
    fun `port forward presets cover all 7 quick templates and map SSH 22 to 10022`() {
        val labels = PortForwardPresetUi.DEFAULT_PRESETS.map { it.label }
        assertEquals(
            listOf(
                "Web 5173",
                "Web 8080",
                "Web 3000",
                "SSH 22",
                "RDP 3389",
                "MySQL 3306",
                "Redis 6379",
            ),
            labels,
        )
        val sshPreset = PortForwardPresetUi.DEFAULT_PRESETS.first { it.remotePort == 22 }
        assertEquals(10022, sshPreset.suggestedLocalPort)
        assertFalse(sshPreset.isWebHttp)
    }

    @Test
    fun `port forward controller rejects privileged or conflicting ports and suggests free port`() {
        val ctrl = FakePortForwardController()

        // <1024 特权端口预检返回不可用并自动推荐 10022
        val sshCheck = ctrl.checkLocalPort(22)
        assertFalse(sshCheck.available)
        assertEquals(10022, sshCheck.suggestedPort)

        // 添加 Web 5173 映射成功，支持浏览器预览与复制完整 URL
        ctrl.addTunnel(name = "前端调试", localPort = 5173, remoteHost = "127.0.0.1", remotePort = 5173)
        assertEquals(1, ctrl.state.value.tunnels.size)
        val webTunnel = ctrl.state.value.tunnels.first()
        assertTrue(webTunnel.supportsBrowserPreview)
        assertEquals("http://127.0.0.1:5173", webTunnel.browserPreviewUrl)

        ctrl.copyLocalAddress(webTunnel)
        assertEquals("http://127.0.0.1:5173", ctrl.lastCopiedText)
        ctrl.openInBrowser(webTunnel)
        assertEquals("http://127.0.0.1:5173", ctrl.lastOpenedBrowserUrl)

        // 再次绑定同一 5173 端口触发冲突拦截并推荐 5174
        ctrl.addTunnel(name = "冲突测试", localPort = 5173, remoteHost = "127.0.0.1", remotePort = 8080)
        assertEquals(1, ctrl.state.value.tunnels.size)
        assertEquals(5174, ctrl.state.value.lastPortCheck?.suggestedPort)

        // 移除隧道后 5173 立即恢复可用
        ctrl.removeTunnel(webTunnel.ruleId)
        assertTrue(ctrl.state.value.tunnels.isEmpty())
        assertTrue(ctrl.checkLocalPort(5173).available)
    }

    @Test
    fun `remote app classification and custom-first deduplication work accurately`() {
        assertEquals(
            RemoteAppCategoryUi.BROWSER,
            classifyRemoteApp(null, "Microsoft Edge", "C:\\Program Files\\Edge\\msedge.exe"),
        )
        assertEquals(
            RemoteAppCategoryUi.TERMINAL,
            classifyRemoteApp("terminal", "PowerShell 7", "C:\\Program Files\\PowerShell\\7\\pwsh.exe"),
        )
        assertEquals(
            RemoteAppCategoryUi.CODE_IDE,
            classifyRemoteApp(null, "Visual Studio Code", "D:\\Apps\\Code.exe"),
        )
        assertEquals(
            RemoteAppCategoryUi.GAME,
            classifyRemoteApp(null, "Steam", "D:\\Steam\\steam.exe"),
        )

        val section = DeviceAppsSectionUi(
            remoteApps = listOf(
                RemoteAppItemUi("VS Code", "D:\\Apps\\Code.exe", "code"),
                RemoteAppItemUi("资源管理器", "C:\\Windows\\explorer.exe", "explorer"),
            ),
            customApps = listOf(
                RemoteAppItemUi("我的编辑器", "d:\\apps\\code.exe", isCustom = true),
            ),
        )
        assertEquals(2, section.mergedApps.size)
        assertEquals("我的编辑器", section.mergedApps.first().name)
        assertTrue(section.mergedApps.first().isCustom)
    }

    @Test
    fun `console bridge refreshes remote apps and manages custom launch shortcuts`() {
        val bridge = FakeConsoleBridge()
        val onlineHost = bridge.state.value.devices.first { it.reachability == DeviceReachability.ONLINE }
        val epKey = onlineHost.endpointId.lowercase()

        bridge.refreshRemoteApps(onlineHost)
        val loaded = bridge.state.value.deviceApps[epKey]
        assertTrue(loaded?.hasLoadedOnce == true)
        assertTrue(loaded?.remoteApps?.isNotEmpty() == true)

        bridge.addCustomRemoteApp(
            endpointId = onlineHost.endpointId,
            name = "记事本",
            executablePath = "C:\\Windows\\notepad.exe",
            args = listOf("README.md"),
        )
        val withCustom = bridge.state.value.deviceApps[epKey]
        assertEquals("记事本", withCustom?.customApps?.firstOrNull()?.name)

        bridge.removeCustomRemoteApp(onlineHost.endpointId, "c:\\windows\\notepad.exe")
        assertNull(bridge.state.value.deviceApps[epKey]?.customApps?.firstOrNull())
    }
}
