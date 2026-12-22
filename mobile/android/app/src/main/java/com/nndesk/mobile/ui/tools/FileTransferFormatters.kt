// @author kongweiguang
package com.nndesk.mobile.ui.tools

import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter
import java.util.Locale

private const val BYTES_PER_KIB: Double = 1024.0
private const val BYTES_PER_MIB: Double = 1024.0 * 1024.0
private const val BYTES_PER_GIB: Double = 1024.0 * 1024.0 * 1024.0
private const val BYTES_PER_TIB: Double = 1024.0 * 1024.0 * 1024.0 * 1024.0

private val MODIFIED_TIME_FORMATTER: DateTimeFormatter =
    DateTimeFormatter.ofPattern("yyyy-MM-dd HH:mm", Locale.US)

/** 远端路径面包屑单节模型，点击任意层级可直达对应 `targetPath`（根级 `""` 代表「此电脑」）。 */
data class BreadcrumbSegment(
    val label: String,
    val targetPath: String,
    val isRoot: Boolean = false,
)

/** 远端目录排序字段枚举。 */
enum class RemoteFileSortField(val label: String) {
    NAME("按名称"),
    MODIFIED_TIME("按修改时间"),
    SIZE("按大小"),
}

/** 排序升降序枚举。 */
enum class RemoteFileSortOrder {
    ASC,
    DESC,
}

/** 文件传输异常细化分类，驱动差异化中文恢复建议与按钮动作。 */
enum class TransferFailureKind {
    PERMISSION_DENIED,
    DISK_FULL,
    NETWORK_INTERRUPTED,
    INTEGRITY_MISMATCH,
    CANCELLED,
    OTHER,
}

/** 远端文件视觉分类，驱动列表左侧差异化几何语义图标（对齐 `design-mobile.md` §5.2）。 */
enum class RemoteFileVisualCategory {
    DRIVE,
    DIRECTORY,
    IMAGE,
    VIDEO,
    AUDIO,
    ARCHIVE,
    CODE,
    DOCUMENT,
    BINARY,
}

/** 结构化的传输异常诊断结果，避免向用户直接暴露生硬底层错误码。 */
data class TransferErrorDiagnosis(
    val kind: TransferFailureKind,
    val summary: String,
    val suggestion: String,
    val canRetry: Boolean,
    val suggestRepickLocation: Boolean = false,
)

/**
 * 将文件字节大小格式化为紧凑可读文本（对齐桌面端 `B / KB / MB / GB / TB` 精度规范）。
 */
fun formatFileSize(bytes: Long): String {
    val safeBytes = bytes.coerceAtLeast(0L)
    val value = safeBytes.toDouble()
    return when {
        value >= BYTES_PER_TIB -> String.format(Locale.US, "%.2f TB", value / BYTES_PER_TIB)
        value >= BYTES_PER_GIB -> String.format(Locale.US, "%.2f GB", value / BYTES_PER_GIB)
        value >= BYTES_PER_MIB -> String.format(Locale.US, "%.1f MB", value / BYTES_PER_MIB)
        value >= BYTES_PER_KIB -> String.format(Locale.US, "%.0f KB", value / BYTES_PER_KIB)
        else -> "$safeBytes B"
    }
}

/**
 * 将实时吞吐字节率格式化为紧凑速率文本（如 `24.5 MB/s`、`512 KB/s`）。
 */
fun formatTransferSpeed(bytesPerSec: Long): String {
    val safeBps = bytesPerSec.coerceAtLeast(0L)
    val value = safeBps.toDouble()
    return when {
        value >= BYTES_PER_GIB -> String.format(Locale.US, "%.2f GB/s", value / BYTES_PER_GIB)
        value >= BYTES_PER_MIB -> String.format(Locale.US, "%.1f MB/s", value / BYTES_PER_MIB)
        value >= BYTES_PER_KIB -> String.format(Locale.US, "%.0f KB/s", value / BYTES_PER_KIB)
        else -> "$safeBps B/s"
    }
}

/**
 * 根据剩余字节数与当前实时吞吐率估算剩余耗时（吞吐或剩余为 0 时返回 `null` 不渲染伪造时间）。
 */
fun formatTransferEta(remainingBytes: Long, speedBytesPerSec: Long): String? {
    if (remainingBytes <= 0L || speedBytesPerSec <= 0L) return null
    val totalSecs = (remainingBytes + speedBytesPerSec - 1L) / speedBytesPerSec
    return when {
        totalSecs >= 3600L -> {
            val hours = totalSecs / 3600L
            val minutes = (totalSecs % 3600L) / 60L
            String.format(Locale.US, "剩余 %dh %02dm", hours, minutes)
        }
        totalSecs >= 60L -> {
            val minutes = totalSecs / 60L
            val seconds = totalSecs % 60L
            String.format(Locale.US, "剩余 %dm %02ds", minutes, seconds)
        }
        else -> "剩余 ${totalSecs}s"
    }
}

