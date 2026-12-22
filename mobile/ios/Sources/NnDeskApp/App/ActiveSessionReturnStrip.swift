// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import SwiftUI

/// 活跃远控会话保活返回条：当会话在后台保活而用户暂回主控台/详情页时展示在顶栏下方。
///
/// 设计原因与约束：
/// - 左侧整块区域支持一键秒回远控桌面画面，右侧提供独立 `>= 48pt` 触控热区的「断开」入口，防止误触；
/// - 全部色彩读取自 `@Environment(\.nnDeskColors)`，深浅主题下均保持清晰对比度。
@MainActor
struct ActiveSessionReturnStrip: View {
    @Environment(\.nnDeskColors) private var colors

    let peerName: String
    let onReturnSession: () -> Void
    let onDisconnect: () -> Void

    var body: some View {
        VStack(spacing: 0) {
            HStack(spacing: 8) {
                Button(action: onReturnSession) {
                    HStack(spacing: 8) {
                        Circle()
                            .fill(colors.successDot)
                            .frame(width: 8, height: 8)

                        Text("正在远控 \(peerName) · 点击返回画面")
                            .font(.system(size: 13, weight: .medium))
                            .foregroundStyle(colors.accent)
                            .lineLimit(1)
                            .truncationMode(.tail)

                        Image(systemName: "chevron.right")
                            .font(.system(size: 12, weight: .semibold))
                            .foregroundStyle(colors.accent)

                        Spacer(minLength: 4)
                    }
                    .frame(minHeight: 48)
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)

                Button(action: onDisconnect) {
                    Text("断开")
                        .font(.system(size: 12, weight: .semibold))
                        .foregroundStyle(colors.danger)
                        .padding(.horizontal, 12)
                        .padding(.vertical, 6)
                        .background(
                            Capsule(style: .continuous)
                                .fill(colors.dangerSoft)
                        )
                        .overlay(
                            Capsule(style: .continuous)
                                .strokeBorder(colors.danger.opacity(0.35), lineWidth: 1)
                        )
                        .frame(minWidth: 56, minHeight: 48)
                        .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("断开当前远程会话")
            }
            .padding(.leading, 16)
            .padding(.trailing, 10)
            .background(colors.accentSoft)

            Rectangle()
                .fill(colors.border)
                .frame(height: 1)
        }
    }
}
#endif
