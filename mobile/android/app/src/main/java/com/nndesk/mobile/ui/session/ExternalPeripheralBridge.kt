// @author kongweiguang
package com.nndesk.mobile.ui.session

import android.view.InputDevice
import android.view.KeyEvent as AndroidKeyEvent
import androidx.compose.ui.input.pointer.PointerButtons
import androidx.compose.ui.input.pointer.PointerEvent
import androidx.compose.ui.input.pointer.PointerEventType
import androidx.compose.ui.input.pointer.PointerInputChange
import androidx.compose.ui.input.pointer.isBackPressed
import androidx.compose.ui.input.pointer.isForwardPressed
import androidx.compose.ui.input.pointer.isPrimaryPressed
import androidx.compose.ui.input.pointer.isSecondaryPressed
import androidx.compose.ui.input.pointer.isTertiaryPressed
import com.nndesk.mobile.bridge.RemoteMouseButton
import com.nndesk.mobile.bridge.RemoteSessionController
import com.nndesk.mobile.bridge.SessionInteractionMode

/**
 * 蓝牙 / USB 物理鼠标与实体硬件键盘直通桥接器（`ExternalPeripheralBridge.kt`）：
 * 1. 检测外接鼠标悬停、五键按下抬起与滚轮滚动，精准映射至视口归一化坐标并自动通知上层收起软键盘栏；
 * 2. 识别外接实体全键盘 `KeyEvent`（排除虚拟软键盘与系统音量键），转换为 USB HID Usage Page `0x07` 成对转发；
 * 3. 在观看模式（`VIEW_ONLY`）或非推流阶段仅拦截新的 `DOWN`/`MOVE`，对已在远端按下的按键/鼠标键**必须放行抬起**，
 *    根治「按住时切入观看模式/断线 → 抬起被吞 → 远端永久卡键」。
 */
internal fun handleExternalMousePointerEvent(
    event: PointerEvent,
    firstChange: PointerInputChange,
    heldRemoteMask: Int,
    canSendRemote: Boolean,
    displayId: Int,
    geometry: SessionViewportGeometry,
    fallbackCursorU: Float,
    fallbackCursorV: Float,
    controller: RemoteSessionController,
    onCursorMoved: (Float, Float) -> Unit,
    onClickCompleted: () -> Unit,
    onExternalMouseDetected: () -> Unit,
): Int {
    onExternalMouseDetected()
    val pos = firstChange.position
    val mapped = geometry.containerToUnit(pos.x, pos.y, clampToBounds = true)
    if (mapped != null) {
        onCursorMoved(mapped.first, mapped.second)
        if (canSendRemote && event.type == PointerEventType.Move) {
            controller.sendMouseMoveUnit(displayId, mapped.first, mapped.second)
        }
    }

    val targetU = mapped?.first ?: fallbackCursorU
    val targetV = mapped?.second ?: fallbackCursorV
    val (transitions, nextHeld) = reconcileMouseButtons(heldRemoteMask, event.buttons.toRemoteMask(), canSendRemote)
    for ((btn, pressed) in transitions) {
        controller.sendMouseButtonUnit(btn, pressed, displayId, targetU, targetV)
        if (!pressed && canSendRemote) onClickCompleted()
    }

    if (canSendRemote && event.type == PointerEventType.Scroll) {
        val scroll = firstChange.scrollDelta
        val wx = (-scroll.x * 120f).toInt()
        val wy = (-scroll.y * 120f).toInt()
        if (wx != 0 || wy != 0) {
            controller.sendMouseWheel(wx, wy, highRes = true)
        }
    }

    event.changes.forEach { it.consume() }
    return nextHeld
}

/** 远端鼠标键在位图中的比特（按 [RemoteMouseButton.ordinal] 置位）。 */
internal fun remoteButtonBit(button: RemoteMouseButton): Int = 1 shl button.ordinal

/** 将 Compose 物理鼠标按键状态折叠为远端按键位图。 */
internal fun PointerButtons.toRemoteMask(): Int {
    var mask = 0
    if (isPrimaryPressed) mask = mask or remoteButtonBit(RemoteMouseButton.LEFT)
    if (isSecondaryPressed) mask = mask or remoteButtonBit(RemoteMouseButton.RIGHT)
    if (isTertiaryPressed) mask = mask or remoteButtonBit(RemoteMouseButton.MIDDLE)
    if (isBackPressed) mask = mask or remoteButtonBit(RemoteMouseButton.BACK)
    if (isForwardPressed) mask = mask or remoteButtonBit(RemoteMouseButton.FORWARD)
    return mask
}

/**
 * 纯函数：对比「远端已按下位图」与「本帧物理按下位图」，给出需转发的按键迁移与新的远端位图。
 *
 * 约束：`canSend == true` 时按下与抬起均转发；`canSend == false` 时**只放行抬起**（仅对远端确已按下的键），
 * 新按下一律吞掉且不计入远端位图，保证解锁后不会补发孤立的抬起。
 */
