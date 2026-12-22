// @author kongweiguang

import Foundation
import Observation

/// 原生持久化远程终端状态容器（`@Observable @MainActor`）：
/// 支持最多 5 个命名会话、120ms 防抖自适应 PTY `resize`、内置 6×10 极客键盘与零双发中文 IME 仲裁。
@Observable
@MainActor
public final class TerminalStore {
    public static let minFontSizePt: Double = 10.0
    public static let maxFontSizePt: Double = 20.0
    public static let resizeDebounceMs: Int = 120

    public private(set) var activeTargetKey: String?
    public private(set) var isConnected: Bool = false
    public private(set) var isConnecting: Bool = false
    public private(set) var errorMessage: String?
    public private(set) var sessions: [TerminalSessionTab] = []
    public private(set) var activeSessionId: String?
    public private(set) var activeGrid: TerminalGridSnapshot?

    public private(set) var fontSizePt: Double = 13.0
    public var keyboardMode: TerminalKeyboardMode = .geekBuiltin
    public private(set) var stickyModifiers: StickyModifierSnapshot = StickyModifierSnapshot()
    public private(set) var imeMarkedText: String?
    public private(set) var selection: TerminalTextSelection?

    @ObservationIgnored private var backend: (any MobileBackendProtocol)?
    @ObservationIgnored private var client: (any TerminalClientProtocol)?
    @ObservationIgnored private var stickyMachine = StickyModifierMachine()
    @ObservationIgnored private var inputArbiter = TerminalInputArbiter()
    @ObservationIgnored private var resizeDebounceTask: Task<Void, Never>?
    @ObservationIgnored private var lastRequestedSize: (rows: Int32, cols: Int32) = (24, 80)

    public init(backend: (any MobileBackendProtocol)?) {
        self.backend = backend
    }

    public func bindBackend(_ backend: any MobileBackendProtocol) {
        self.backend = backend
    }

    public func canReuseConnection(for target: ToolLaunchTarget) -> Bool {
        isConnected && activeTargetKey == target.reuseIdentityKey
    }

    // MARK: - 连接与多会话生命周期

    /// 在连接边界回传原始错误，使发起方能按目标撤销过期凭据。
    public func open(target: ToolLaunchTarget, onConnectionFailure: ((any Error) -> Void)? = nil) async {
        guard let backend else {
            errorMessage = "核心引擎尚未就绪"
            return
        }
        await close()
        isConnecting = true
        errorMessage = nil
        defer { isConnecting = false }

        let callbacks = TerminalClientCallbacks(
            onSessionsUpdated: { [weak self] list in
                Task { @MainActor [weak self] in
                    self?.handleSessionsUpdated(list)
                }
            },
            onGridUpdated: { [weak self] sid in
                Task { @MainActor [weak self] in
                    self?.refreshActiveGridIfMatching(sessionId: sid)
                }
            },
            onSessionExited: { [weak self] sid, code, reason in
                Task { @MainActor [weak self] in
                    guard let self else { return }
                    if let reason, !reason.isEmpty {
                        self.errorMessage = "会话退出（\(code)）：\(reason)"
                    }
                    self.refreshActiveGridIfMatching(sessionId: sid)
                }
            }
        )

        do {
            let opened = try await backend.openTerminalClient(target: target, callbacks: callbacks)
            self.client = opened
            self.activeTargetKey = target.reuseIdentityKey
            self.isConnected = true

            let initial = opened.listSessions()
            self.sessions = initial
            if let firstAlive = initial.first(where: \.alive) ?? initial.first {
                await selectSession(firstAlive.sessionId)
            } else {
                await createSession(
                    name: "终端 #1",
                    shell: nil,
                    rows: lastRequestedSize.rows,
                    cols: lastRequestedSize.cols
                )
            }
        } catch {
            onConnectionFailure?(error)
            errorMessage = LiveRustTypeMappers.describeError(error)
            activeTargetKey = nil
            isConnected = false
        }
    }

