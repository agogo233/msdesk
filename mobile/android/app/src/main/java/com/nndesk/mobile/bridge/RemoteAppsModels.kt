// @author kongweiguang
package com.nndesk.mobile.bridge

import androidx.compose.runtime.Immutable
import com.nndesk.mobile.bridge.RustCoreMappers.toCoreApp
import com.nndesk.mobile.bridge.RustCoreMappers.toUiApp
import com.nndesk.mobile.core.filterRemoteAppsQuery

/**
 * 远端应用分类图标枚举，供设备详情页「快速启动」网格渲染高辨识度主题化矢量图标。
 */
enum class RemoteAppCategoryUi {
    BROWSER,
    TERMINAL,
    CODE_IDE,
    GAME,
    FILE_EXPLORER,
    OFFICE_DOC,
    MEDIA_CREATIVE,
    CHAT_SOCIAL,
    SYSTEM_TOOL,
    GENERIC_APP,
}

/**
 * 被控电脑已安装应用或用户自定义快速启动项模型，对齐 Rust `MobileRemoteAppItem`。
 */
@Immutable
data class RemoteAppItemUi(
    val name: String,
    val executablePath: String,
    val iconKey: String? = null,
    val args: List<String> = emptyList(),
    val isCustom: Boolean = false,
    val englishName: String? = null,
    val isRunning: Boolean = false,
    val windowTitles: List<String> = emptyList(),
) {
    /** 稳定去重键（忽略大小写与首尾空白）。 */
    val stableKey: String
        get() = executablePath.trim().lowercase()

    /**
     * 根据协议 `iconKey`、应用名、英文名与可执行文件名综合推断最贴切的矢量分类图标。
     */
    val category: RemoteAppCategoryUi
        get() = classifyRemoteApp(
            iconKey = iconKey,
            name = name,
            executablePath = executablePath,
            englishName = englishName,
        )
}

/**
 * 单台电脑在设备详情页「快速启动」区块的加载与列表状态。
 */
@Immutable
data class DeviceAppsSectionUi(
    val loading: Boolean = false,
    val hasLoadedOnce: Boolean = false,
    val remoteApps: List<RemoteAppItemUi> = emptyList(),
    val customApps: List<RemoteAppItemUi> = emptyList(),
    val launchingAppKey: String? = null,
    val errorMessage: String? = null,
) {
    /** 重连等待在途请求结束；首次失败保留错误，避免自动重试循环。 */
    fun needsAutomaticRefresh(reconnected: Boolean): Boolean =
        !loading && (reconnected || (!hasLoadedOnce && errorMessage == null))

    /**
     * 合并用户自定义启动项与远端自动发现的已安装应用：
     * 1. 自定义项与远端同名路径重合时，自动合并远端实时 `isRunning / englishName / windowTitles` 元数据；
     * 2. 去重后将「运行中」应用稳定置顶，其余保留原序。
     */
    val mergedApps: List<RemoteAppItemUi>
        get() {
            val remoteByKey = remoteApps.associateBy { it.stableKey }
            val seen = HashSet<String>()
            val result = ArrayList<RemoteAppItemUi>(customApps.size + remoteApps.size)
            for (item in customApps) {
                if (seen.add(item.stableKey)) {
                    val matched = remoteByKey[item.stableKey]
                    result.add(
                        if (matched != null) {
                            item.copy(
                                isRunning = item.isRunning || matched.isRunning,
                                englishName = item.englishName ?: matched.englishName,
                                windowTitles = item.windowTitles.ifEmpty { matched.windowTitles },
                                iconKey = item.iconKey ?: matched.iconKey,
                            )
                        } else {
                            item
                        },
                    )
                }
            }
            for (item in remoteApps) {
                if (seen.add(item.stableKey)) result.add(item)
            }
            return result.sortedByDescending { it.isRunning }
        }
}

/**
 * 过滤并排序快速启动应用列表（支持中文全拼如 `weixin`、首字母如 `wx`、英文名与窗口标题检索并保持运行中置顶）。
 *
 * 设计原因：真机运行时优先调用 Rust `nndesk-domain` 20,924 字多音字拼音引擎（[filterRemoteAppsQuery]），
 * 在纯 JVM 单测或未加载本地 `.so` 时自动平滑降级到轻量本地子串/常用首字母回退，避免 `UnsatisfiedLinkError`。
 */
fun filterQuickLaunchApps(
    apps: List<RemoteAppItemUi>,
    query: String,
    coreFilter: ((List<RemoteAppItemUi>, String) -> List<RemoteAppItemUi>)? = null,
): List<RemoteAppItemUi> {
    val trimmed = query.trim()
    if (trimmed.isEmpty()) return apps.sortedByDescending { it.isRunning }
    val customKeys = apps.filter { it.isCustom }.mapTo(HashSet()) { it.stableKey }
    val matchedByCore = runCatching {
        if (coreFilter != null) {
            coreFilter(apps, trimmed)
        } else {
            filterRemoteAppsQuery(apps.map { it.toCoreApp() }, trimmed)
                .map { item -> item.toUiApp().copy(isCustom = item.executablePath.trim().lowercase() in customKeys) }
        }
    }.getOrNull()
    if (matchedByCore != null) {
        return matchedByCore.sortedByDescending { it.isRunning }
    }
    val needle = trimmed.lowercase().replace(" ", "")
    return apps
        .filter { app -> matchesAppQueryFallback(app, needle) }
        .sortedByDescending { it.isRunning }
}