internal fun reconcileMouseButtons(
    heldMask: Int,
    currentMask: Int,
    canSend: Boolean,
): Pair<List<Pair<RemoteMouseButton, Boolean>>, Int> {
    val out = ArrayList<Pair<RemoteMouseButton, Boolean>>(2)
    var next = heldMask
    for (btn in RemoteMouseButton.entries) {
        val bit = remoteButtonBit(btn)
        val wasHeld = heldMask and bit != 0
        val nowDown = currentMask and bit != 0
        if (wasHeld && !nowDown) {
            out += btn to false
            next = next and bit.inv()
        } else if (!wasHeld && nowDown && canSend) {
            out += btn to true
            next = next or bit
        }
    }
    return out to next
}

/**
 * 物理键盘远端按下态门闩：记录已发往远端且尚未抬起的 HID 键码。
 *
 * 设计原因：用户按住 `Shift` 时切入观看模式或断线，旧逻辑会把 `KEY_UP` 一并拦截导致远端永久卡键；
 * 门闩保证不可发送时仅吞新 `DOWN`，已按下键的 `UP` 始终放行，并支持销毁时一次性排空补发抬起。
 */
internal class HardwareKeyLatch {
    private val held = LinkedHashSet<Int>()

    /** 返回本次按键事件是否应转发到远端，并同步维护按下集合。 */
    fun shouldForward(hidUsage: Int, isDown: Boolean, canSend: Boolean): Boolean =
        if (isDown) {
            if (canSend) {
                held += hidUsage
                true
            } else {
                false
            }
        } else {
            held.remove(hidUsage)
        }

    /** 取出并清空全部仍按下的键码（供销毁/切模式时补发抬起）。 */
    fun drainHeld(): List<Int> {
        val out = held.toList()
        held.clear()
        return out
    }
}

/**
 * 拦截并直通蓝牙/USB 物理键盘硬件按键，系统音量键与返回键放行交由系统或上层回退守卫处理。
 */
internal fun handleHardwareKeyEvent(
    nativeEvent: AndroidKeyEvent,
    canSend: Boolean,
    baseModifiersMask: Int,
    controller: RemoteSessionController,
    keyLatch: HardwareKeyLatch,
    onExternalKeyboard: () -> Unit,
): Boolean {
    val dev = nativeEvent.device
    val isPhysicalKeyboard = dev != null &&
        !dev.isVirtual &&
        (dev.sources and InputDevice.SOURCE_KEYBOARD) == InputDevice.SOURCE_KEYBOARD &&
        dev.keyboardType == InputDevice.KEYBOARD_TYPE_ALPHABETIC

    if (!isPhysicalKeyboard) return false
    if (nativeEvent.keyCode == AndroidKeyEvent.KEYCODE_VOLUME_UP ||
        nativeEvent.keyCode == AndroidKeyEvent.KEYCODE_VOLUME_DOWN ||
        nativeEvent.keyCode == AndroidKeyEvent.KEYCODE_VOLUME_MUTE ||
        nativeEvent.keyCode == AndroidKeyEvent.KEYCODE_BACK
    ) {
        return false
    }

    onExternalKeyboard()

    val hid = HidKeyCatalog.androidKeyCodeToHid(nativeEvent.keyCode) ?: return !canSend
    val action = nativeEvent.action
    if (action != AndroidKeyEvent.ACTION_DOWN && action != AndroidKeyEvent.ACTION_UP) {
        return !canSend
    }
    val isDown = action == AndroidKeyEvent.ACTION_DOWN
    // 不可发送时仅吞新 DOWN；已按下键的 UP 必须放行，防止远端卡键
    if (!keyLatch.shouldForward(hid, isDown, canSend)) return true
    var mask = baseModifiersMask
    if (nativeEvent.isShiftPressed) mask = mask or SessionModifierKey.Shift.flagBit
    if (nativeEvent.isCtrlPressed) mask = mask or SessionModifierKey.Ctrl.flagBit
    if (nativeEvent.isAltPressed) mask = mask or SessionModifierKey.Alt.flagBit
    if (nativeEvent.isMetaPressed) mask = mask or SessionModifierKey.Win.flagBit

    controller.sendKeyHid(
        hidUsage = hid,
        pressed = isDown,
        modifiersMask = mask,
    )
    return true
}

internal fun SessionInteractionMode.toPureMode(): SessionControlMode =
    when (this) {
        SessionInteractionMode.POINTER -> SessionControlMode.Trackpad
        SessionInteractionMode.TOUCH -> SessionControlMode.DirectTouch
        SessionInteractionMode.SCROLL -> SessionControlMode.SnugScroll
        SessionInteractionMode.VIEW_ONLY -> SessionControlMode.ViewOnly
    }

internal fun SessionMouseButton.toBridgeButton(): RemoteMouseButton =
    when (this) {
        SessionMouseButton.Left -> RemoteMouseButton.LEFT
        SessionMouseButton.Right -> RemoteMouseButton.RIGHT
        SessionMouseButton.Middle -> RemoteMouseButton.MIDDLE
        SessionMouseButton.Back -> RemoteMouseButton.BACK
        SessionMouseButton.Forward -> RemoteMouseButton.FORWARD
    }
