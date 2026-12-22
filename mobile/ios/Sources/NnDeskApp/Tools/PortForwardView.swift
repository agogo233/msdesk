// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import NnDeskIOSPlatform
import SwiftUI
import UIKit

/// 本地 `127.0.0.1` TCP 端口映射视图（`PortForwardView`，支持独立全屏页与远控会话右侧 `380pt` 抽屉）：
/// - 内置 7 个常用开发/运维服务一键模板胶囊（`Web 5173/8080/3000`、`SSH 22`、`RDP 3389`、`MySQL 3306`、`Redis 6379`）；
/// - 实时校验 `1024..65535` 端口可用性并在特权端口或本地冲突时展示智能顺延推荐卡片；
/// - 集成 `SFSafariViewController` 一键应用内浏览器预览远端 Web 服务。
@MainActor
public struct PortForwardView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    @Bindable public var store: PortForwardStore
    public let inSessionDrawer: Bool
    public let onBack: () -> Void

    @State private var selectedPresetId: String? = PortForwardPreset.allPresets.first?.id
    @State private var showValidationErrors: Bool = false
    @State private var safariPreviewItem: PreviewURLItem?
    @State private var localToastText: String?

    private struct PreviewURLItem: Identifiable {
        let url: URL
        var id: String { url.absoluteString }
    }

    public init(
        store: PortForwardStore,
        inSessionDrawer: Bool = false,
        onBack: @escaping () -> Void
    ) {
        self.store = store
        self.inSessionDrawer = inSessionDrawer
        self.onBack = onBack
    }

    private var activeTunnelCount: Int {
        store.tunnels.filter(\.enabled).count
    }

    public var body: some View {
        ZStack(alignment: .bottom) {
            VStack(spacing: 0) {
                headerBar

                if let err = store.errorMessage, !err.isEmpty {
                    errorBanner(err)
                }

                ScrollView(.vertical, showsIndicators: true) {
                    VStack(alignment: .leading, spacing: CGFloat(metrics.md)) {
                        presetsCard

                        ruleCreationFormCard

                        tunnelsSectionHeader

                        if store.tunnels.isEmpty {
                            emptyTunnelsCard
                        } else {
                            ForEach(store.tunnels) { tunnel in
                                PortForwardTunnelCardView(
                                    tunnel: tunnel,
                                    onCopyAddress: {
                                        let copied = tunnel.localUrlHint ?? tunnel.localEndpointText
                                        IosPasteboardBridge.writePlainText(copied)
                                        localToastText = "已复制 \(copied)"
                                    },
                                    onOpenBrowserPreview: { url in
                                        if let safeURL = PortForwardTunnelCardView.validatedHttpURL(url) {
                                            safariPreviewItem = PreviewURLItem(url: safeURL)
                                        } else {
                                            localToastText = "仅支持预览 HTTP / HTTPS 协议服务"
                                        }
                                    },
                                    onToggleEnabled: {
                                        Task {
                                            await store.setTunnelEnabled(ruleId: tunnel.ruleId, enabled: !tunnel.enabled)
                                        }
                                    },
                                    onRemove: {
                                        Task {
                                            await store.removeTunnel(ruleId: tunnel.ruleId)
                                        }
                                    }
                                )
                            }
                        }
                    }
                    .padding(CGFloat(metrics.md))
                }
            }

            StableToastBanner(
                message: localToastText,
                isError: false,
                onDismiss: { localToastText = nil }
            )
            .padding(.bottom, 16)
        }
        .background(colors.background)
        #if canImport(SafariServices)
        .sheet(item: $safariPreviewItem) { item in
            SafariTunnelPreviewSheet(url: item.url)
                .ignoresSafeArea()
        }
        #endif
    }

    // MARK: - 顶栏、7 大常用服务胶囊与规则表单

    private var headerBar: some View {
        HStack(spacing: 6) {
            Button(action: onBack) {
                Image(systemName: inSessionDrawer ? "xmark" : "chevron.left")
                    .font(.system(size: 17, weight: .semibold))
                    .foregroundStyle(colors.foreground)
                    .frame(width: CGFloat(metrics.minTouchTarget), height: CGFloat(metrics.minTouchTarget))
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel(inSessionDrawer ? "关闭端口映射抽屉" : "返回")

            VStack(alignment: .leading, spacing: 2) {
                Text("端口映射")
                    .font(.system(size: CGFloat(metrics.fontHeading), weight: .semibold))
                    .foregroundStyle(colors.foreground)
                    .lineLimit(1)

                Text(activeTunnelCount > 0 ? "\(activeTunnelCount) 条本地 TCP 隧道监听中" : "映射远端服务至本机 127.0.0.1")
                    .font(.system(size: CGFloat(metrics.fontMicro)))
                    .foregroundStyle(colors.muted)
                    .lineLimit(1)
            }
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .padding(.trailing, 12)
        .frame(height: inSessionDrawer ? 48 : CGFloat(metrics.topBarHeight))
        .background(colors.sidebar)
        .overlay(alignment: .bottom) {
            Rectangle().fill(colors.border).frame(height: CGFloat(metrics.hairline))
        }
    }

    private var presetsCard: some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCard), style: .continuous)

        return VStack(alignment: .leading, spacing: 8) {
            Text("常用服务一键填表")
                .font(.system(size: CGFloat(metrics.fontSm), weight: .semibold))
                .foregroundStyle(colors.foreground)

            FlowWrapLayout(horizontalSpacing: 6, verticalSpacing: 6) {
                ForEach(store.presets) { preset in
                    let selected = selectedPresetId == preset.id
                    Button {
                        UIImpactFeedbackGenerator(style: .light).impactOccurred()
                        selectedPresetId = preset.id
                        showValidationErrors = false
                        store.applyPreset(preset)
                    } label: {
                        Text(preset.title)
                            .font(.system(size: CGFloat(metrics.fontXs), weight: selected ? .semibold : .medium))
                            .foregroundStyle(selected ? colors.primaryForeground : colors.foreground)
                            .padding(.horizontal, 12)
                            .frame(minHeight: 38)
                            .background(
                                Capsule(style: .continuous)
                                    .fill(selected ? colors.accent : colors.surfaceSubtle)
                            )
                            .overlay(
                                Capsule(style: .continuous)
                                    .strokeBorder(selected ? colors.accent : colors.borderStrong, lineWidth: CGFloat(metrics.hairline))
                            )
                            .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                }
            }
        }
        .padding(CGFloat(metrics.md))
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(shape.fill(colors.surface))
        .overlay(shape.strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline)))
    }

    private var ruleCreationFormCard: some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCard), style: .continuous)
        let v = store.validation

        return VStack(alignment: .leading, spacing: 10) {
            Text("新建本地映射规则")
                .font(.system(size: CGFloat(metrics.fontSm), weight: .semibold))
                .foregroundStyle(colors.foreground)

            labeledField(
                label: "规则备注（可选）",
                placeholder: "例如：Vite 前端开发服",
                text: Binding(
                    get: { store.nameDraft },
                    set: { store.setNameDraft($0) }
                ),
                keyboard: .default,
                monospaced: false
            )

            HStack(spacing: 8) {
                labeledField(
                    label: "远端目标地址",
                    placeholder: "127.0.0.1",
                    text: Binding(
                        get: { store.remoteHostDraft },
                        set: {
                            selectedPresetId = nil
                            store.setRemoteHostDraft($0)
                        }
                    ),
                    keyboard: .asciiCapable,
                    monospaced: true
                )

                labeledField(
                    label: "远端端口",
                    placeholder: "5173",
                    text: Binding(
                        get: { store.remotePortDraft },
                        set: {
                            selectedPresetId = nil
                            store.setRemotePortDraft($0)
                        }
                    ),
                    keyboard: .numberPad,
                    monospaced: true
                )
                .frame(width: 104)
            }

            labeledField(
                label: "本机监听端口（127.0.0.1 : 1024..65535）",
                placeholder: "5173",
                text: Binding(
                    get: { store.localPortDraft },
                    set: { store.setLocalPortDraft($0) }
                ),
                keyboard: .numberPad,
                monospaced: true
            )

            // 端口特权限制或占用冲突智能顺延建议卡片
            if let suggested = v.suggestedLocalPort, let portReason = v.localPortError {
                smartPortSuggestionCard(reason: portReason, suggestedPort: suggested)
            } else if showValidationErrors, let errText = v.remoteHostError ?? v.remotePortError ?? v.localPortError {
                Text(errText)
                    .font(.system(size: CGFloat(metrics.fontXs)))
                    .foregroundStyle(colors.danger)
            }

            PrimaryActionButton(
                title: "添加并启动映射",
                systemImage: "bolt.horizontal.circle",
                isLoading: store.isBusy,
                isDisabled: !store.isConnected
            ) {
                if !store.validation.isValid {
                    showValidationErrors = true
                    return
                }
                showValidationErrors = false
                UIApplication.shared.sendAction(#selector(UIResponder.resignFirstResponder), to: nil, from: nil, for: nil)
                Task {
                    if await store.submitNewTunnel() {
                        localToastText = "本地 TCP 隧道已启动"
                    }
                }
            }
        }
        .padding(CGFloat(metrics.md))
        .background(shape.fill(colors.surface))
        .overlay(shape.strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline)))
    }

    private func smartPortSuggestionCard(reason: String, suggestedPort: Int) -> some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)
        return HStack(spacing: 8) {
            VStack(alignment: .leading, spacing: 2) {
                Text(reason)
                    .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
                    .foregroundStyle(colors.warning)
                    .fixedSize(horizontal: false, vertical: true)
            }
            .frame(maxWidth: .infinity, alignment: .leading)

            Button {
                UIImpactFeedbackGenerator(style: .light).impactOccurred()
                store.applySuggestedLocalPort()
                showValidationErrors = false
            } label: {
                Text("改用 \(suggestedPort)")
                    .font(.system(size: CGFloat(metrics.monoXs), weight: .semibold, design: .monospaced))
                    .foregroundStyle(colors.primaryForeground)
                    .padding(.horizontal, 12)
                    .frame(height: 34)
                    .background(Capsule(style: .continuous).fill(colors.accent))
                    .frame(minHeight: 38)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
        }
        .padding(10)
        .background(shape.fill(colors.warningSoft))
        .overlay(shape.strokeBorder(colors.warning.opacity(0.45), lineWidth: CGFloat(metrics.hairline)))
    }

    private func labeledField(
        label: String,
        placeholder: String,
        text: Binding<String>,
        keyboard: UIKeyboardType,
        monospaced: Bool
    ) -> some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)
        return VStack(alignment: .leading, spacing: 4) {
            Text(label)
                .font(.system(size: CGFloat(metrics.fontMicro), weight: .medium))
                .foregroundStyle(colors.muted)

            TextField(placeholder, text: text)
                .keyboardType(keyboard)
                .textInputAutocapitalization(.never)
                .autocorrectionDisabled(true)
                .font(
                    monospaced
                        ? .system(size: CGFloat(metrics.fontBody), design: .monospaced)
                        : .system(size: CGFloat(metrics.fontBody))
                )
                .foregroundStyle(colors.foreground)
                .padding(.horizontal, 10)
                .frame(minHeight: 42)
                .background(shape.fill(colors.surfaceSubtle))
                .overlay(shape.strokeBorder(colors.borderStrong, lineWidth: CGFloat(metrics.hairline)))
        }
    }

    private var tunnelsSectionHeader: some View {
        HStack {
            Text("活跃映射隧道 (\(store.tunnels.count))")
                .font(.system(size: CGFloat(metrics.fontSm), weight: .semibold))
                .foregroundStyle(colors.foreground)
            Spacer()
            if !store.tunnels.isEmpty {
                Text("仅绑 127.0.0.1 防外网暴露")
                    .font(.system(size: CGFloat(metrics.fontMicro)))
                    .foregroundStyle(colors.muted)
            }
        }
        .padding(.horizontal, 2)
    }

    private var emptyTunnelsCard: some View {
        let shape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCard), style: .continuous)
        return VStack(spacing: 8) {
            Image(systemName: "point.3.connected.trianglepath.dotted")
                .font(.system(size: 28, weight: .light))
                .foregroundStyle(colors.accent)
            Text("暂未开启活跃端口映射")
                .font(.system(size: CGFloat(metrics.fontSm), weight: .semibold))
                .foregroundStyle(colors.foreground)
            Text("点选上方服务胶囊即可将远端电脑端口安全映射至本机 127.0.0.1 直接访问")
                .font(.system(size: CGFloat(metrics.fontXs)))
                .foregroundStyle(colors.muted)
                .multilineTextAlignment(.center)
        }
        .padding(20)
        .frame(maxWidth: .infinity)
        .background(shape.fill(colors.surface))
        .overlay(shape.strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline)))
    }

    private func errorBanner(_ text: String) -> some View {
        HStack(spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
                .font(.system(size: 13))
                .foregroundStyle(colors.danger)
            Text(text)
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
}
#endif
