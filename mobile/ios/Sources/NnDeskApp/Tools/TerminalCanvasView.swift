// @author kongweiguang
#if canImport(SwiftUI) && canImport(UIKit)
import Foundation
import NnDeskIOSCore
import NnDeskIOSPlatform
import SwiftUI
import UIKit

/// 零 WebView 原生 SwiftUI `Canvas` 远程终端字符网格视图（`TerminalCanvasView`）：
/// - 直接高速绘制 `TerminalGridSnapshot` 等宽字符矩阵、ANSI 16 / xterm-256 / 24-bit 真彩前景与背景、
///   东亚双宽字符（`isWide` / `isWideSpacer`）对齐、粗斜体/下划线/删除线、二维选区高亮及 `530ms` 闪烁光标；
/// - 尺寸或字号变化时触发 `store.scheduleResize(rows:cols:)`（内置 `120ms` 防抖），确保键盘弹出后提示符永不遮挡；
/// - 支持双指捏合缩放字号（`10..20pt`）、单指惯性回滚与 `回到底部` 胶囊、长按拖拽二维选区一键复制及拼音组词预览胶囊。
@MainActor
public struct TerminalCanvasView: View {
    @Environment(\.nnDeskColors) private var colors
    @Environment(\.nnDeskMetrics) private var metrics
    @Environment(\.nnDeskMotion) private var motion

    @Bindable public var store: TerminalStore
    public let isSessionAlive: Bool
    public let onCopySuccessToast: () -> Void

    @State private var canvasSize: CGSize = .zero
    @State private var cursorBlinkVisible: Bool = true
    @State private var pinchStartFontPt: Double?
    @State private var showZoomHud: Bool = false
    @State private var zoomHudTask: Task<Void, Never>?
    @State private var scrollPixelRemainder: CGFloat = 0
    @State private var selectionAnchor: (row: Int32, col: Int32)?
    @State private var isSelectingDrag: Bool = false
    @State private var responderFocused: Bool = false
    @State private var hasAcquiredImeResponderOnce: Bool = false

    private static let padX: CGFloat = 8
    private static let padY: CGFloat = 6

    public init(
        store: TerminalStore,
        isSessionAlive: Bool,
        onCopySuccessToast: @escaping () -> Void = {}
    ) {
        self.store = store
        self.isSessionAlive = isSessionAlive
        self.onCopySuccessToast = onCopySuccessToast
    }

    private var clampedFontPt: CGFloat {
        CGFloat(min(max(store.fontSizePt, 10.0), 20.0))
    }

    /// 精确测量当前等宽字号对应的单字符网格像素宽高。
    private var cellMetrics: (width: CGFloat, height: CGFloat) {
        let uiFont = UIFont.monospacedSystemFont(ofSize: clampedFontPt, weight: .regular)
        let sampleWidth = ("M" as NSString).size(withAttributes: [.font: uiFont]).width
        let cw = max(ceil(sampleWidth), 6.0)
        let ch = max(ceil(uiFont.lineHeight * 1.18), ceil(clampedFontPt * 1.35))
        return (cw, ch)
    }

