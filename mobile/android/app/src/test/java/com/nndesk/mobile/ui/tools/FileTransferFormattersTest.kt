// @author kongweiguang
package com.nndesk.mobile.ui.tools

import java.time.ZoneOffset
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * 文件大小/吞吐率/ETA 格式化、Windows & POSIX 面包屑路径解析、文件夹优先排序与错误归类单元测试。
 */
class FileTransferFormattersTest {

    /** 验证字节数在 B / KB / MB / GB / TB 各量级与负值边界下的格式化结果。 */
    @Test
    fun formatFileSize_formatsAllUnitsAccurately() {
        assertEquals("0 B", formatFileSize(-12L))
        assertEquals("0 B", formatFileSize(0L))
        assertEquals("512 B", formatFileSize(512L))
        assertEquals("2 KB", formatFileSize(2048L))
        assertEquals("12.5 MB", formatFileSize((12.5 * 1024 * 1024).toLong()))
        assertEquals("2.25 GB", formatFileSize((2.25 * 1024 * 1024 * 1024).toLong()))
    }

    /** 验证实时传输吞吐速率与剩余时间估算文本。 */
    @Test
    fun formatTransferSpeedAndEta_formatsThroughputAndRemainingTime() {
        assertEquals("0 B/s", formatTransferSpeed(0L))
        assertEquals("640 KB/s", formatTransferSpeed(640L * 1024L))
        assertEquals("28.4 MB/s", formatTransferSpeed((28.4 * 1024 * 1024).toLong()))

        assertNull(formatTransferEta(remainingBytes = 0L, speedBytesPerSec = 1024L))
        assertNull(formatTransferEta(remainingBytes = 4096L, speedBytesPerSec = 0L))
        assertEquals("剩余 9s", formatTransferEta(remainingBytes = 9000L, speedBytesPerSec = 1000L))
        assertEquals("剩余 2m 05s", formatTransferEta(remainingBytes = 125_000L, speedBytesPerSec = 1000L))
        assertEquals("剩余 1h 02m", formatTransferEta(remainingBytes = 3_720_000L, speedBytesPerSec = 1000L))
    }

    /** 验证修改时间戳格式化、进度比安全钳制与 BLAKE3 校验徽标文案。 */
    @Test
    fun formatModifiedTimeProgressAndBlake3_handlesEdgeCases() {
        assertEquals("--", formatModifiedTime(0L, ZoneOffset.UTC))
        assertEquals("2025-01-01 00:00", formatModifiedTime(1735689600L, ZoneOffset.UTC))

        assertEquals(0f, computeSmoothProgress(transferredBytes = 0L, totalBytes = 0L, isCompleted = false), 0.001f)
        assertEquals(1f, computeSmoothProgress(transferredBytes = 0L, totalBytes = 0L, isCompleted = true), 0.001f)
        assertEquals(0.5f, computeSmoothProgress(transferredBytes = 50L, totalBytes = 100L, isCompleted = false), 0.001f)

        assertEquals("BLAKE3 校验中…", formatBlake3BadgeText(null, verified = false, isVerifying = true))
        assertEquals("BLAKE3 · a1b2c3d4", formatBlake3BadgeText("A1B2C3D4E5F60011", verified = true, isVerifying = false))
        assertNull(formatBlake3BadgeText("a1b2c3d4", verified = false, isVerifying = false))
    }

