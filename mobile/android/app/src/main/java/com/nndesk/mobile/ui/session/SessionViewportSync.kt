// @author kongweiguang
package com.nndesk.mobile.ui.session

import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import com.nndesk.mobile.bridge.RemoteSessionController

/**
 * 键盘展开遮挡时自动按当前光标归一化 `Y` 平滑上移视口、收起时复位平移的协调副作用。
 *
 * 设计原因：从 [RemoteSessionScreen] 拆出纯视口避让与键盘线缆指令派发，保持顶层会话屏幕单文件 <= 460 行。
 */
@Composable
internal fun SessionKeyboardOcclusionSyncEffect(
    fullWidthPx: Float,
    fullHeightPx: Float,
    rawBottomOccludedPx: Float,
    videoWidth: Int,
    videoHeight: Int,
    cursorU: Float,
    cursorV: Float,
    viewportTransform: ViewportTransform,
    onTransformChanged: (ViewportTransform) -> Unit,
) {
    val isKeyboardOccluding = rawBottomOccludedPx > 8f
    LaunchedEffect(isKeyboardOccluding, rawBottomOccludedPx) {
        if (!isKeyboardOccluding) {
            if (!viewportTransform.isZoomed && (viewportTransform.panX != 0f || viewportTransform.panY != 0f)) {
                onTransformChanged(ViewportTransform())
            }
        } else {
            val probeGeo = SessionViewportGeometry(
                containerWidthPx = fullWidthPx,
                containerHeightPx = fullHeightPx,
                rawRemoteWidth = videoWidth,
                rawRemoteHeight = videoHeight,
                rawTransform = viewportTransform,
                rawBottomOccludedPx = rawBottomOccludedPx,
            )
            val followed = probeGeo.followCursorInVisibleViewport(
                cursorU = cursorU,
                cursorV = cursorV,
                marginFraction = 0.14f,
            )
            if (followed != viewportTransform) {
                onTransformChanged(followed)
            }
        }
    }
}

/**
 * 将粘滞修饰键与虚拟键盘产生的线缆指令统一派发至远端会话控制器。
 *
 * 约束：`canSendInput == false` 时仅放行键抬起（`!cmd.pressed`）与 `ReleaseAllModifiers`，杜绝远端卡键。
 */
internal fun dispatchSessionKeyboardCommands(
    commands: List<KeyboardWireCommand>,
    canSendInput: Boolean,
    controller: RemoteSessionController,
) {
    for (cmd in commands) {
        when (cmd) {
            is KeyboardWireCommand.HidKey -> {
                if (canSendInput || !cmd.pressed) {
                    controller.sendKeyHid(cmd.hidUsage, cmd.pressed, cmd.modifiersMask)
                }
            }
            is KeyboardWireCommand.UnicodeText -> {
                if (canSendInput) controller.sendText(cmd.text)
            }
            KeyboardWireCommand.ReleaseAllModifiers -> {
                controller.releaseAllModifiers()
            }
        }
    }
}