    public var body: some View {
        let cell = cellMetrics

        ZStack(alignment: .topLeading) {
            colors.termBg

            // 挂载零双发 UITextInput 终端键盘响应器（系统输入法模式下自动弹起软键盘，透传 Alternate Screen 光标模式）
            TerminalKeyInputView(
                isFirstResponderDesired: store.keyboardMode == .systemIme,
                isDarkAppearance: colors.isDark,
                appCursorMode: store.activeGrid?.isAlternateScreen ?? false,
                onCommitText: { text in
                    store.commitImeText(text)
                },
                onMarkedTextChanged: { marked in
                    store.setImeMarkedText(marked)
                },
                onBackspace: {
                    store.sendBackspace()
                },
                onSendRawBytes: { bytes in
                    store.sendRawData(bytes)
                },
                onFocusStateChanged: { focused in
                    responderFocused = focused
                    if focused {
                        hasAcquiredImeResponderOnce = true
                    } else if hasAcquiredImeResponderOnce && store.keyboardMode == .systemIme {
                        // 对齐远控会话 ExtendedShortcutBarView：用户点系统键盘收起键时同步归位隐藏模式，杜绝重弹死循环。
                        hasAcquiredImeResponderOnce = false
                        store.dismissSystemImeAndResetTransientState()
                    }
                }
            )
            .frame(width: 2, height: 2)
            .opacity(0.015)

            if let grid = store.activeGrid {
                terminalGridCanvas(grid: grid, cellWidth: cell.width, cellHeight: cell.height)
                    .contentShape(Rectangle())
                    .onTapGesture {
                        if store.selection != nil {
                            store.setSelection(nil)
                        } else if store.keyboardMode == .hidden {
                            store.keyboardMode = .geekBuiltin
                        }
                    }
                    .gesture(scrollAndSelectionGesture(grid: grid, cellWidth: cell.width, cellHeight: cell.height))
                    .simultaneousGesture(pinchFontSizeGesture)
            }

            TerminalCanvasOverlaysView(
                store: store,
                clampedFontPt: clampedFontPt,
                showZoomHud: showZoomHud,
                onCopySuccessToast: onCopySuccessToast
            )
        }
        .background(
            GeometryReader { proxy in
                NnDeskPalette.clear
                    .onAppear {
                        canvasSize = proxy.size
                        recomputeAndScheduleResize(size: proxy.size, cell: cell)
                    }
                    .onChange(of: proxy.size) { _, nextSize in
                        canvasSize = nextSize
                        recomputeAndScheduleResize(size: nextSize, cell: cell)
                    }
            }
        )
        .onChange(of: store.fontSizePt) { _, _ in
            recomputeAndScheduleResize(size: canvasSize, cell: cellMetrics)
        }
        .onChange(of: store.keyboardMode) { _, mode in
            if mode != .systemIme {
                hasAcquiredImeResponderOnce = false
            }
        }
        .onDisappear {
            hasAcquiredImeResponderOnce = false
        }
        .task(id: "\(motion.reduceMotion)-\(isSessionAlive)-\(store.activeGrid?.cursorVisible ?? false)") {
            guard !motion.reduceMotion, isSessionAlive, store.activeGrid?.cursorVisible == true else {
                cursorBlinkVisible = true
                return
            }
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 530_000_000)
                guard !Task.isCancelled else { break }
                cursorBlinkVisible.toggle()
            }
        }
    }

    // MARK: - SwiftUI Canvas 极速字符网格渲染

    private func terminalGridCanvas(
        grid: TerminalGridSnapshot,
        cellWidth: CGFloat,
        cellHeight: CGFloat
    ) -> some View {
        let rows = Int(max(grid.rows, 1))
        let cols = Int(max(grid.cols, 1))
        let selection = store.selection
        let showCursor = isSessionAlive && grid.cursorVisible && cursorBlinkVisible
        let cursorSolid = responderFocused || store.keyboardMode != .hidden
        let strokeW = max(cellHeight * 0.06, 1.2)

        return Canvas { context, size in
            for r in 0..<rows {
                let topY = Self.padY + CGFloat(r) * cellHeight
                if topY > size.height { break }

                var c = 0
                while c < cols {
                    let cellItem = grid.cell(row: r, col: c) ?? TerminalCellItem()
                    if cellItem.isWideSpacer {
                        c += 1
                        continue
                    }
                    let spanCols = cellItem.isWide ? 2 : 1
                    let leftX = Self.padX + CGFloat(c) * cellWidth
                    let widthPx = cellWidth * CGFloat(spanCols)

                    let isCursor = showCursor && Int(grid.cursorRow) == r && Int(grid.cursorCol) == c
                    let isSelected = Self.isCellSelected(row: Int32(r), col: Int32(c), span: Int32(spanCols), selection: selection)

                    let (fgColor, bgFill) = resolveCellColors(
                        cell: cellItem,
                        isCursorBlock: isCursor && cursorSolid,
                        isSelected: isSelected
                    )

                    let cellRect = CGRect(x: leftX, y: topY, width: widthPx + 0.4, height: cellHeight + 0.4)
                    if let bgFill {
                        context.fill(Path(cellRect), with: .color(bgFill))
                    }

                    if isCursor && !cursorSolid {
                        let hollow = cellRect.insetBy(dx: 0.8, dy: 0.8)
                        context.stroke(Path(hollow), with: .color(colors.termCursor), lineWidth: strokeW)
                    }

                    let glyph = cellItem.text
                    if !glyph.isEmpty && glyph != " " {
                        let effectiveFg = cellItem.isDim ? fgColor.opacity(0.68) : fgColor
                        var font = Font.system(
                            size: clampedFontPt,
                            weight: cellItem.isBold ? .bold : .regular,
                            design: .monospaced
                        )
                        if cellItem.isItalic {
                            font = font.italic()
                        }
                        let resolved = context.resolve(Text(glyph).font(font).foregroundStyle(effectiveFg))
                        context.draw(resolved, at: CGPoint(x: leftX, y: topY), anchor: .topLeading)
                    }

                    if cellItem.isUnderline {
                        var line = Path()
                        let y = topY + cellHeight - strokeW
                        line.move(to: CGPoint(x: leftX, y: y))
                        line.addLine(to: CGPoint(x: leftX + widthPx, y: y))
                        context.stroke(line, with: .color(fgColor), lineWidth: strokeW)
                    }

                    if cellItem.isStrikethrough {
                        var line = Path()
                        let y = topY + cellHeight * 0.52
                        line.move(to: CGPoint(x: leftX, y: y))
                        line.addLine(to: CGPoint(x: leftX + widthPx, y: y))
                        context.stroke(line, with: .color(fgColor), lineWidth: strokeW)
                    }

                    c += spanCols
                }
            }
        }
    }

    private func resolveCellColors(
        cell: TerminalCellItem,
        isCursorBlock: Bool,
        isSelected: Bool
    ) -> (fg: Color, bg: Color?) {
        var fg = colors.resolveTerminalColor(cell.foreground, isForeground: true)
        var bg: Color? = (cell.background == .default)
            ? nil
            : colors.resolveTerminalColor(cell.background, isForeground: false)

        if cell.isInverse {
            let actualBg = bg ?? colors.termBg
            bg = fg
            fg = actualBg
        }
        if isCursorBlock {
            bg = colors.termCursor
            fg = colors.primaryForeground
        } else if isSelected {
            bg = colors.termSelection
        }
        return (fg, bg)
    }

    private static func isCellSelected(
        row: Int32,
        col: Int32,
        span: Int32,
        selection: TerminalTextSelection?
    ) -> Bool {
        guard let sel = selection else { return false }
        let (sRow, sCol, eRow, eCol): (Int32, Int32, Int32, Int32) = {
            if sel.startRow < sel.endRow || (sel.startRow == sel.endRow && sel.startCol <= sel.endCol) {
                return (sel.startRow, sel.startCol, sel.endRow, sel.endCol)
            }
            return (sel.endRow, sel.endCol, sel.startRow, sel.startCol)
        }()

        for offset in 0..<span {
            let c = col + offset
            if row > sRow && row < eRow { return true }
            if sRow == eRow && row == sRow && c >= sCol && c <= eCol { return true }
            if sRow < eRow && row == sRow && c >= sCol { return true }
            if sRow < eRow && row == eRow && c <= eCol { return true }
        }
        return false
    }

    // MARK: - 手势：惯性回滚、长按拖拽二维选区与双指捏合字号

    private func scrollAndSelectionGesture(
        grid: TerminalGridSnapshot,
        cellWidth: CGFloat,
        cellHeight: CGFloat
    ) -> some Gesture {
        let longPressSelect = LongPressGesture(minimumDuration: 0.42)
            .sequenced(before: DragGesture(minimumDistance: 0))
            .onChanged { value in
                switch value {
                case .first(true):
                    UIImpactFeedbackGenerator(style: .medium).impactOccurred()
                    isSelectingDrag = true
                case .second(true, let drag):
                    guard let drag else { return }
                    let cur = pointToCell(drag.location, grid: grid, cellWidth: cellWidth, cellHeight: cellHeight)
                    if selectionAnchor == nil {
                        selectionAnchor = cur
                    }
                    if let anchor = selectionAnchor {
                        store.setSelection(
                            TerminalTextSelection(
                                startRow: anchor.row,
                                startCol: anchor.col,
                                endRow: cur.row,
                                endCol: cur.col
                            )
                        )
                    }
                default:
                    break
                }
            }
            .onEnded { _ in
                isSelectingDrag = false
                selectionAnchor = nil
            }

        let scrollDrag = DragGesture(minimumDistance: 6)
            .onChanged { value in
                guard !isSelectingDrag, store.selection == nil else { return }
                let totalDy = value.translation.height
                let deltaPx = totalDy - scrollPixelRemainder
                let lines = Int32((deltaPx / max(cellHeight, 8)).rounded(.towardZero))
                if lines != 0 {
                    scrollPixelRemainder += CGFloat(lines) * cellHeight
                    store.scrollBy(deltaLines: lines)
                }
            }
            .onEnded { _ in
                scrollPixelRemainder = 0
            }

        return longPressSelect.exclusively(before: scrollDrag)
    }

    private var pinchFontSizeGesture: some Gesture {
        MagnifyGesture()
            .onChanged { value in
                let base = pinchStartFontPt ?? store.fontSizePt
                if pinchStartFontPt == nil {
                    pinchStartFontPt = base
                }
                let nextPt = min(max(base * Double(value.magnification), 10.0), 20.0)
                store.setFontSize((nextPt * 2.0).rounded() / 2.0)
                presentTransientZoomHud()
            }
            .onEnded { _ in
                pinchStartFontPt = nil
            }
    }

    private func pointToCell(
        _ pt: CGPoint,
        grid: TerminalGridSnapshot,
        cellWidth: CGFloat,
        cellHeight: CGFloat
    ) -> (row: Int32, col: Int32) {
        let maxR = max(Int(grid.rows) - 1, 0)
        let maxC = max(Int(grid.cols) - 1, 0)
        let r = min(max(Int(floor((pt.y - Self.padY) / max(cellHeight, 1))), 0), maxR)
        let c = min(max(Int(floor((pt.x - Self.padX) / max(cellWidth, 1))), 0), maxC)
        return (Int32(r), Int32(c))
    }

    private func recomputeAndScheduleResize(size: CGSize, cell: (width: CGFloat, height: CGFloat)) {
        guard size.width > 24, size.height > 24 else { return }
        let usableW = max(size.width - Self.padX * 2, cell.width * 10)
        let usableH = max(size.height - Self.padY * 2, cell.height * 3)
        let cols = Int32(min(max(Int(floor(usableW / cell.width)), 16), 300))
        let rows = Int32(min(max(Int(floor(usableH / cell.height)), 4), 160))
        store.scheduleResize(rows: rows, cols: cols)
    }

    private func presentTransientZoomHud() {
        showZoomHud = true
        zoomHudTask?.cancel()
        zoomHudTask = Task { @MainActor in
            try? await Task.sleep(nanoseconds: 850_000_000)
            guard !Task.isCancelled else { return }
            showZoomHud = false
        }
    }
}
#endif