    /** 验证 Windows 盘符路径、UNC 共享路径与 Unix 绝对路径的面包屑拆分及上级路径回退。 */
    @Test
    fun parseBreadcrumbsAndParent_supportsWindowsUncAndPosixPaths() {
        val rootCrumbs = parseBreadcrumbs("")
        assertEquals(listOf(BreadcrumbSegment("此电脑", "", isRoot = true)), rootCrumbs)
        assertNull(resolveParentDirectoryPath(""))

        val winCrumbs = parseBreadcrumbs("C:\\Users\\kong\\Downloads")
        assertEquals(
            listOf(
                BreadcrumbSegment("此电脑", "", isRoot = true),
                BreadcrumbSegment("C:", "C:\\"),
                BreadcrumbSegment("Users", "C:\\Users"),
                BreadcrumbSegment("kong", "C:\\Users\\kong"),
                BreadcrumbSegment("Downloads", "C:\\Users\\kong\\Downloads"),
            ),
            winCrumbs,
        )
        assertEquals("C:\\Users\\kong", resolveParentDirectoryPath("C:\\Users\\kong\\Downloads"))
        assertEquals("", resolveParentDirectoryPath("C:\\"))

        val uncCrumbs = parseBreadcrumbs("\\\\NAS\\media\\movies")
        assertEquals(
            listOf(
                BreadcrumbSegment("此电脑", "", isRoot = true),
                BreadcrumbSegment("\\\\NAS\\media", "\\\\NAS\\media"),
                BreadcrumbSegment("movies", "\\\\NAS\\media\\movies"),
            ),
            uncCrumbs,
        )

        val unixCrumbs = parseBreadcrumbs("/home/kong/workspace")
        assertEquals(
            listOf(
                BreadcrumbSegment("此电脑", "", isRoot = true),
                BreadcrumbSegment("/", "/"),
                BreadcrumbSegment("home", "/home"),
                BreadcrumbSegment("kong", "/home/kong"),
                BreadcrumbSegment("workspace", "/home/kong/workspace"),
            ),
            unixCrumbs,
        )
        assertEquals("/home/kong", resolveParentDirectoryPath("/home/kong/workspace"))
        assertEquals("", resolveParentDirectoryPath("/"))

        assertEquals("C:\\Users\\report.pdf", joinRemoteChildPath("C:\\Users\\", "report.pdf"))
        assertEquals("C:\\report.pdf", joinRemoteChildPath("C:\\", "report.pdf"))
        assertEquals("/home/kong/a.txt", joinRemoteChildPath("/home/kong", "a.txt"))
        assertEquals("/a.txt", joinRemoteChildPath("/", "a.txt"))
    }

    /** 验证目录排序在任何字段与升降序下始终保持「盘符 > 文件夹 > 文件」。 */
    @Test
    fun sortRemoteEntriesFolderFirst_keepsDirectoriesBeforeFiles() {
        data class Entry(val kindRank: Int, val name: String, val size: Long, val mtime: Long)

        val raw = listOf(
            Entry(2, "zebra.zip", 9_000L, 100L),
            Entry(1, "docs", 0L, 50L),
            Entry(2, "alpha.txt", 100L, 300L),
            Entry(0, "C:", 0L, 0L),
            Entry(1, "Apps", 0L, 200L),
        )
        val sortedBySizeDesc = sortRemoteEntriesFolderFirst(
            entries = raw,
            field = RemoteFileSortField.SIZE,
            order = RemoteFileSortOrder.DESC,
            kindRankSelector = { it.kindRank },
            nameSelector = { it.name },
            sizeSelector = { it.size },
            modifiedSelector = { it.mtime },
        )
        assertEquals(
            listOf("C:", "Apps", "docs", "zebra.zip", "alpha.txt"),
            sortedBySizeDesc.map { it.name },
        )
    }

    /** 验证权限拒绝、磁盘空间不足、断网中断与 BLAKE3 校验失败均映射为清晰中文诊断。 */
    @Test
    fun classifyTransferError_mapsAllCriticalFailureModesToActionableChinese() {
        val perm = classifyTransferError("Permission denied (os error 13)")
        assertEquals(TransferFailureKind.PERMISSION_DENIED, perm.kind)
        assertTrue(perm.suggestRepickLocation)

        val disk = classifyTransferError("No space left on device (ENOSPC)")
        assertEquals(TransferFailureKind.DISK_FULL, disk.kind)
        assertTrue(disk.canRetry)

        val net = classifyTransferError("QUIC stream connection timed out")
        assertEquals(TransferFailureKind.NETWORK_INTERRUPTED, net.kind)

        val hash = classifyTransferError("BLAKE3 摘要不匹配")
        assertEquals(TransferFailureKind.INTEGRITY_MISMATCH, hash.kind)
    }

    /** 验证超长文件名中间省略严格保留后缀扩展名且文件类型分类准确。 */
    @Test
    fun ellipsizeAndVisualCategory_preservesExtensionAndClassifiesIcons() {
        val shortName = "notes.md"
        assertEquals("notes.md", ellipsizeFileNameMiddle(shortName, maxCodePoints = 20))

        val longName = "database_production_snapshot_2026_12_05.sql"
        val ellipsized = ellipsizeFileNameMiddle(longName, maxCodePoints = 20)
        assertTrue(ellipsized.endsWith(".sql"))
        assertTrue(ellipsized.contains("…"))

        assertEquals(
            RemoteFileVisualCategory.CODE,
            classifyFileVisualCategory("Cargo.toml", isDrive = false, isDirectory = false),
        )
        assertEquals(
            RemoteFileVisualCategory.ARCHIVE,
            classifyFileVisualCategory("release.apk", isDrive = false, isDirectory = false),
        )
        assertEquals(
            RemoteFileVisualCategory.DIRECTORY,
            classifyFileVisualCategory("Downloads", isDrive = false, isDirectory = true),
        )
    }
}