    public func close() async {
        resizeDebounceTask?.cancel()
        resizeDebounceTask = nil
        _ = stickyMachine.forceReleaseAll()
        stickyModifiers = stickyMachine.snapshot
        inputArbiter.setMarkedText(nil)
        imeMarkedText = nil

        let oldClient = client
        client = nil
        activeTargetKey = nil
        isConnected = false
        isConnecting = false
        errorMessage = nil
        sessions = []
        activeSessionId = nil
        activeGrid = nil
        selection = nil
        if let oldClient {
            await oldClient.closeClient()
        }
    }

    public func createSession(
        name: String = "终端",
        shell: String? = nil,
        rows: Int32 = 24,
        cols: Int32 = 80
    ) async {
        guard let client else { return }
        do {
            let newId = try await client.openSession(name: name, shell: shell, rows: rows, cols: cols)
            sessions = client.listSessions()
            activeSessionId = newId
            activeGrid = client.gridSnapshot(sessionId: newId)
            errorMessage = nil
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
        }
    }

    public func selectSession(_ sessionId: String) async {
        guard let client else { return }
        activeSessionId = sessionId
        selection = nil
        try? await client.attachSession(
            sessionId: sessionId,
            rows: lastRequestedSize.rows,
            cols: lastRequestedSize.cols
        )
        activeGrid = client.gridSnapshot(sessionId: sessionId)
    }

    public func renameSession(_ sessionId: String, newName: String) async {
        guard let client else { return }
        do {
            try await client.renameSession(sessionId: sessionId, newName: newName)
            sessions = client.listSessions()
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
        }
    }

    public func killSession(_ sessionId: String) async {
        guard let client else { return }
        do {
            try await client.killSession(sessionId: sessionId)
            let remaining = client.listSessions()
            sessions = remaining
            if activeSessionId == sessionId {
                if let next = remaining.first {
                    await selectSession(next.sessionId)
                } else {
                    activeSessionId = nil
                    activeGrid = nil
                }
            }
        } catch {
            errorMessage = LiveRustTypeMappers.describeError(error)
        }
    }

    // MARK: - 120ms 防抖动态 PTY 尺寸自适应与输入编排

