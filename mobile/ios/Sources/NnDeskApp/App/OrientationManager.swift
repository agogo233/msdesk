// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Observation
import SwiftUI
import UIKit

/// 应用级屏幕旋转方向锁代理（通过 `@UIApplicationDelegateAdaptor` 挂载到 `NnDeskIOSApp`）。
///
/// 设计原因与约束：
/// - iOS 16+ 真机上仅调用 `UIWindowScene.requestGeometryUpdate` 若未同步由 `UIApplicationDelegate`
///   放开或收窄 `supportedInterfaceOrientationsFor`，系统可能拒绝旋转或被物理重力感应立刻反旋回原方向；
/// - 主控台默认在 iPhone 上锁定 `.portrait` 竖屏、在 iPad 上开放 `.all` 全向旋转；
/// - 会话内横竖屏切换时先更新 `orientationLock`，再通知根控制器刷新支持方向并请求几何旋转。
@MainActor
public final class NnDeskAppDelegate: NSObject, UIApplicationDelegate {
    /// 主控台默认允许的屏幕方向掩码（iPhone 竖屏，iPad 全向）。
    public static var defaultConsoleMask: UIInterfaceOrientationMask {
        UIDevice.current.userInterfaceIdiom == .pad ? .all : .portrait
    }

    private static var _orientationLock: UIInterfaceOrientationMask?

    /// 当前全局生效的窗口方向锁掩码（惰性回退 `defaultConsoleMask`，兼容 Swift 6 严格并发静态存储初始化隔离）。
    public static var orientationLock: UIInterfaceOrientationMask {
        get { _orientationLock ?? defaultConsoleMask }
        set { _orientationLock = newValue }
    }

    public func application(
        _ application: UIApplication,
        supportedInterfaceOrientationsFor window: UIWindow?
    ) -> UIInterfaceOrientationMask {
        Self.orientationLock
    }
}

/// iOS / iPadOS 窗口屏幕方向几何协调器与远控会话常亮锁（`@Observable @MainActor`）。
///
/// 设计原因与约束：
/// - 摒弃 Combine `ObservableObject` 与废弃的 `UIDevice.orientation` KVC 私有黑魔法，统一使用 Swift Observation；
/// - 进入远控会话时按用户偏好自动切换横屏（`.landscape`）或竖屏（`.portrait`）并开启 `isIdleTimerDisabled` 防止息屏断流；
/// - 退出远控会话时关闭常亮锁，iPhone 自动恢复 `.portrait` 竖屏锁，iPad 恢复 `.all` 自然握持方向。
@Observable
@MainActor
public final class OrientationManager {
    public private(set) var isInRemoteSession: Bool = false
    public private(set) var prefersLandscapeInSession: Bool = true
    public private(set) var lastGeometryError: String?

    public init() {}

    /// 进入沉浸式远控会话：启用屏幕常亮并按偏好同步方向锁与几何更新。
    public func enterRemoteSession(preferLandscape: Bool) {
        isInRemoteSession = true
        prefersLandscapeInSession = preferLandscape
        UIApplication.shared.isIdleTimerDisabled = true
        requestOrientation(preferLandscape ? .landscape : .portrait)
    }

    /// 会话内切换目标横竖屏方向（由调用方按当前窗口真实朝向取反传入，避免初始偏好与实际朝向错位）。
    public func setSessionLandscape(_ preferLandscape: Bool) {
        prefersLandscapeInSession = preferLandscape
        guard isInRemoteSession else { return }
        requestOrientation(preferLandscape ? .landscape : .portrait)
    }

    /// 退出远控会话返回主控台：恢复系统自动息屏，iPhone 锁回竖屏，iPad 恢复全向自由旋转。
    public func exitRemoteSession() {
        isInRemoteSession = false
        UIApplication.shared.isIdleTimerDisabled = false
        if UIDevice.current.userInterfaceIdiom == .phone {
            requestOrientation(.portrait)
        } else {
            NnDeskAppDelegate.orientationLock = .all
            notifySupportedOrientationsChanged()
        }
    }

    /// 先更新 `NnDeskAppDelegate.orientationLock`，再通知根控制器刷新支持方向集并发起 `requestGeometryUpdate`。
    private func requestOrientation(_ mask: UIInterfaceOrientationMask) {
        lastGeometryError = nil
        NnDeskAppDelegate.orientationLock = mask

        let scenes = activeForegroundWindowScenes()
        let preferences = UIWindowScene.GeometryPreferences.iOS(interfaceOrientations: mask)
        for scene in scenes {
            for window in scene.windows {
                window.rootViewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
            }
            scene.requestGeometryUpdate(preferences) { [weak self] error in
                let message = error.localizedDescription
                Task { @MainActor [weak self] in
                    self?.lastGeometryError = message
                }
            }
        }
    }

    private func notifySupportedOrientationsChanged() {
        for scene in activeForegroundWindowScenes() {
            for window in scene.windows {
                window.rootViewController?.setNeedsUpdateOfSupportedInterfaceOrientations()
            }
        }
    }

    private func activeForegroundWindowScenes() -> [UIWindowScene] {
        UIApplication.shared.connectedScenes
            .compactMap { $0 as? UIWindowScene }
            .filter { $0.activationState == .foregroundActive || $0.activationState == .foregroundInactive }
    }
}
#endif
