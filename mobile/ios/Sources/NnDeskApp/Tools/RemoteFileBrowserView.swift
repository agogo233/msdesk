// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit

/// 远端电脑目录浏览器主体（`RemoteFileBrowserView`，对齐 `design-mobile.md` §5.2）：
/// - 顶部 `48pt` 面包屑导航栏（返回上级、可点击横向滚动面包屑、新建文件夹、文件夹/盘符置顶排序、静默刷新）；
/// - 列表行最小高 `54pt`，采用中间省略保留扩展名后缀，支持单击下载、长按多选批量下载。
@MainActor
struct RemoteFileBrowserView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable var store: FileTransferStore
    let onRequestCreateFolder: () -> Void
    let onDownloadEnqueued: () -> Void

    private var canNavigateUp: Bool {
        !store.currentPath.isEmpty
    }

    private var selectableFiles: [RemoteFileEntry] {
        store.entries.filter { $0.kind == .file }
    }

    private var isMultiSelectMode: Bool {
        !store.selectedPaths.isEmpty
    }

    var body: some View {
        VStack(spacing: 0) {
            breadcrumbToolbar

            if isMultiSelectMode {
                multiSelectionBar
            }

            if store.entries.isEmpty && !store.isLoadingDir {
                emptyDirectoryView
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            } else {
                ScrollView(.vertical, showsIndicators: true) {
                    LazyVStack(spacing: 0) {
                        ForEach(store.entries) { entry in
                            fileEntryRow(entry)
                            Rectangle()
                                .fill(colors.border)
                                .frame(height: CGFloat(metrics.hairline))
                                .padding(.leading, 54)
                        }
                    }
                    .padding(.vertical, 4)
                }
            }
        }
        .background(colors.background)
    }

    // MARK: - 48pt 路径面包屑导航栏

    private var breadcrumbToolbar: some View {
        HStack(spacing: 0) {
            Button {
                Task { await store.navigateUp() }
            } label: {
                Image(systemName: "arrow.up")
                    .font(.system(size: 16, weight: .semibold))
                    .foregroundStyle(canNavigateUp ? colors.foreground : colors.subtle)
                    .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!canNavigateUp)
            .accessibilityLabel("返回上级目录")

            ScrollViewReader { proxy in
                ScrollView(.horizontal, showsIndicators: false) {
                    HStack(spacing: 4) {
                        ForEach(Array(store.breadcrumbs.enumerated()), id: \.element.id) { idx, crumb in
                            let isLast = idx == store.breadcrumbs.count - 1
                            Button {
                                Task { await store.navigateTo(crumb.targetPath) }
                            } label: {
                                Text(crumb.title)
                                    .font(.system(size: CGFloat(metrics.fontSm), weight: isLast ? .semibold : .regular))
                                    .foregroundStyle(isLast ? colors.foreground : colors.muted)
                                    .lineLimit(1)
                                    .padding(.horizontal, 6)
                                    .padding(.vertical, 6)
                            }
                            .buttonStyle(.plain)
                            .id(crumb.id)

                            if !isLast {
                                Image(systemName: "chevron.right")
                                    .font(.system(size: 11, weight: .semibold))
                                    .foregroundStyle(colors.subtle)
                            }
                        }
                    }
                    .padding(.horizontal, 4)
                }
                .onChange(of: store.breadcrumbs.last?.id) { _, lastId in
                    if let lastId {
                        withAnimation(.easeOut(duration: 0.14)) {
                            proxy.scrollTo(lastId, anchor: .trailing)
                        }
                    }
                }
            }
            .frame(maxWidth: .infinity)

            if canNavigateUp {
                Button(action: onRequestCreateFolder) {
                    Image(systemName: "folder.badge.plus")
                        .font(.system(size: 16, weight: .medium))
                        .foregroundStyle(colors.muted)
                        .frame(width: 44, height: CGFloat(metrics.minTouchTarget))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("新建远端文件夹")
            }

            Menu {
                ForEach(FileSortOrder.allCases, id: \.rawValue) { order in
                    Button {
                        store.setSortOrder(order)
                    } label: {
                        HStack {
                            Text("\(order.displayTitle)（目录置顶）")
                            if store.sortOrder == order {
                                Image(systemName: "checkmark")
                            }
                        }
                    }
                }
            } label: {
                Image(systemName: "arrow.up.arrow.down")
                    .font(.system(size: 15, weight: .medium))
                    .foregroundStyle(colors.muted)
                    .frame(width: 44, height: CGFloat(metrics.minTouchTarget))
                    .contentShape(Rectangle())
            }
            .accessibilityLabel("切换目录排序方式")

            Button {
                Task { await store.refreshDirectory() }
            } label: {
                Group {
                    if store.isLoadingDir {
                        ProgressView()
                            .tint(colors.accent)
                            .controlSize(.small)
                    } else {
                        Image(systemName: "arrow.clockwise")
                            .font(.system(size: 16, weight: .medium))
                            .foregroundStyle(colors.muted)
                    }
                }
                .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(store.isLoadingDir)
            .accessibilityLabel("刷新当前目录")
        }
        .frame(height: CGFloat(metrics.minTouchTarget))
        .background(colors.surfaceSubtle)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    // MARK: - 多选批量下载栏

    private var multiSelectionBar: some View {
        let allSelected = !selectableFiles.isEmpty && store.selectedPaths.count == selectableFiles.count
        let btnShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)

        return HStack(spacing: 8) {
            Text("已选 \(store.selectedPaths.count) 项")
                .font(.system(size: CGFloat(metrics.fontSm), weight: .semibold))
                .foregroundStyle(colors.foreground)
                .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                if allSelected {
                    store.clearSelection()
                } else {
                    for file in selectableFiles where !store.selectedPaths.contains(file.path) {
                        store.toggleSelection(file.path)
                    }
                }
            } label: {
                Text(allSelected ? "取消全选" : "全选")
                    .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                    .foregroundStyle(colors.foreground)
                    .padding(.horizontal, 10)
                    .frame(height: 34)
            }
            .buttonStyle(.plain)

            Button {
                Task {
                    await store.enqueueSelectedDownloads()
                    onDownloadEnqueued()
                }
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "arrow.down.circle.fill")
                        .font(.system(size: 13))
                    Text("批量下载")
                        .font(.system(size: CGFloat(metrics.fontXs), weight: .semibold))
                }
                .foregroundStyle(colors.primaryForeground)
                .padding(.horizontal, 12)
                .frame(height: 34)
                .background(btnShape.fill(colors.accent))
            }
            .buttonStyle(.plain)

            Button {
                store.clearSelection()
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(colors.muted)
                    .frame(width: 36, height: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("退出多选模式")
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 5)
        .background(colors.selected)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    // MARK: - 54pt+ 文件列表行

    private func fileEntryRow(_ entry: RemoteFileEntry) -> some View {
        let isSelected = store.selectedPaths.contains(entry.path)
        let (iconName, iconTint) = resolveEntryIcon(entry)

        return HStack(spacing: 12) {
            ZStack {
                RoundedRectangle(cornerRadius: 8, style: .continuous)
                    .fill(colors.surfaceSubtle)
                    .frame(width: 36, height: 36)
                Image(systemName: iconName)
                    .font(.system(size: 17, weight: .medium))
                    .foregroundStyle(iconTint)
            }

            VStack(alignment: .leading, spacing: 3) {
                Text(entry.name)
                    .font(.system(size: CGFloat(metrics.fontBody), weight: entry.kind.isFolderLike ? .medium : .regular))
                    .foregroundStyle(colors.foreground)
                    .lineLimit(1)
                    .truncationMode(.middle)

                Text(formatEntryMetadata(entry))
                    .font(.system(size: CGFloat(metrics.monoXs), design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(colors.muted)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            if entry.kind.isFolderLike {
                Image(systemName: "chevron.right")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(colors.subtle)
                    .frame(width: 32, height: CGFloat(metrics.minTouchTarget))
            } else if isMultiSelectMode {
                Image(systemName: isSelected ? "checkmark.circle.fill" : "circle")
                    .font(.system(size: 20))
                    .foregroundStyle(isSelected ? colors.accent : colors.borderStrong)
                    .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
            } else {
                Button {
                    UIImpactFeedbackGenerator(style: .light).impactOccurred()
                    Task {
                        if await store.enqueueDownload(entry) != nil {
                            onDownloadEnqueued()
                        }
                    }
                } label: {
                    Image(systemName: "arrow.down.to.line")
                        .font(.system(size: 16, weight: .semibold))
                        .foregroundStyle(colors.accent)
                        .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("下载 \(entry.name)")
            }
        }
        .padding(.leading, 14)
        .padding(.trailing, 8)
        .frame(minHeight: 54)
        .background(isSelected ? colors.selected.opacity(0.65) : colors.background)
        .contentShape(Rectangle())
        .onTapGesture {
            if entry.kind.isFolderLike {
                Task { await store.navigateTo(entry.path) }
            } else if isMultiSelectMode {
                store.toggleSelection(entry.path)
            } else {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                Task {
                    if await store.enqueueDownload(entry) != nil {
                        onDownloadEnqueued()
                    }
                }
            }
        }
        .onLongPressGesture(minimumDuration: 0.4) {
            guard entry.kind == .file else { return }
            UIImpactFeedbackGenerator(style: .medium).impactOccurred()
            store.toggleSelection(entry.path)
        }
    }

    private var emptyDirectoryView: some View {
        VStack(spacing: 10) {
            Image(systemName: store.currentPath.isEmpty ? "externaldrive" : "folder")
                .font(.system(size: 30, weight: .light))
                .foregroundStyle(colors.subtle)
            Text(store.currentPath.isEmpty ? "正在读取远端磁盘列表或暂无可访问盘符" : "当前文件夹为空")
                .font(.system(size: CGFloat(metrics.fontSm)))
                .foregroundStyle(colors.muted)
        }
        .padding(24)
    }

    private func resolveEntryIcon(_ entry: RemoteFileEntry) -> (String, Color) {
        switch entry.kind {
        case .drive:
            return ("internaldrive.fill", colors.accent)
        case .directory:
            return ("folder.fill", colors.warning)
        case .file:
            let ext = (entry.name as NSString).pathExtension.lowercased()
            if ["png", "jpg", "jpeg", "webp", "gif", "heic", "svg"].contains(ext) {
                return ("photo", colors.appTileMedia)
            }
            if ["zip", "7z", "rar", "tar", "gz", "xz"].contains(ext) {
                return ("doc.zipper", colors.appTileExplorer)
            }
            if ["mp4", "mkv", "mov", "mp3", "wav", "flac"].contains(ext) {
                return ("play.rectangle", colors.appTileGame)
            }
            if ["rs", "swift", "kt", "py", "ts", "js", "json", "toml", "md", "sh"].contains(ext) {
                return ("chevron.left.forwardslash.chevron.right", colors.appTileCode)
            }
            return ("doc.text", colors.muted)
        }
    }

    private func formatEntryMetadata(_ entry: RemoteFileEntry) -> String {
        switch entry.kind {
        case .drive:
            return entry.sizeBytes > 0 ? "磁盘分区 · \(ByteSizeFormatter.format(entry.sizeBytes))" : "磁盘分区"
        case .directory:
            return entry.modifiedUnixSecs > 0 ? "文件夹 · \(Self.formatTimestamp(entry.modifiedUnixSecs))" : "文件夹"
        case .file:
            let sizeStr = ByteSizeFormatter.format(entry.sizeBytes)
            guard entry.modifiedUnixSecs > 0 else { return sizeStr }
            return "\(sizeStr) · \(Self.formatTimestamp(entry.modifiedUnixSecs))"
        }
    }

    /// 复用单个主线程 `DateFormatter`，避免滚动长目录时每行重复构造成本高昂的日期格式化器。
    private static let timestampFormatter: DateFormatter = {
        let formatter = DateFormatter()
        formatter.dateFormat = "yyyy-MM-dd HH:mm"
        return formatter
    }()

    private static func formatTimestamp(_ unixSecs: Int64) -> String {
        let date = Date(timeIntervalSince1970: TimeInterval(unixSecs))
        return timestampFormatter.string(from: date)
    }
}
#endif
