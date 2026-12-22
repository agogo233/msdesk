// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import NnDeskIOSPlatform
import SwiftUI
import UIKit

/// 原生多会话持久化远程终端视图（`RemoteTerminalView`，支持独立全屏页与远控会话内覆盖层）：
/// - 顶部最多 5 个持久化命名会话页签（可选 `pwsh / cmd / bash / sh` 新建、重命名、二次确认终止进程、一键粘贴）；
/// - 中部组合 `TerminalCanvasView` 极速等宽字符网格；
/// - 底部组合实心遮罩无残影 `TerminalShortcutBarView` 与 6×10 `TerminalGeekKeyboardView`（支持一键切换系统中文输入法）。
@MainActor
public struct RemoteTerminalView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics
    @Environment(\.nnDeskMotion) private var motion
    @Environment(\.scenePhase) private var scenePhase

    @Bindable public var store: TerminalStore
    public let inSessionOverlay: Bool
    public let onBack: () -> Void

    @State private var renamingTab: TerminalSessionTab?
    @State private var renameDraft: String = ""
    @State private var confirmingKillTab: TerminalSessionTab?
    @State private var localToastMessage: String?

    private static let shellChoices: [(title: String, shell: String?)] = [
        ("默认 Shell", nil),
        ("PowerShell (pwsh)", "pwsh"),
        ("Windows CMD (cmd)", "cmd"),
        ("Bash (bash)", "bash"),
        ("POSIX Shell (sh)", "sh"),
    ]

    public init(
        store: TerminalStore,
        inSessionOverlay: Bool = false,
        onBack: @escaping () -> Void
    ) {
        self.store = store
        self.inSessionOverlay = inSessionOverlay
        self.onBack = onBack
    }

    private var activeTab: TerminalSessionTab? {
        store.sessions.first(where: { $0.sessionId == store.activeSessionId })
            ?? store.sessions.first
    }

    private var isTerminalInputEnabled: Bool {
        store.isConnected && (activeTab?.alive ?? false)
    }

    public var body: some View {
        GeometryReader { proxy in
            let isCompactLandscape = proxy.size.width > proxy.size.height && proxy.size.height < 480

            ZStack(alignment: .bottom) {
                VStack(spacing: 0) {
                    sessionTopBar

                    if let err = store.errorMessage, !err.isEmpty {
                        errorNoticeStrip(err)
                    }

                    ZStack {
                        colors.termBg

                        if store.isConnecting && store.sessions.isEmpty {
                            connectingPlaceholder
                        } else if store.sessions.isEmpty {
                            emptySessionState
                        } else {
                            TerminalCanvasView(
                                store: store,
                                isSessionAlive: activeTab?.alive ?? false,
                                onCopySuccessToast: {
                                    localToastMessage = "已复制选中终端文本"
                                }
                            )
                        }
                    }
                    .frame(maxWidth: .infinity, maxHeight: .infinity)

                    TerminalShortcutBarView(
                        store: store,
                        isEnabled: isTerminalInputEnabled,
                        onToggleKeyboard: {
                            store.keyboardMode = (store.keyboardMode == .hidden) ? .geekBuiltin : .hidden
                        },
                        onSwitchToGeekKeyboard: {
                            store.keyboardMode = .geekBuiltin
                        }
                    )

                    if store.keyboardMode == .geekBuiltin {
                        TerminalGeekKeyboardView(
                            store: store,
                            isEnabled: isTerminalInputEnabled,
                            isCompactLandscape: isCompactLandscape,
                            onSwitchToSystemIme: {
                                store.keyboardMode = .systemIme
                            },
                            onCollapseKeyboard: {
                                store.keyboardMode = .hidden
                            }
                        )
                        .transition(.move(edge: .bottom).combined(with: .opacity))
                    }
                }
                .animation(motion.transitionAnimation, value: store.keyboardMode)

                StableToastBanner(
                    message: localToastMessage,
                    isError: false,
                    onDismiss: { localToastMessage = nil }
                )
                .padding(.bottom, 52)
            }
        }
        .background(colors.sidebar)
        .onChange(of: scenePhase) { _, nextPhase in
            if nextPhase != .active && store.keyboardMode == .systemIme {
                store.setImeMarkedText(nil)
            }
        }
        .alert(
            "重命名终端会话",
            isPresented: Binding(
                get: { renamingTab != nil },
                set: { if !$0 { renamingTab = nil } }
            )
        ) {
            TextField("会话标签名称", text: $renameDraft)
            Button("取消", role: .cancel) {
                renamingTab = nil
            }
            Button("保存") {
                guard let target = renamingTab else { return }
                let clean = String(renameDraft.trimmingCharacters(in: .whitespacesAndNewlines).prefix(32))
                renamingTab = nil
                guard !clean.isEmpty else { return }
                Task {
                    await store.renameSession(target.sessionId, newName: clean)
                }
            }
        }
        .alert(
            "关闭并终止终端会话？",
            isPresented: Binding(
                get: { confirmingKillTab != nil },
                set: { if !$0 { confirmingKillTab = nil } }
            ),
            presenting: confirmingKillTab
        ) { tab in
            Button("保留", role: .cancel) {
                confirmingKillTab = nil
            }
            Button("终止会话", role: .destructive) {
                confirmingKillTab = nil
                Task {
                    await store.killSession(tab.sessionId)
                }
            }
        } message: { tab in
            Text("将终止远端「\(tab.name)」(\(tab.shell)) 进程。若仅想后台保留输出，直接点击左上角返回即可。")
        }
    }

    // MARK: - 顶部 5 会话持久化标签栏

    private var sessionTopBar: some View {
        let canCreateMore = store.sessions.count < 5

        return HStack(spacing: 4) {
            Button(action: onBack) {
                Image(systemName: inSessionOverlay ? "xmark" : "chevron.left")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(colors.foreground)
                    .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(inSessionOverlay ? "关闭终端覆盖层" : "返回")

            ScrollView(.horizontal, showsIndicators: false) {
                HStack(spacing: 6) {
                    ForEach(store.sessions) { tab in
                        sessionTabPill(tab)
                    }
                }
                .padding(.vertical, 4)
            }
            .frame(maxWidth: .infinity)
            .clipped()

            Menu {
                ForEach(Self.shellChoices, id: \.title) { choice in
                    Button(choice.title) {
                        let nextIndex = store.sessions.count + 1
                        let title = choice.shell.map { "\($0) #\(nextIndex)" } ?? "终端 #\(nextIndex)"
                        Task {
                            await store.createSession(name: title, shell: choice.shell)
                        }
                    }
                }
            } label: {
                Image(systemName: "plus.circle")
                    .font(.system(size: 18, weight: .medium))
                    .foregroundStyle(canCreateMore ? colors.accent : colors.subtle)
                    .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
                    .contentShape(Rectangle())
            }
            .disabled(!canCreateMore)
            .accessibilityLabel("新建持久化终端会话")

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                if let clip = IosPasteboardBridge.readPlainTextOnUserAction(), !clip.isEmpty {
                    store.sendText(clip)
                }
            } label: {
                HStack(spacing: 3) {
                    Image(systemName: "doc.on.clipboard")
                        .font(.system(size: 13, weight: .medium))
                    Text("粘贴")
                        .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                }
                .foregroundStyle(isTerminalInputEnabled ? colors.foreground : colors.subtle)
                .padding(.horizontal, 10)
                .frame(minHeight: CGFloat(metrics.minTouchTarget))
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .disabled(!isTerminalInputEnabled)
            .padding(.trailing, 4)
        }
        .frame(height: CGFloat(metrics.minTouchTarget))
        .background(colors.sidebar)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private func sessionTabPill(_ tab: TerminalSessionTab) -> some View {
        let isSelected = tab.sessionId == activeTab?.sessionId
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)

        return HStack(spacing: 2) {
            Button {
                Task { await store.selectSession(tab.sessionId) }
            } label: {
                HStack(spacing: 5) {
                    Circle()
                        .fill(tab.alive ? colors.successDot : colors.osOffline)
                        .frame(width: 6.5, height: 6.5)
                    Text(tab.name)
                        .font(.system(size: CGFloat(metrics.fontSm), weight: isSelected ? .semibold : .regular))
                        .foregroundStyle(isSelected ? colors.accent : colors.foreground)
                        .lineLimit(1)
                }
                .padding(.leading, 10)
                .padding(.trailing, 4)
                .frame(minHeight: 36)
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)

            Button {
                confirmingKillTab = tab
            } label: {
                Image(systemName: "xmark")
                    .font(.system(size: 10.5, weight: .bold))
                    .foregroundStyle(colors.muted)
                    .frame(width: 36, height: 36)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("终止会话 \(tab.name)")
        }
        .background(shape.fill(isSelected ? colors.selected : colors.surface))
        .overlay(
            shape.strokeBorder(isSelected ? colors.accent : colors.border, lineWidth: CGFloat(metrics.hairline))
        )
        .contextMenu {
            Button {
                renamingTab = tab
                renameDraft = tab.name
            } label: {
                Label("重命名会话", systemImage: "pencil")
            }

            Button(role: .destructive) {
                confirmingKillTab = tab
            } label: {
                Label("终止并关闭会话", systemImage: "trash")
            }
        }
    }

    private func errorNoticeStrip(_ message: String) -> some View {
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
        .padding(.horizontal, 12)
        .padding(.vertical, 6)
        .background(colors.dangerSoft)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private var connectingPlaceholder: some View {
        VStack(spacing: 10) {
            ProgressView()
                .tint(colors.accent)
            Text("正在连接远端持久化终端服务…")
                .font(.system(size: CGFloat(metrics.fontSm)))
                .foregroundStyle(colors.muted)
        }
    }

    private var emptySessionState: some View {
        VStack(spacing: 12) {
            Image(systemName: "terminal")
                .font(.system(size: 32, weight: .light))
                .foregroundStyle(colors.accent)

            Text("暂无活跃远程终端会话")
                .font(.system(size: CGFloat(metrics.fontHeading), weight: .semibold))
                .foregroundStyle(colors.foreground)

            Text("会话在远端电脑持久保活，网络重连或切回页面自动无损恢复历史缓冲（上限 5 个）。")
                .font(.system(size: CGFloat(metrics.fontXs)))
                .foregroundStyle(colors.muted)
                .multilineTextAlignment(.center)
                .padding(.horizontal, 28)

            PrimaryActionButton(title: "新建默认终端", systemImage: "plus") {
                Task { await store.createSession(name: "终端 #1", shell: nil) }
            }
            .frame(maxWidth: 200)
        }
    }
}
#endif