/**
 * 将 Unix 秒级修改时间戳格式化为本地时区 `yyyy-MM-dd HH:mm`；未知或非正值返回 `--`。
 */
fun formatModifiedTime(
    unixSecs: Long,
    zoneId: ZoneId = ZoneId.systemDefault(),
): String {
    if (unixSecs <= 0L) return "--"
    return runCatching {
        Instant.ofEpochSecond(unixSecs).atZone(zoneId).format(MODIFIED_TIME_FORMATTER)
    }.getOrDefault("--")
}

/**
 * 计算平滑且不越界的传输进度比 `[0f, 1f]`，妥善处理 0 字节空文件边界。
 */
fun computeSmoothProgress(
    transferredBytes: Long,
    totalBytes: Long,
    isCompleted: Boolean,
): Float {
    if (isCompleted) return 1f
    if (totalBytes <= 0L) return 0f
    return (transferredBytes.coerceAtLeast(0L).toDouble() / totalBytes.toDouble())
        .toFloat()
        .coerceIn(0f, 1f)
}

/**
 * 生成紧凑可读的 BLAKE3 完整性校验徽标文案（展示前 8 位十六进制摘要指纹）。
 */
fun formatBlake3BadgeText(
    blake3Hex: String?,
    verified: Boolean,
    isVerifying: Boolean,
): String? {
    if (isVerifying) return "BLAKE3 校验中…"
    if (!verified) return null
    val shortHash = blake3Hex?.trim()?.lowercase(Locale.US)?.take(8)?.takeIf { it.isNotEmpty() }
    return if (shortHash != null) "BLAKE3 · $shortHash" else "BLAKE3 已校验"
}

/**
 * 对超长文件名做 Unicode 安全的中间省略，完整保留尾部扩展名（如 `project_backup…05.tar.gz`）。
 */
fun ellipsizeFileNameMiddle(fileName: String, maxCodePoints: Int = 28): String {
    val clean = fileName.trim()
    val safeMax = maxCodePoints.coerceAtLeast(8)
    val totalCp = clean.codePointCount(0, clean.length)
    if (totalCp <= safeMax) return clean

    val dotIdx = clean.lastIndexOf('.')
    val hasValidExt = dotIdx > 0 && dotIdx < clean.length - 1 && (clean.length - dotIdx) <= 9
    val tailKeepCp = if (hasValidExt) {
        val extCp = clean.codePointCount(dotIdx, clean.length)
        (extCp + 3).coerceAtMost(safeMax / 2)
    } else {
        (safeMax - 1) / 3
    }
    val headKeepCp = (safeMax - 1 - tailKeepCp).coerceAtLeast(2)
    val headEndIdx = clean.offsetByCodePoints(0, headKeepCp)
    val tailStartIdx = clean.offsetByCodePoints(clean.length, -tailKeepCp)
    return "${clean.substring(0, headEndIdx)}…${clean.substring(tailStartIdx)}"
}

/**
 * 根据条目属性与扩展名推导文件视觉分类，供列表图标高辨识度呈现。
 */
fun classifyFileVisualCategory(
    fileName: String,
    isDrive: Boolean,
    isDirectory: Boolean,
): RemoteFileVisualCategory {
    if (isDrive) return RemoteFileVisualCategory.DRIVE
    if (isDirectory) return RemoteFileVisualCategory.DIRECTORY
    val ext = fileName.substringAfterLast('.', missingDelimiterValue = "").lowercase(Locale.US)
    return when (ext) {
        "png", "jpg", "jpeg", "webp", "gif", "bmp", "svg", "heic", "ico" -> RemoteFileVisualCategory.IMAGE
        "mp4", "mkv", "mov", "avi", "webm", "flv" -> RemoteFileVisualCategory.VIDEO
        "mp3", "wav", "flac", "aac", "ogg", "m4a", "opus" -> RemoteFileVisualCategory.AUDIO
        "zip", "7z", "rar", "tar", "gz", "bz2", "xz", "zst", "apk", "iso" -> RemoteFileVisualCategory.ARCHIVE
        "rs", "kt", "kts", "java", "py", "js", "ts", "tsx", "go", "c", "cpp", "h",
        "json", "toml", "yaml", "yml", "xml", "sh", "ps1", "bat", "sql", "html", "css",
        -> RemoteFileVisualCategory.CODE
        "pdf", "doc", "docx", "xls", "xlsx", "ppt", "pptx", "txt", "md", "csv", "log" ->
            RemoteFileVisualCategory.DOCUMENT
        else -> RemoteFileVisualCategory.BINARY
    }
}

