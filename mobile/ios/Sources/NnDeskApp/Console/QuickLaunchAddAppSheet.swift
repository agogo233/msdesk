// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import NnDeskIOSCore
import SwiftUI

/// 常用应用路径保存在本地，设备离线时也可填写。
@MainActor
struct QuickLaunchAddAppSheet: View {
    @Environment(\.nnDeskColors) private var colors

    @Binding var isPresented: Bool
    let onSubmit: (RemoteAppItem) -> Void

    @State private var draftAppName: String = ""
    @State private var draftExePath: String = ""
    @State private var draftArgsText: String = ""

    var body: some View {
        let trimmedName = draftAppName.trimmingCharacters(in: .whitespacesAndNewlines)
        let trimmedPath = draftExePath.trimmingCharacters(in: .whitespacesAndNewlines)
        let canSubmit = !trimmedName.isEmpty && !trimmedPath.isEmpty
        let fieldShape = RoundedRectangle(cornerRadius: 8, style: .continuous)

        return NavigationStack {
            ScrollView {
                VStack(alignment: .leading, spacing: 14) {
                    Text("配置远端电脑上的程序显示名称与可执行文件完整路径，保存到常用应用后即可启动程序并连接桌面。")
                        .font(.system(size: 13))
                        .foregroundStyle(colors.muted)

                    VStack(alignment: .leading, spacing: 6) {
                        Text("应用显示名称")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(colors.muted)

                        TextField("例如：VS Code / Steam / 剪映", text: $draftAppName)
                            .font(.system(size: 14))
                            .foregroundStyle(colors.foreground)
                            .padding(.horizontal, 12)
                            .frame(minHeight: 48)
                            .background(fieldShape.fill(colors.surfaceSubtle))
                            .overlay(fieldShape.strokeBorder(colors.borderStrong, lineWidth: 1))
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Text("远端可执行文件路径")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(colors.muted)

                        TextField("例如：C:\\Windows\\notepad.exe", text: $draftExePath)
                            .font(.system(size: 13, design: .monospaced))
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .foregroundStyle(colors.foreground)
                            .padding(.horizontal, 12)
                            .frame(minHeight: 48)
                            .background(fieldShape.fill(colors.surfaceSubtle))
                            .overlay(fieldShape.strokeBorder(colors.borderStrong, lineWidth: 1))
                    }

                    VStack(alignment: .leading, spacing: 6) {
                        Text("启动参数（可选，以空格分隔）")
                            .font(.system(size: 12, weight: .medium))
                            .foregroundStyle(colors.muted)

                        TextField("留空则默认无参启动", text: $draftArgsText)
                            .font(.system(size: 13, design: .monospaced))
                            .textInputAutocapitalization(.never)
                            .autocorrectionDisabled()
                            .foregroundStyle(colors.foreground)
                            .padding(.horizontal, 12)
                            .frame(minHeight: 48)
                            .background(fieldShape.fill(colors.surfaceSubtle))
                            .overlay(fieldShape.strokeBorder(colors.borderStrong, lineWidth: 1))
                    }

                    PrimaryActionButton(title: "保存到常用应用", isDisabled: !canSubmit) {
                        let parsedArgs = draftArgsText
                            .split(whereSeparator: \.isWhitespace)
                            .map(String.init)
                        let newItem = RemoteAppItem(
                            name: trimmedName,
                            executablePath: trimmedPath,
                            args: parsedArgs,
                            isCustom: true
                        )
                        onSubmit(newItem)
                        isPresented = false
                    }
                    .padding(.top, 4)
                }
                .padding(18)
            }
            .background(colors.surface.ignoresSafeArea())
            .navigationTitle("添加常用应用")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) {
                    Button("取消") {
                        isPresented = false
                    }
                }
            }
        }
    }
}
#endif