    public func scheduleResize(rows: Int32, cols: Int32) {
        let clampedRows = min(max(rows, 2), 300)
        let clampedCols = min(max(cols, 10), 500)
        lastRequestedSize = (clampedRows, clampedCols)

        resizeDebounceTask?.cancel()
        resizeDebounceTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(Self.resizeDebounceMs))
            guard !Task.isCancelled, let self,
                  let sid = self.activeSessionId,
                  let client = self.client
            else { return }
            client.resizeSession(sessionId: sid, rows: clampedRows, cols: clampedCols)
            self.activeGrid = client.gridSnapshot(sessionId: sid)
        }
    }

    public func sendRawData(_ data: Data) {
        guard let client, let sid = activeSessionId, !data.isEmpty else { return }
        client.sendStdin(sessionId: sid, data: data)
    }

    public func sendText(_ text: String) {
        guard let client, let sid = activeSessionId, !text.isEmpty else { return }
        client.sendText(sessionId: sid, text: TerminalInputArbiter.normalizeLineEndingsForPty(text))
    }

    public func tapGeekKey(_ spec: TerminalGeekKeySpec) {
        switch spec.kind {
        case .modShift:
            tapModifier(.shift)
            return
        case .modCtrl:
            tapModifier(.ctrl)
            return
        case .modAlt:
            tapModifier(.alt)
            return
        case .char, .special:
            break
        }

        let snap = stickyMachine.snapshot
        let appCursor = activeGrid?.isAlternateScreen ?? false
        if let encoded = TerminalGeekKeyboardCatalog.encodeKeyPress(
            spec,
            shiftActive: snap.isShiftActive,
            ctrlActive: snap.isCtrlActive,
            altActive: snap.isAltActive,
            appCursorMode: appCursor
        ) {
            sendRawData(encoded)
        }
        _ = stickyMachine.onPointerClickCompleted()
        stickyModifiers = stickyMachine.snapshot
    }

    public func tapModifier(_ mod: SessionModifierKey) {
        let nowMs = Int64((ProcessInfo.processInfo.systemUptime * 1000.0).rounded())
        _ = stickyMachine.onModifierTap(mod, nowMs: nowMs)
        stickyModifiers = stickyMachine.snapshot
    }

    public func tapShortcut(_ action: TerminalShortcutAction) {
        let appCursor = activeGrid?.isAlternateScreen ?? false
        let data = TerminalGeekKeyboardCatalog.encodeShortcut(action, appCursorMode: appCursor)
        sendRawData(data)
        _ = stickyMachine.onPointerClickCompleted()
        stickyModifiers = stickyMachine.snapshot
    }

    public func setImeMarkedText(_ text: String?) {
        inputArbiter.setMarkedText(text)
        if imeMarkedText != inputArbiter.markedText {
            imeMarkedText = inputArbiter.markedText
        }
    }

    /// 系统软键盘被用户通过系统「收起」键关闭时同步归位：切回 `.hidden`、清空未上屏拼音组词并释放单次粘滞修饰键，
    /// 彻底杜绝 `TerminalKeyInputView.updateUIView` 在下一帧因 `keyboardMode == .systemIme` 强行 `becomeFirstResponder()` 重弹键盘。
    public func dismissSystemImeAndResetTransientState() {
        inputArbiter.setMarkedText(nil)
        if imeMarkedText != nil {
            imeMarkedText = nil
        }
        _ = stickyMachine.onPointerClickCompleted()
        let nextSticky = stickyMachine.snapshot
        if stickyModifiers != nextSticky {
            stickyModifiers = nextSticky
        }
        if keyboardMode == .systemIme {
            keyboardMode = .hidden
        }
    }

    public func commitImeText(_ text: String) {
        let nowMs = Int64((ProcessInfo.processInfo.systemUptime * 1000.0).rounded())
        let snap = stickyMachine.snapshot
        if let bytes = inputArbiter.commitText(
            text,
            ctrlActive: snap.isCtrlActive,
            altActive: snap.isAltActive,
            nowMs: nowMs
        ) {
            sendRawData(bytes)
        }
        imeMarkedText = inputArbiter.markedText
        _ = stickyMachine.onPointerClickCompleted()
        stickyModifiers = stickyMachine.snapshot
    }

    public func sendBackspace() {
        guard inputArbiter.markedText == nil else { return }
        sendRawData(Data([0x7F]))
    }

    public func scrollBy(deltaLines: Int32) {
        guard let client, let sid = activeSessionId else { return }
        client.scrollBy(sessionId: sid, deltaLines: deltaLines)
        activeGrid = client.gridSnapshot(sessionId: sid)
    }

    public func scrollToBottom() {
        guard let client, let sid = activeSessionId else { return }
        client.scrollToBottom(sessionId: sid)
        activeGrid = client.gridSnapshot(sessionId: sid)
    }

    public func setFontSize(_ pt: Double) {
        fontSizePt = min(max(pt, Self.minFontSizePt), Self.maxFontSizePt)
    }

    public func setSelection(_ sel: TerminalTextSelection?) {
        selection = sel
    }

    public func extractSelectedText() -> String {
        guard let client, let sid = activeSessionId, let sel = selection else { return "" }
        return client.extractSelectionText(
            sessionId: sid,
            startRow: sel.startRow,
            startCol: sel.startCol,
            endRow: sel.endRow,
            endCol: sel.endCol
        )
    }

    private func handleSessionsUpdated(_ next: [TerminalSessionTab]) {
        sessions = next
        if activeSessionId == nil, let first = next.first {
            activeSessionId = first.sessionId
            activeGrid = client?.gridSnapshot(sessionId: first.sessionId)
        }
    }

    private func refreshActiveGridIfMatching(sessionId: String) {
        guard sessionId == activeSessionId, let client else { return }
        activeGrid = client.gridSnapshot(sessionId: sessionId)
    }
}