/**
 * 将远端 Windows（盘符/UNC）或 macOS/Linux（POSIX `/`）目录路径解析为可逐级点击跳转的面包屑序列。
 *
 * 首节点固定为 `targetPath = ""` 的根入口（默认「此电脑」），用于一键切回盘符与快捷目录总览。
 */
fun parseBreadcrumbs(
    rawPath: String,
    rootLabel: String = "此电脑",
): List<BreadcrumbSegment> {
    val rootSegment = BreadcrumbSegment(label = rootLabel, targetPath = "", isRoot = true)
    val trimmed = rawPath.trim()
    if (trimmed.isEmpty()) return listOf(rootSegment)

    val result = ArrayList<BreadcrumbSegment>(8)
    result.add(rootSegment)

    // 1. Windows UNC 网络共享路径：\\Server\Share\Folder
    if (trimmed.startsWith("\\\\")) {
        val parts = trimmed.removePrefix("\\\\").split('\\', '/').filter { it.isNotEmpty() }
        if (parts.isEmpty()) return result
        if (parts.size == 1) {
            val hostPath = "\\\\${parts[0]}"
            result.add(BreadcrumbSegment(label = hostPath, targetPath = hostPath))
            return result
        }
        var accum = "\\\\${parts[0]}\\${parts[1]}"
        result.add(BreadcrumbSegment(label = accum, targetPath = accum))
        for (i in 2 until parts.size) {
            accum = "$accum\\${parts[i]}"
            result.add(BreadcrumbSegment(label = parts[i], targetPath = accum))
        }
        return result
    }

    // 2. Windows 盘符路径：C:\ 或 C:\Users\kong（兼容斜杠混写）
    if (trimmed.length >= 2 && trimmed[0].isLetter() && trimmed[1] == ':') {
        val drivePrefix = "${trimmed[0].uppercaseChar()}:"
        val driveRootTarget = "$drivePrefix\\"
        result.add(BreadcrumbSegment(label = drivePrefix, targetPath = driveRootTarget))
        val rest = trimmed.substring(2).trim('\\', '/')
        if (rest.isEmpty()) return result
        val parts = rest.split('\\', '/').filter { it.isNotEmpty() }
        var accum = drivePrefix
        for (part in parts) {
            accum = "$accum\\$part"
            result.add(BreadcrumbSegment(label = part, targetPath = accum))
        }
        return result
    }

    // 3. Unix / macOS / Linux POSIX 路径：/ 或 /home/kong
    if (trimmed.startsWith("/")) {
        result.add(BreadcrumbSegment(label = "/", targetPath = "/"))
        val parts = trimmed.trim('/').split('/').filter { it.isNotEmpty() }
        var accum = ""
        for (part in parts) {
            accum = "$accum/$part"
            result.add(BreadcrumbSegment(label = part, targetPath = accum))
        }
        return result
    }

    // 4. 相对或自定义虚拟路径兜底
    val sep = if (trimmed.contains('\\')) '\\' else '/'
    val parts = trimmed.split('\\', '/').filter { it.isNotEmpty() }
    var accum = ""
    for ((idx, part) in parts.withIndex()) {
        accum = if (idx == 0) part else "$accum$sep$part"
        result.add(BreadcrumbSegment(label = part, targetPath = accum))
    }
    return result
}

/**
 * 计算当前路径的「返回上级」目标路径：优先使用服务端返回的 `explicitParent`，否则根据面包屑回退一级。
 *
 * 当已处于「此电脑」根视图（`""`）时返回 `null`（上级按钮禁用）。
 */
fun resolveParentDirectoryPath(
    currentPath: String,
    explicitParent: String? = null,
): String? {
    if (currentPath.isBlank()) return null
    if (!explicitParent.isNullOrBlank()) return explicitParent
    val crumbs = parseBreadcrumbs(currentPath)
    return if (crumbs.size >= 2) crumbs[crumbs.size - 2].targetPath else ""
}

/**
 * 按远端目录自身的路径分隔符风格安全拼接子文件/子目录路径，避免产生混合斜杠或重复斜杠。
 */
fun joinRemoteChildPath(parentDirPath: String, childName: String): String {
    val cleanChild = childName.trim().trim('/', '\\')
    val base = parentDirPath.trim()
    if (base.isEmpty()) return cleanChild
    val useBackslash = base.contains('\\') || (base.length >= 2 && base[1] == ':')
    val sep = if (useBackslash) '\\' else '/'
    val normalizedBase = if (base == "/" || (base.length == 3 && base[1] == ':' && (base[2] == '\\' || base[2] == '/'))) {
        if (useBackslash) "${base.substring(0, 2)}\\" else "/"
    } else {
        base.trimEnd('/', '\\')
    }
    return if (normalizedBase.endsWith(sep)) {
        "$normalizedBase$cleanChild"
    } else {
        "$normalizedBase$sep$cleanChild"
    }
}

