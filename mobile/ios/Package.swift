// swift-tools-version: 6.0
// @author kongweiguang

import Foundation
import PackageDescription

/// 解析当前包根目录，以支持双模自适应选择 Apple `.xcframework` 或宿主（WSL2 Linux / macOS）静态/动态链接库。
let packageRootDir = URL(fileURLWithPath: #filePath).deletingLastPathComponent()
let xcframeworkPath = packageRootDir
    .appendingPathComponent("Frameworks/NnDeskMobileCoreFFI.xcframework")
    .path
let forceHostFFI = ProcessInfo.processInfo.environment["NNDESK_SWIFT_HOST_FFI"] == "1"
let useBinaryXCFramework = !forceHostFFI && FileManager.default.fileExists(atPath: xcframeworkPath)

/// 在宿主开发与 WSL2 `swift test` 模式下自动定位 Rust 编译产物目录（`debug` / `release`）。
/// 当使用 `.xcframework` 打包 iOS 时完全不触发本分支，确保 `xtool` 与 Xcode 零 `unsafeFlags` 纯净构建。
func resolveHostRustLinkerSettings() -> [LinkerSetting] {
    let defaultRustTargetRoot = packageRootDir.appendingPathComponent("../rust/target").standardizedFileURL
    var candidateRoots: [URL] = []
    if let envTargetDir = ProcessInfo.processInfo.environment["CARGO_TARGET_DIR"], !envTargetDir.isEmpty {
        candidateRoots.append(URL(fileURLWithPath: envTargetDir))
    }
    if !candidateRoots.contains(defaultRustTargetRoot) {
        candidateRoots.append(defaultRustTargetRoot)
    }

    let preferRelease = ProcessInfo.processInfo.environment["NNDESK_RUST_PROFILE"] == "release"
    var orderedDirs: [String] = []
    for root in candidateRoots {
        let releaseDir = root.appendingPathComponent("release").path
        let debugDir = root.appendingPathComponent("debug").path
        orderedDirs.append(contentsOf: preferRelease ? [releaseDir, debugDir] : [debugDir, releaseDir])
    }

    var flags: [String] = []
    for dir in orderedDirs where FileManager.default.fileExists(atPath: dir) {
        flags.append("-L\(dir)")
        #if os(Linux)
        flags.append("-Xlinker")
        flags.append("-rpath")
        flags.append("-Xlinker")
        flags.append(dir)
        #endif
    }
    // 即使在执行 `swift package describe` 时产物尚未生成，也保持默认搜索路径确定性。
    if flags.isEmpty {
        flags.append("-L\(defaultRustTargetRoot.appendingPathComponent("debug").path)")
        flags.append("-L\(defaultRustTargetRoot.appendingPathComponent("release").path)")
    }
    flags.append("-lnndesk_mobile_core")

    var settings: [LinkerSetting] = [.unsafeFlags(flags)]
    settings.append(LinkerSetting.linkedLibrary("pthread", .when(platforms: [.linux])))
    settings.append(LinkerSetting.linkedLibrary("dl", .when(platforms: [.linux])))
    settings.append(LinkerSetting.linkedLibrary("m", .when(platforms: [.linux])))
    return settings
}

let ffiTarget: PackageDescription.Target = if useBinaryXCFramework {
    PackageDescription.Target.binaryTarget(
        name: "NnDeskMobileCoreFFI",
        path: "Frameworks/NnDeskMobileCoreFFI.xcframework"
    )
} else {
    PackageDescription.Target.target(
        name: "NnDeskMobileCoreFFI",
        path: "Sources/NnDeskMobileCoreFFI",
        publicHeadersPath: "include",
        linkerSettings: resolveHostRustLinkerSettings()
    )
}

let package = Package(
    name: "NnDeskIOS",
    platforms: [
        .iOS(.v17),
        .macOS(.v14),
    ],
    products: [
        // xtool 1.24.0 工程产品契约：主包必须且仅暴露单一 `.library(name: "NnDeskApp")`，由 xtool 合成入口包装。
        .library(
            name: "NnDeskApp",
            targets: ["NnDeskApp"]
        ),
    ],
    targets: [
        ffiTarget,
        .target(
            name: "NnDeskMobileCore",
            dependencies: ["NnDeskMobileCoreFFI"],
            path: "Sources/NnDeskMobileCore",
            swiftSettings: [.swiftLanguageMode(.v5)],
            linkerSettings: [
                // 静态库 libnndesk_mobile_core.a 中的 n0-dns-resolver 与 netdev 依赖 Apple 系统网络/DNS 库，
                // SwiftPM 不会从 .a 自动传递这些链接参数，需通过安全声明显式链接（零 unsafeFlags）。
                .linkedFramework("SystemConfiguration", .when(platforms: [.iOS, .macOS])),
                .linkedFramework("CoreFoundation", .when(platforms: [.iOS, .macOS])),
                .linkedFramework("Security", .when(platforms: [.iOS, .macOS])),
                .linkedLibrary("resolv", .when(platforms: [.iOS, .macOS])),
            ]
        ),
        .target(
            name: "NnDeskIOSCore",
            dependencies: ["NnDeskMobileCore"],
            path: "Sources/NnDeskIOSCore",
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .target(
            name: "NnDeskIOSMedia",
            dependencies: [
                "NnDeskIOSCore",
                "NnDeskMobileCore",
                "NnDeskMobileCoreFFI",
            ],
            path: "Sources/NnDeskIOSMedia",
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .target(
            name: "NnDeskIOSPlatform",
            dependencies: [
                "NnDeskIOSCore",
                "NnDeskMobileCore",
            ],
            path: "Sources/NnDeskIOSPlatform",
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .target(
            name: "NnDeskApp",
            dependencies: [
                "NnDeskIOSCore",
                "NnDeskIOSMedia",
                "NnDeskIOSPlatform",
            ],
            path: "Sources/NnDeskApp",
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
        .testTarget(
            name: "NnDeskIOSCoreTests",
            dependencies: [
                "NnDeskIOSCore",
                "NnDeskIOSMedia",
                "NnDeskIOSPlatform",
                "NnDeskMobileCore",
            ],
            path: "Tests/NnDeskIOSCoreTests",
            swiftSettings: [.swiftLanguageMode(.v6)]
        ),
    ]
)
