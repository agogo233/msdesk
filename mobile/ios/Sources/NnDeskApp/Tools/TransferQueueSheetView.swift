// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import QuickLook
import SwiftUI

/// 实时双向文件传输队列抽屉（`TransferQueueSheetView`，对齐 `design-mobile.md` §5.2）：
/// - 展示 `↑ 上传` / `↓ 下载` 方向标、中间省略文件名、平滑进度条、实时吞吐率 `MB/s` 与预估剩余时间 `ETA`；
/// - 校验通过展示绿色 **`✓ BLAKE3 已校验`** 徽标，下载完成项附系统原生 `ShareLink` 一键导出/分享；
/// - 失败项点击「重试」直接调用 `store.retryTransfer(item.transferId)` **复用原 `TransferId` 衔接 `.nndpart` 真断点续传**；
/// - 进行中任务取消采用行内二次确认，防止误触中断大文件传输。
@MainActor
public struct TransferQueueSheetView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: FileTransferStore
    public let onDismiss: () -> Void

    @State private var confirmingCancelId: String?
    @State private var previewURL: URL?

    public init(
        store: FileTransferStore,
        onDismiss: @escaping () -> Void
    ) {
        self.store = store
        self.onDismiss = onDismiss
    }

    private var hasFinishedItems: Bool {
        store.transfers.contains { $0.state == .completed || $0.state == .cancelled }
    }

    public var body: some View {
        VStack(spacing: 0) {
            headerBar

            Rectangle()
                .fill(colors.border)
                .frame(height: CGFloat(metrics.hairline))

            if let err = store.errorMessage, !err.isEmpty {
                queueErrorBanner(err)
            }

            if store.transfers.isEmpty {
                emptyQueueView
            } else {
                ScrollView(.vertical, showsIndicators: true) {
                    LazyVStack(spacing: 0) {
                        ForEach(store.transfers) { item in
                            taskRow(item)
                            Rectangle()
                                .fill(colors.border)
                                .frame(height: CGFloat(metrics.hairline))
                                .padding(.horizontal, CGFloat(metrics.lg))
                        }
                    }
                    .padding(.vertical, 6)
                }
            }
        }
        .background(colors.surface)
        .quickLookPreview($previewURL)
    }

    private func queueErrorBanner(_ message: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 13))
                .foregroundStyle(colors.danger)
            Text(message)
                .font(.system(size: CGFloat(metrics.fontXs)))
                .foregroundStyle(colors.danger)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.horizontal, CGFloat(metrics.lg))
        .padding(.vertical, 8)
        .background(colors.dangerSoft)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private var headerBar: some View {
        HStack(spacing: 10) {
            Text("传输队列 (\(store.transfers.count))")
                .font(.system(size: CGFloat(metrics.fontHeading), weight: .semibold))
                .foregroundStyle(colors.foreground)
                .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                store.clearCompletedTransfers()
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "trash")
                        .font(.system(size: 13))
                    Text("清空已完成")
                        .font(.system(size: CGFloat(metrics.fontSm), weight: .medium))
                }
                .foregroundStyle(hasFinishedItems ? colors.accent : colors.subtle)
                .padding(.horizontal, 8)
                .frame(minHeight: CGFloat(metrics.minTouchTarget))
            }
            .buttonStyle(.plain)
            .disabled(!hasFinishedItems)

            Button(action: onDismiss) {
                Image(systemName: "xmark.circle.fill")
                    .font(.system(size: 20))
                    .foregroundStyle(colors.muted)
                    .frame(width: 40, height: CGFloat(metrics.minTouchTarget))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("关闭传输队列")
        }
        .padding(.leading, CGFloat(metrics.lg))
        .padding(.trailing, 8)
    }

    private var emptyQueueView: some View {
        VStack(spacing: 8) {
            Image(systemName: "arrow.up.arrow.down.circle")
                .font(.system(size: 32, weight: .light))
                .foregroundStyle(colors.subtle)
            Text("暂无文件传输任务")
                .font(.system(size: CGFloat(metrics.fontBody), weight: .medium))
                .foregroundStyle(colors.foreground)
            Text("单击远端文件下载到本机，或点击右下角「上传文件」批量发送")
                .font(.system(size: CGFloat(metrics.fontXs)))
                .foregroundStyle(colors.muted)
                .multilineTextAlignment(.center)
        }
        .padding(36)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }

    private func taskRow(_ item: FileTransferTaskItem) -> some View {
        let isUpload = item.direction == .upload
        let isConfirmingCancel = confirmingCancelId == item.transferId
        let progress = resolveProgress(for: item)
        let dirShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)

        return VStack(alignment: .leading, spacing: 7) {
            HStack(spacing: 8) {
                HStack(spacing: 2) {
                    Image(systemName: isUpload ? "arrow.up" : "arrow.down")
                        .font(.system(size: 10, weight: .bold))
                    Text(isUpload ? "上传" : "下载")
                        .font(.system(size: CGFloat(metrics.fontMicro), weight: .semibold))
                }
                .foregroundStyle(isUpload ? colors.accent : colors.success)
                .padding(.horizontal, 6)
                .padding(.vertical, 2.5)
                .background(dirShape.fill(isUpload ? colors.accentSoft : colors.surfaceSubtle))
                .overlay(dirShape.strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline)))

                Text(item.fileName)
                    .font(.system(size: CGFloat(metrics.fontBody), weight: .medium))
                    .foregroundStyle(colors.foreground)
                    .lineLimit(1)
                    .truncationMode(.middle)
                    .frame(maxWidth: .infinity, alignment: .leading)

                trailingActionCluster(item: item, isConfirmingCancel: isConfirmingCancel)
            }

            // 平滑进度条
            GeometryReader { barGeo in
                let fillWidth = max(barGeo.size.width * CGFloat(progress), 0)
                ZStack(alignment: .leading) {
                    Capsule(style: .continuous)
                        .fill(colors.hover)
                    Capsule(style: .continuous)
                        .fill(progressColor(for: item.state))
                        .frame(width: fillWidth)
                }
            }
            .frame(height: 5)

            HStack(spacing: 8) {
                Text(statusDetailLine(for: item))
                    .font(.system(size: CGFloat(metrics.monoXs), design: .monospaced))
                    .monospacedDigit()
                    .foregroundStyle(item.state == .failed ? colors.danger : colors.muted)
                    .lineLimit(2)
                    .frame(maxWidth: .infinity, alignment: .leading)

                if item.state == .completed
                    && item.direction == .download
                    && FileManager.default.fileExists(atPath: item.localPath)
                {
                    let fileURL = URL(fileURLWithPath: item.localPath)

                    HStack(spacing: 6) {
                        Button {
                            previewURL = fileURL
                        } label: {
                            HStack(spacing: 3) {
                                Image(systemName: "doc.text.magnifyingglass")
                                    .font(.system(size: 11, weight: .semibold))
                                Text("打开")
                                    .font(.system(size: CGFloat(metrics.fontXs), weight: .semibold))
                            }
                            .foregroundStyle(colors.accent)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .background(Capsule(style: .continuous).fill(colors.accentSoft))
                            .frame(minHeight: 36)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("预览打开 \(item.fileName)")

                        ShareLink(item: fileURL) {
                            HStack(spacing: 3) {
                                Image(systemName: "square.and.arrow.up")
                                    .font(.system(size: 11, weight: .semibold))
                                Text("分享")
                                    .font(.system(size: CGFloat(metrics.fontXs), weight: .semibold))
                            }
                            .foregroundStyle(colors.accent)
                            .padding(.horizontal, 10)
                            .padding(.vertical, 5)
                            .background(Capsule(style: .continuous).fill(colors.accentSoft))
                            .frame(minHeight: 36)
                            .contentShape(Rectangle())
                        }
                        .buttonStyle(.plain)
                        .accessibilityLabel("分享 \(item.fileName)")
                    }
                }
            }
        }
        .padding(.horizontal, CGFloat(metrics.lg))
        .padding(.vertical, 12)
    }

    @ViewBuilder
    private func trailingActionCluster(item: FileTransferTaskItem, isConfirmingCancel: Bool) -> some View {
        let chipShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusSm), style: .continuous)

        if item.state.isActive && isConfirmingCancel {
            HStack(spacing: 6) {
                Button {
                    confirmingCancelId = nil
                } label: {
                    Text("保留")
                        .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                        .foregroundStyle(colors.muted)
                        .padding(.horizontal, 8)
                        .frame(minHeight: 36)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                Button {
                    confirmingCancelId = nil
                    store.cancelTransfer(item.transferId)
                } label: {
                    Text("确认取消")
                        .font(.system(size: CGFloat(metrics.fontXs), weight: .semibold))
                        .foregroundStyle(colors.danger)
                        .padding(.horizontal, 10)
                        .padding(.vertical, 5)
                        .background(chipShape.fill(colors.dangerSoft))
                        .frame(minHeight: 36)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        } else if item.state.isActive && item.state != .verifying {
            Button {
                confirmingCancelId = item.transferId
            } label: {
                Text("取消")
                    .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                    .foregroundStyle(colors.muted)
                    .padding(.horizontal, 10)
                    .frame(minHeight: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else if item.state.canRetry {
            Button {
                Task { await store.retryTransfer(item.transferId) }
            } label: {
                HStack(spacing: 3) {
                    Image(systemName: "arrow.clockwise")
                        .font(.system(size: 11, weight: .semibold))
                    Text("重试续传")
                        .font(.system(size: CGFloat(metrics.fontXs), weight: .semibold))
                }
                .foregroundStyle(colors.accent)
                .padding(.horizontal, 10)
                .padding(.vertical, 5)
                .background(chipShape.fill(colors.accentSoft))
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        } else if item.state == .completed || item.blake3Verified {
            HStack(spacing: 3) {
                Image(systemName: "checkmark.seal.fill")
                    .font(.system(size: 11))
                Text("✓ BLAKE3")
                    .font(.system(size: CGFloat(metrics.monoXs), weight: .semibold, design: .monospaced))
            }
            .foregroundStyle(colors.success)
            .padding(.horizontal, 8)
            .padding(.vertical, 3)
            .background(Capsule(style: .continuous).fill(colors.surfaceSubtle))
            .overlay(Capsule(style: .continuous).strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline)))
        }
    }

    private func resolveProgress(for item: FileTransferTaskItem) -> Float {
        if item.state == .completed { return 1.0 }
        if item.totalBytes > 0 {
            let ratio = Float(Double(item.transferredBytes) / Double(item.totalBytes))
            return min(max(max(ratio, item.progressRatio), 0), 1)
        }
        return min(max(item.progressRatio, 0), 1)
    }

    private func progressColor(for state: FileTransferTaskState) -> Color {
        switch state {
        case .completed: colors.success
        case .failed: colors.danger
        case .cancelled: colors.subtle
        case .queued, .inProgress, .paused, .verifying: colors.accent
        }
    }

    private func statusDetailLine(for item: FileTransferTaskItem) -> String {
        switch item.state {
        case .completed:
            let hashSuffix = item.blake3Hex.map { " · \($0.prefix(8))" } ?? ""
            return "\(ByteSizeFormatter.format(item.totalBytes)) · BLAKE3 完整性校验通过\(hashSuffix)"
        case .verifying:
            return "\(ByteSizeFormatter.format(item.totalBytes)) · 正在核对端到端 BLAKE3 哈希…"
        case .failed:
            let err = item.errorMessage ?? "网络中断或连接断开"
            return "传输中断（已保留续传分片）：\(err)"
        case .cancelled:
            return "已取消（\(ByteSizeFormatter.format(item.transferredBytes)) / \(ByteSizeFormatter.format(item.totalBytes))）"
        case .queued, .inProgress, .paused:
            let transferred = ByteSizeFormatter.format(item.transferredBytes)
            let total = ByteSizeFormatter.format(item.totalBytes)
            let rate = "\(ByteSizeFormatter.format(max(item.bytesPerSec, 0)))/s"
            if let eta = item.estimatedRemainingSecs {
                return "\(transferred) / \(total) · \(rate) · 剩余 \(Self.formatEta(eta))"
            }
            return "\(transferred) / \(total) · \(rate)"
        }
    }

    private static func formatEta(_ secs: Int) -> String {
        if secs < 60 { return "\(max(secs, 1))s" }
        let m = secs / 60
        let s = secs % 60
        return "\(m)m\(s)s"
    }
}
#endif