/**
 * 对远端目录条目执行「盘符 > 文件夹 > 普通文件」铁律优先排序，同类型内部再按指定字段与升降序排列。
 */
fun <T> sortRemoteEntriesFolderFirst(
    entries: List<T>,
    field: RemoteFileSortField = RemoteFileSortField.NAME,
    order: RemoteFileSortOrder = RemoteFileSortOrder.ASC,
    kindRankSelector: (T) -> Int,
    nameSelector: (T) -> String,
    sizeSelector: (T) -> Long,
    modifiedSelector: (T) -> Long,
): List<T> {
    if (entries.size <= 1) return entries.toList()
    val sign = if (order == RemoteFileSortOrder.ASC) 1 else -1
    return entries.sortedWith { a, b ->
        val rankCmp = kindRankSelector(a).compareTo(kindRankSelector(b))
        if (rankCmp != 0) return@sortedWith rankCmp

        val primaryCmp = when (field) {
            RemoteFileSortField.NAME ->
                nameSelector(a).compareTo(nameSelector(b), ignoreCase = true)
            RemoteFileSortField.SIZE ->
                sizeSelector(a).compareTo(sizeSelector(b))
            RemoteFileSortField.MODIFIED_TIME ->
                modifiedSelector(a).compareTo(modifiedSelector(b))
        } * sign

        if (primaryCmp != 0) {
            primaryCmp
        } else {
            nameSelector(a).compareTo(nameSelector(b), ignoreCase = true)
        }
    }
}

/**
 * 将底层传输异常文本归类为面向用户的中文原因摘要与明确恢复引导（权限拒绝 / 空间不足 / 断网 / 校验不匹配）。
 */
fun classifyTransferError(rawMessage: String?): TransferErrorDiagnosis {
    val msg = rawMessage?.trim().orEmpty()
    val lower = msg.lowercase(Locale.US)
    return when {
        lower.contains("cancel") || msg.contains("取消") -> TransferErrorDiagnosis(
            kind = TransferFailureKind.CANCELLED,
            summary = "已取消传输",
            suggestion = "可随时点击重试重新发起传输",
            canRetry = true,
        )
        lower.contains("permission") ||
            lower.contains("access is denied") ||
            lower.contains("eacces") ||
            lower.contains("eperm") ||
            msg.contains("权限") ||
            msg.contains("拒绝访问") ||
            msg.contains("拒绝接收") -> TransferErrorDiagnosis(
            kind = TransferFailureKind.PERMISSION_DENIED,
            summary = "目录读写权限不足",
            suggestion = "请切换至有写入权限的目录，或重新选择手机保存位置后重试",
            canRetry = true,
            suggestRepickLocation = true,
        )
        lower.contains("no space") ||
            lower.contains("enospc") ||
            lower.contains("disk full") ||
            lower.contains("not enough space") ||
            msg.contains("空间不足") ||
            msg.contains("磁盘已满") -> TransferErrorDiagnosis(
            kind = TransferFailureKind.DISK_FULL,
            summary = "目标存储空间不足",
            suggestion = "请清理手机或远端电脑磁盘空间后点击重试",
            canRetry = true,
        )
        lower.contains("blake3") ||
            lower.contains("integrity") ||
            lower.contains("checksum") ||
            msg.contains("校验") ||
            msg.contains("摘要不匹配") -> TransferErrorDiagnosis(
            kind = TransferFailureKind.INTEGRITY_MISMATCH,
            summary = "BLAKE3 完整性校验未通过",
            suggestion = "文件分块在传输中发生损坏或变更，点击重试将重新校验传输",
            canRetry = true,
        )
        lower.contains("network") ||
            lower.contains("disconnect") ||
            lower.contains("timeout") ||
            lower.contains("timed out") ||
            lower.contains("broken pipe") ||
            lower.contains("connection") ||
            lower.contains("stream") ||
            msg.contains("断线") ||
            msg.contains("中断") ||
            msg.contains("超时") ||
            msg.contains("未连接") -> TransferErrorDiagnosis(
            kind = TransferFailureKind.NETWORK_INTERRUPTED,
            summary = "网络连接中断",
            suggestion = "待网络恢复重连后，点击重试即可继续传输",
            canRetry = true,
        )
        else -> TransferErrorDiagnosis(
            kind = TransferFailureKind.OTHER,
            summary = msg.ifEmpty { "文件传输未完成" },
            suggestion = "请检查远端路径与网络状态后点击重试",
            canRetry = true,
        )
    }
}
