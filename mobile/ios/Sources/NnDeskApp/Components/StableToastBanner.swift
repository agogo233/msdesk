// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import SwiftUI

/// 底部安全区悬浮实心提示条（零透底重影、自动消退、无抖动叠层）。
///
/// 设计原因与约束：
/// - 底层先铺设 100% 不透明 `colors.surface`，错误态再叠加 `colors.dangerSoft`，
///   彻底杜绝半透明底导致下方列表文字穿透产生重影；
/// - 绑定结构化并发 `.task(id:)` 自动计时消退（常规 `2.4s`，错误 `4.0s`），新消息到达自动取消旧计时器；
/// - 关闭按钮保持 `>= 48pt × 48pt` 最小触控热区。
@MainActor
public struct StableToastBanner: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMotion) private var motion

    private let message: String?
    private let isError: Bool
    private let onDismiss: () -> Void

    public init(
        message: String?,
        isError: Bool = false,
        onDismiss: @escaping () -> Void
    ) {
        self.message = message
        self.isError = isError
        self.onDismiss = onDismiss
    }

    private struct ToastIdentity: Equatable {
        let text: String
        let isError: Bool
    }

    public var body: some View {
        let trimmed = message?.trimmingCharacters(in: .whitespacesAndNewlines) ?? ""
        let isVisible = !trimmed.isEmpty

        Group {
            if isVisible {
                bannerContent(text: trimmed)
                    .transition(.opacity)
                    .task(id: ToastIdentity(text: trimmed, isError: isError)) {
                        let delayNs: UInt64 = isError ? 4_000_000_000 : 2_400_000_000
                        do {
                            try await Task.sleep(nanoseconds: delayNs)
                            guard !Task.isCancelled else { return }
                            onDismiss()
                        } catch {
                            // 任务因新消息替换或手动关闭而取消，无需额外处理
                        }
                    }
            }
        }
        .animation(motion.transitionAnimation, value: isVisible)
    }

    private func bannerContent(text: String) -> some View {
        let shape = RoundedRectangle(cornerRadius: 10, style: .continuous)
        let strokeColor = isError ? colors.danger.opacity(0.45) : colors.borderStrong
        let textColor = isError ? colors.danger : colors.foreground

        return HStack(spacing: 8) {
            Image(systemName: isError ? "exclamationmark.circle.fill" : "checkmark.circle.fill")
                .font(.system(size: 16, weight: .semibold))
                .foregroundStyle(isError ? colors.danger : colors.accent)
                .padding(.leading, 14)

            Text(text)
                .font(.system(size: 13, weight: .medium))
                .foregroundStyle(textColor)
                .lineLimit(3)
                .multilineTextAlignment(.leading)
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(.vertical, 10)

            Button(action: onDismiss) {
                Image(systemName: "xmark")
                    .font(.system(size: 13, weight: .semibold))
                    .foregroundStyle(colors.muted)
                    .frame(width: 48, height: 48)
                    .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("关闭提示")
        }
        .background {
            ZStack {
                shape.fill(colors.surface)
                if isError {
                    shape.fill(colors.dangerSoft)
                }
            }
        }
        .overlay {
            shape.strokeBorder(strokeColor, lineWidth: 1)
        }
        .shadow(color: colors.scrim.opacity(0.32), radius: 8, x: 0, y: 4)
        .padding(.horizontal, 16)
    }
}
#endif