private fun matchesAppQueryFallback(app: RemoteAppItemUi, needle: String): Boolean {
    val directCandidates = buildList {
        add(app.name)
        app.englishName?.let(::add)
        add(app.executablePath.substringAfterLast('\\').substringAfterLast('/'))
        addAll(app.windowTitles)
    }
    if (directCandidates.any { it.lowercase().replace(" ", "").contains(needle) }) return true
    // 兜底常用中文应用全拼与首字母（无 native .so 的纯 JVM 预览/单测场景）
    val aliases = FALLBACK_CN_ALIASES.entries
        .filter { (cn, _) -> app.name.contains(cn) }
        .flatMap { it.value }
    return aliases.any { it.contains(needle) }
}

private val FALLBACK_CN_ALIASES: Map<String, List<String>> = mapOf(
    "微信" to listOf("weixin", "wx", "wechat"),
    "钉钉" to listOf("dingding", "dd", "dingtalk"),
    "飞书" to listOf("feishu", "fs", "lark"),
    "网易云" to listOf("wangyiyun", "wyy", "cloudmusic"),
    "记事本" to listOf("jishiben", "jsb", "notepad"),
    "浏览器" to listOf("liulanqi", "llq", "browser"),
    "终端" to listOf("zhongduan", "zd", "terminal"),
    "计算器" to listOf("jisuanqi", "jsq", "calc"),
    "任务管理器" to listOf("renwuguanliqi", "rwglq", "taskmgr"),
)

/**
 * 依据 `iconKey`、显示名称与可执行路径后缀推导远端应用视觉分类（纯函数便于单元测试覆盖）。
 */
fun classifyRemoteApp(
    iconKey: String?,
    name: String,
    executablePath: String,
    englishName: String? = null,
): RemoteAppCategoryUi {
    val key = iconKey?.trim()?.lowercase().orEmpty()
    val eng = englishName?.trim()?.lowercase().orEmpty()
    val haystack = "$key ${name.lowercase()} $eng ${executablePath.substringAfterLast('\\').substringAfterLast('/').lowercase()}"

    return when {
        containsAny(haystack, "browser", "edge", "msedge", "chrome", "firefox", "brave", "safari", "arc", "浏览器") ->
            RemoteAppCategoryUi.BROWSER
        containsAny(haystack, "terminal", "pwsh", "powershell", "cmd", "wt.exe", "iterm", "wezterm", "alacritty", "bash", "终端", "命令提示符") ->
            RemoteAppCategoryUi.TERMINAL
        containsAny(haystack, "code", "vscode", "idea", "studio", "clion", "rustrover", "pycharm", "cursor", "zed", "nvim", "git", "docker") ->
            RemoteAppCategoryUi.CODE_IDE
        containsAny(haystack, "game", "steam", "epic", "battle.net", "riot", "wegame", "minecraft", "genshin", "naraka", "warcraft", "mumu", "模拟器", "游戏", "uu") ->
            RemoteAppCategoryUi.GAME
        containsAny(haystack, "explorer", "finder", "nautilus", "dolphin", "everything", "7z", "winrar", "资源管理器", "文件") ->
            RemoteAppCategoryUi.FILE_EXPLORER
        containsAny(haystack, "office", "word", "winword", "excel", "powerpnt", "wps", "notion", "obsidian", "acrobat", "notepad", "记事本", "文档", "表格") ->
            RemoteAppCategoryUi.OFFICE_DOC
        containsAny(haystack, "media", "vlc", "potplayer", "spotify", "music", "obs", "photoshop", "premiere", "blender", "figma", "音乐", "视频", "剪映") ->
            RemoteAppCategoryUi.MEDIA_CREATIVE
        containsAny(haystack, "chat", "wechat", "weixin", "qq", "feishu", "lark", "dingtalk", "slack", "discord", "telegram", "微信", "飞书", "钉钉") ->
            RemoteAppCategoryUi.CHAT_SOCIAL
        containsAny(haystack, "system", "taskmgr", "regedit", "control", "mmc", "settings", "calc", "mspaint", "snipping", "任务管理器", "设置", "计算器", "画图") ->
            RemoteAppCategoryUi.SYSTEM_TOOL
        else -> RemoteAppCategoryUi.GENERIC_APP
    }
}

private fun containsAny(text: String, vararg needles: String): Boolean =
    needles.any { text.contains(it) }
