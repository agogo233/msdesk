// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UniformTypeIdentifiers

/// 双向 `64KiB` 流式文件浏览与传输顶层视图（`FileTransferView`）：
/// - 同时兼容主控台独立全屏页（`inSessionDrawer == false`）与远控会话右侧 `380pt` 半模态抽屉（`inSessionDrawer == true`）；
/// - 集成系统原生 `.fileImporter`（底层由 `SecurityScopedFileStreamer` 执行安全作用域 `64KiB` 流式暂存上传）；
/// - 底部常驻实时传输队列摘要栏 + `+ 上传文件` 唯一实心苹果蓝主操作按钮。
@MainActor
public struct FileTransferView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: FileTransferStore
    public let inSessionDrawer: Bool
    public let onBack: () -> Void

    @State private var showQueueSheet: Bool = false
    @State private var showFileImporter: Bool = false
    @State private var showCreateFolderAlert: Bool = false
    @State private var newFolderDraft: String = ""
    @State private var localValidationError: String?

    public init(
        store: FileTransferStore,
        inSessionDrawer: Bool = false,
        onBack: @escaping () -> Void
    ) {
        self.store = store
        self.inSessionDrawer = inSessionDrawer
        self.onBack = onBack
    }

    private var canUploadHere: Bool {
        store.isConnected && !store.currentPath.isEmpty
    }

    public var body: some View {
        VStack(spacing: 0) {
            topHeaderBar

            if let err = localValidationError ?? store.errorMessage, !err.isEmpty {
                errorBanner(err)
            }

            RemoteFileBrowserView(
                store: store,
                onRequestCreateFolder: {
                    newFolderDraft = ""
                    localValidationError = nil
                    showCreateFolderAlert = true
                },
                onDownloadEnqueued: {
                    showQueueSheet = true
                }
            )
            .frame(maxWidth: .infinity, maxHeight: .infinity)

            bottomQueueAndUploadBar
        }
        .background(colors.background)
        .sheet(isPresented: $showQueueSheet) {
            TransferQueueSheetView(
                store: store,
                onDismiss: { showQueueSheet = false }
            )
            .presentationDetents([.medium, .large])
            .presentationDragIndicator(.visible)
        }
        .fileImporter(
            isPresented: $showFileImporter,
            allowedContentTypes: [.item],
            allowsMultipleSelection: true
        ) { result in
            switch result {
            case .success(let urls):
                guard !urls.isEmpty else { return }
                showQueueSheet = true
                Task {
                    await store.importAndEnqueueUploads(urls: urls)
                }
            case .failure(let error):
                localValidationError = "选择文件失败：\(error.localizedDescription)"
            }
        }
        .alert("新建远端文件夹", isPresented: $showCreateFolderAlert) {
            TextField("文件夹名称", text: $newFolderDraft)
            Button("取消", role: .cancel) {}
            Button("创建") {
                let trimmed = newFolderDraft.trimmingCharacters(in: .whitespacesAndNewlines)
                let invalid = trimmed.isEmpty
                    || trimmed == "."
                    || trimmed == ".."
                    || trimmed.contains("/")
                    || trimmed.contains("\\")
                if invalid {
                    localValidationError = "请输入合法文件夹名称（不能包含 /、\\ 或 ..）"
                } else {
                    localValidationError = nil
                    Task {
                        _ = await store.createFolder(name: String(trimmed.prefix(64)))
                    }
                }
            }
        }
    }

    // MARK: - 顶部栏与底部常驻队列摘要动作栏

    private var topHeaderBar: some View {
        HStack(spacing: 6) {
            Button {
                if !store.selectedPaths.isEmpty {
                    store.clearSelection()
                } else {
                    onBack()
                }
            } label: {
                Image(systemName: inSessionDrawer ? "xmark" : "chevron.left")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(colors.foreground)
                    .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(inSessionDrawer ? "收起文件传输抽屉" : "返回")

            VStack(alignment: .leading, spacing: 2) {
                Text("文件传输")
                    .font(.system(size: CGFloat(metrics.fontHeading), weight: .semibold))
                    .foregroundStyle(colors.foreground)
                    .lineLimit(1)

                if store.currentPath.isEmpty {
                    Text("请先进入具体磁盘目录后上传文件")
                        .font(.system(size: CGFloat(metrics.fontMicro)))
                        .foregroundStyle(colors.muted)
                        .lineLimit(1)
                }
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                showQueueSheet = true
            } label: {
                HStack(spacing: 4) {
                    Image(systemName: "arrow.up.arrow.down")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(colors.accent)
                    Text("\(store.transfers.count)")
                        .font(.system(size: CGFloat(metrics.monoXs), weight: .semibold, design: .monospaced))
                        .monospacedDigit()
                        .foregroundStyle(colors.foreground)
                }
                .padding(.horizontal, 10)
                .padding(.vertical, 6)
                .background(Capsule(style: .continuous).fill(colors.surface))
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(colors.borderStrong, lineWidth: CGFloat(metrics.hairline))
                )
            }
            .buttonStyle(.plain)
            .padding(.trailing, 12)
            .accessibilityLabel("查看传输队列")
        }
        .frame(height: inSessionDrawer ? 48 : CGFloat(metrics.topBarHeight))
        .background(colors.sidebar)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private var bottomQueueAndUploadBar: some View {
        let activeCount = store.activeTransferCount
        let queueSummaryText: String = {
            if activeCount > 0 {
                let speed = ByteSizeFormatter.format(store.totalBytesPerSec)
                return "↑↓ \(activeCount) 项传输中 · \(speed)/s"
            }
            return "传输队列 (\(store.transfers.count))"
        }()
        let uploadShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)

        return HStack(spacing: 10) {
            Button {
                showQueueSheet = true
            } label: {
                HStack(spacing: 6) {
                    if activeCount > 0 {
                        ProgressView()
                            .tint(colors.accent)
                            .controlSize(.small)
                    } else {
                        Image(systemName: "tray.full")
                            .font(.system(size: 14, weight: .medium))
                            .foregroundStyle(colors.muted)
                    }
                    Text(queueSummaryText)
                        .font(.system(size: CGFloat(metrics.monoXs), weight: .medium, design: .monospaced))
                        .monospacedDigit()
                        .foregroundStyle(colors.foreground)
                        .lineLimit(1)
                        .minimumScaleFactor(0.8)
                }
                .padding(.horizontal, 12)
                .frame(maxWidth: .infinity, minHeight: CGFloat(metrics.minTouchTarget), alignment: .leading)
                .background(uploadShape.fill(colors.surface))
                .overlay(uploadShape.strokeBorder(colors.borderStrong, lineWidth: CGFloat(metrics.hairline)))
            }
            .buttonStyle(.plain)

            Button {
                localValidationError = nil
                showFileImporter = true
            } label: {
                HStack(spacing: 5) {
                    Image(systemName: "plus")
                        .font(.system(size: 14, weight: .bold))
                    Text("上传文件")
                        .font(.system(size: CGFloat(metrics.fontBody), weight: .semibold))
                        .lineLimit(1)
                }
                .foregroundStyle(canUploadHere ? colors.primaryForeground : colors.subtle)
                .padding(.horizontal, 16)
                .frame(minHeight: CGFloat(metrics.minTouchTarget))
                .background(uploadShape.fill(canUploadHere ? colors.accent : colors.hover))
            }
            .buttonStyle(.plain)
            .disabled(!canUploadHere)
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 8)
        .background(colors.sidebar)
        .overlay(alignment: .top) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private func errorBanner(_ text: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.circle.fill")
                .font(.system(size: 13))
                .foregroundStyle(colors.danger)
            Text(text)
                .font(.system(size: CGFloat(metrics.fontXs)))
                .foregroundStyle(colors.danger)
                .lineLimit(2)
                .frame(maxWidth: .infinity, alignment: .leading)
            if localValidationError != nil {
                Button {
                    localValidationError = nil
                } label: {
                    Image(systemName: "xmark")
                        .font(.system(size: 11, weight: .bold))
                        .foregroundStyle(colors.muted)
                        .frame(width: 28, height: 28)
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(colors.dangerSoft)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }
}
#endif
