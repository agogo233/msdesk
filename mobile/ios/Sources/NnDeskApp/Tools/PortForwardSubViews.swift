// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import SwiftUI
import UIKit
#if canImport(SafariServices)
import SafariServices
#endif

/// 内置 `SFSafariViewController` 预览容器（用于一键在应用内直接打开 `http://127.0.0.1:<port>` 本地映射 Web 服务）。
#if canImport(SafariServices)
@MainActor
struct SafariTunnelPreviewSheet: UIViewControllerRepresentable {
    let url: URL

    func makeUIViewController(context: Context) -> SFSafariViewController {
        let config = SFSafariViewController.Configuration()
        config.entersReaderIfAvailable = false
        return SFSafariViewController(url: url, configuration: config)
    }

    func updateUIViewController(_ uiViewController: SFSafariViewController, context: Context) {}
}
#endif

/// 端口映射单条活跃 `127.0.0.1` 隧道状态卡片（`PortForwardTunnelCardView`）：
/// 展示监听状态圆点、`127.0.0.1:<localPort> → <remoteHost>:<remotePort>` 等宽映射条、
/// 实时并发连接数与上下行流量，以及复制地址、内置浏览器预览、暂停/恢复与断开移除操作胶囊。
@MainActor
struct PortForwardTunnelCardView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics

    let tunnel: PortForwardTunnelItem
    let onCopyAddress: () -> Void
    let onOpenBrowserPreview: (URL) -> Void
    let onToggleEnabled: () -> Void
    let onRemove: () -> Void

    /// 强制校验仅允许 `http` / `https` Scheme 进入 `SFSafariViewController`，防止非 Web 协议引发 ObjC 异常闪退。
    static func validatedHttpURL(_ candidate: URL?) -> URL? {
        guard let url = candidate,
              let scheme = url.scheme?.lowercased(),
              (scheme == "http" || scheme == "https"),
              let host = url.host,
              !host.isEmpty
        else {
            return nil
        }
        return url
    }

    private var previewURL: URL? {
        if let hint = tunnel.localUrlHint, let url = Self.validatedHttpURL(URL(string: hint)) {
            return url
        }
        let webCommonPorts: Set<Int> = [80, 443, 3000, 3001, 4173, 5000, 5173, 8000, 8080, 8081, 8888, 9000]
        if webCommonPorts.contains(tunnel.remotePort) || tunnel.name.localizedCaseInsensitiveContains("web") {
            return Self.validatedHttpURL(URL(string: "http://127.0.0.1:\(tunnel.localPort)"))
        }
        return nil
    }

    private var statusDotColor: Color {
        switch tunnel.state {
        case .listening: colors.successDot
        case .starting: colors.accent
        case .stopped: colors.osOffline
        case .error: colors.danger
        }
    }

    private var statusPillBg: Color {
        switch tunnel.state {
        case .listening, .starting: colors.accentSoft
        case .stopped: colors.surfaceSubtle
        case .error: colors.dangerSoft
        }
    }

    var body: some View {
        let cardShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCard), style: .continuous)
        let epShape = RoundedRectangle(cornerRadius: CGFloat(metrics.radiusCtrl), style: .continuous)

        VStack(alignment: .leading, spacing: 9) {
            HStack(spacing: 8) {
                Text(tunnel.name)
                    .font(.system(size: CGFloat(metrics.fontBody), weight: .semibold))
                    .foregroundStyle(colors.foreground)
                    .lineLimit(1)
                    .frame(maxWidth: .infinity, alignment: .leading)

                HStack(spacing: 4) {
                    Circle()
                        .fill(statusDotColor)
                        .frame(width: 7, height: 7)
                    Text(tunnel.state.statusLabel)
                        .font(.system(size: CGFloat(metrics.fontMicro), weight: .medium))
                        .foregroundStyle(colors.foreground)
                }
                .padding(.horizontal, 8)
                .padding(.vertical, 3)
                .background(Capsule(style: .continuous).fill(statusPillBg))
                .overlay(
                    Capsule(style: .continuous)
                        .strokeBorder(colors.borderStrong, lineWidth: CGFloat(metrics.hairline))
                )
            }

            // 127.0.0.1:<localPort> → <remoteHost>:<remotePort>
            Text("\(tunnel.localEndpointText) → \(tunnel.remoteHost):\(tunnel.remotePort)")
                .font(.system(size: CGFloat(metrics.monoSm), weight: .medium, design: .monospaced))
                .monospacedDigit()
                .foregroundStyle(colors.foreground)
                .lineLimit(1)
                .minimumScaleFactor(0.78)
                .padding(.horizontal, 10)
                .padding(.vertical, 7)
                .frame(maxWidth: .infinity, alignment: .leading)
                .background(epShape.fill(colors.surfaceSubtle))
                .overlay(epShape.strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline)))

            Text(PortForwardValidator.formatTelemetrySummary(tunnel))
                .font(.system(size: CGFloat(metrics.monoXs), design: .monospaced))
                .monospacedDigit()
                .foregroundStyle(colors.muted)
                .lineLimit(1)

            if let err = tunnel.lastError, !err.isEmpty {
                Text(err)
                    .font(.system(size: CGFloat(metrics.fontXs)))
                    .foregroundStyle(colors.danger)
            }

            FlowWrapLayout(horizontalSpacing: 6, verticalSpacing: 6) {
                actionChip(icon: "doc.on.doc", label: "复制地址", accented: false, danger: false, action: onCopyAddress)

                if tunnel.enabled, let url = previewURL {
                    actionChip(icon: "safari", label: "浏览器预览", accented: true, danger: false) {
                        onOpenBrowserPreview(url)
                    }
                }

                actionChip(
                    icon: tunnel.enabled ? "pause.circle" : "play.circle",
                    label: tunnel.enabled ? "暂停" : "恢复",
                    accented: false,
                    danger: false,
                    action: onToggleEnabled
                )

                actionChip(
                    icon: "trash",
                    label: "断开移除",
                    accented: false,
                    danger: true,
                    action: onRemove
                )
            }
        }
        .padding(CGFloat(metrics.md))
        .background(cardShape.fill(colors.surface))
        .overlay(cardShape.strokeBorder(colors.border, lineWidth: CGFloat(metrics.hairline)))
    }

    private func actionChip(
        icon: String,
        label: String,
        accented: Bool,
        danger: Bool,
        action: @escaping () -> Void
    ) -> some View {
        let bg: Color = {
            if danger { return colors.dangerSoft }
            if accented { return colors.accentSoft }
            return colors.surfaceSubtle
        }()
        let border: Color = {
            if danger { return colors.danger.opacity(0.38) }
            if accented { return colors.accent }
            return colors.borderStrong
        }()
        let fg: Color = {
            if danger { return colors.danger }
            if accented { return colors.accent }
            return colors.foreground
        }()

        return Button {
            UIImpactFeedbackGenerator(style: .light).impactOccurred()
            action()
        } label: {
            HStack(spacing: 4) {
                Image(systemName: icon)
                    .font(.system(size: 12, weight: .semibold))
                Text(label)
                    .font(.system(size: CGFloat(metrics.fontXs), weight: .medium))
            }
            .foregroundStyle(fg)
            .padding(.horizontal, 12)
            .frame(minHeight: 38)
            .background(Capsule(style: .continuous).fill(bg))
            .overlay(Capsule(style: .continuous).strokeBorder(border, lineWidth: CGFloat(metrics.hairline)))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }
}
#endif
