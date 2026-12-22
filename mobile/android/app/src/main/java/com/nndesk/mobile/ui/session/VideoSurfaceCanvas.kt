// @author kongweiguang
package com.nndesk.mobile.ui.session

import android.app.Activity
import android.content.Context
import android.content.ContextWrapper
import android.content.pm.ActivityInfo
import android.os.Handler
import android.os.Looper
import android.view.Choreographer
import android.view.Display
import android.view.Gravity
import android.view.SurfaceHolder
import android.view.SurfaceView
import android.view.View
import android.view.WindowManager
import android.widget.FrameLayout
import androidx.compose.foundation.background
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.runtime.Composable
import androidx.compose.runtime.DisposableEffect
import androidx.compose.runtime.SideEffect
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberUpdatedState
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clipToBounds
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.platform.LocalView
import androidx.compose.ui.viewinterop.AndroidView
import androidx.core.view.WindowCompat
import androidx.core.view.WindowInsetsCompat
import androidx.core.view.WindowInsetsControllerCompat
import com.nndesk.mobile.bridge.RemoteSessionController
import com.nndesk.mobile.bridge.SurfacePresentationCutoff
import com.nndesk.mobile.theme.NnDeskTheme
import kotlin.math.roundToInt

/**
 * 远程桌面会话窗口沉浸式横竖屏、系统栏隐藏、刘海挖孔延展与屏幕常亮生命周期控制器：
 * - 默认进入会话自动锁定 `SENSOR_LANDSCAPE` 横屏并隐藏状态栏与导航栏（边缘内滑可临时唤出半透系统栏）；
 * - 支持用户在控制中心手动切换竖屏（`PORTRAIT`）与横屏；
 * - 离开远控页面时精确还原进入前的屏幕方向、系统栏显隐、挖孔模式与息屏策略，绝不污染主控台页面。
 */
@Composable
fun SessionWindowImmersiveEffect(landscapeLocked: Boolean) {
    val context = LocalContext.current
    val view = LocalView.current
    if (view.isInEditMode) return

    val activity = remember(context) { context.findActivity() }

    // 记录进入会话前的原始窗口状态以便退出时无损恢复
    DisposableEffect(activity, view) {
        val prevOrientation = activity?.requestedOrientation ?: ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
        val prevKeepScreenOn = view.keepScreenOn
        val window = activity?.window
        val prevCutoutMode = window?.attributes?.layoutInDisplayCutoutMode

        view.keepScreenOn = true
        if (window != null) {
            WindowCompat.setDecorFitsSystemWindows(window, false)
            val attrs = window.attributes
            attrs.layoutInDisplayCutoutMode =
                WindowManager.LayoutParams.LAYOUT_IN_DISPLAY_CUTOUT_MODE_SHORT_EDGES
            window.attributes = attrs

            val controller = WindowCompat.getInsetsController(window, view)
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.hide(WindowInsetsCompat.Type.systemBars())
        }

        onDispose {
            view.keepScreenOn = prevKeepScreenOn
            if (activity != null && !activity.isChangingConfigurations) {
                activity.requestedOrientation = if (
                    prevOrientation == ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE ||
                    prevOrientation == ActivityInfo.SCREEN_ORIENTATION_LANDSCAPE
                ) {
                    ActivityInfo.SCREEN_ORIENTATION_UNSPECIFIED
                } else {
                    prevOrientation
                }
            }
            if (window != null) {
                if (prevCutoutMode != null) {
                    val attrs = window.attributes
                    attrs.layoutInDisplayCutoutMode = prevCutoutMode
                    window.attributes = attrs
                }
                WindowCompat.getInsetsController(window, view)
                    .show(WindowInsetsCompat.Type.systemBars())
            }
        }
    }

    // 响应控制中心「横竖屏切换」实时变更 Activity 方向并维持沉浸式系统栏隐藏
    SideEffect {
        if (activity != null) {
            val targetOrientation = if (landscapeLocked) {
                ActivityInfo.SCREEN_ORIENTATION_SENSOR_LANDSCAPE
            } else {
                ActivityInfo.SCREEN_ORIENTATION_PORTRAIT
            }
            if (activity.requestedOrientation != targetOrientation) {
                activity.requestedOrientation = targetOrientation
            }
            val controller = WindowCompat.getInsetsController(activity.window, view)
            controller.systemBarsBehavior =
                WindowInsetsControllerCompat.BEHAVIOR_SHOW_TRANSIENT_BARS_BY_SWIPE
            controller.hide(WindowInsetsCompat.Type.systemBars())
        }
    }
}

/**
 * 读取本机物理显示屏支持的真实最高刷新率（Hz），供控制中心动态开放 `30 / 60 / 90 / 120 fps` 档位。
 */
@Composable
fun rememberDeviceMaxRefreshHz(): Float {
    val context = LocalContext.current
    val view = LocalView.current
    return remember(context, view) {
        if (view.isInEditMode) {
            60f
        } else {
            resolveDisplayMaxRefreshHz(view.display ?: context.findActivity()?.windowManager?.defaultDisplaySafe())
        }
    }
}

/**
 * 零拷贝硬件解码 `SurfaceView` 视频渲染画布：
 * 1. 采用原生 `FrameLayout(clipChildren = true)` 承载固定 `baseVideoRect` 像素尺寸的 `SurfaceView`：
 *    当底部弹出内置 PC 键盘或系统输入法使外层可视容器高度缩小时，既在硬件图层级严格裁剪底部边界防溢出，
 *    又保持 `SurfaceView` 本身宽高恒定不变，彻底避免键盘开合触发 `surfaceChanged` 重建解码器；
 * 2. 通过 `scaleX / scaleY / translationX / surfaceTranslationYInVisibleBox` 实时驱动无级缩放与键盘避让上移，
 *    保证硬解画面与 [SessionViewportGeometry.videoRect] 达到 `0.0px` 绝对重合；
 * 3. **生命周期铁律**：`surfaceDestroyed` 与组件销毁时同步立即调用 `controller.detachSurface()`。
 */
/**
 * 在 doFrame 同步采样 release 水位，再把不可变 cutoff 交给主队列提交。
 * 公开 SDK 没有 `CALLBACK_COMMIT`，因此用 frame callback 后的主队列转交表示 post-composition；
 * 后释放的帧不会被旧 cutoff 排空，没有新帧时 Rust 返回 false，不产生 Ownership 事件。
 */
internal class PostCompositionFramePump(
    private val choreographer: Choreographer,
    private val handler: Handler = Handler(Looper.getMainLooper()),
    private val captureCutoff: () -> SurfacePresentationCutoff?,
    private val onCommit: (SurfacePresentationCutoff) -> Unit,
) {
    @Volatile
    private var running = false
    private val pendingCommits = java.util.concurrent.CopyOnWriteArraySet<Runnable>()

    private inner class CommitAction(
        private val cutoff: SurfacePresentationCutoff,
    ) : Runnable {
        override fun run() {
            pendingCommits.remove(this)
            if (!running) return
            runCatching { onCommit(cutoff) }
            if (running) schedule()
        }
    }

    private val frameCallback = Choreographer.FrameCallback {
        if (!running) return@FrameCallback
        // 必须在本 callback 内同步采样，不能等到 commitAction 才读取最新水位。
        val cutoff = runCatching { captureCutoff() }.getOrNull()
        if (cutoff == null || cutoff.releaseWatermark <= 0L) {
            if (running) schedule()
            return@FrameCallback
        }
        val action = CommitAction(cutoff)
        pendingCommits.add(action)
        if (!handler.post(action)) {
            pendingCommits.remove(action)
            if (running) schedule()
        }
    }

    /** 启动后每个显示帧最多执行一次队列提交， release 本身不触发此泵。 */
    fun start() {
        if (running) return
        running = true
        schedule()
    }

    /** 同步摘除 frame 与所有已采样 cutoff 的主队列回调，配合 Rust 代次围栏阻断迟到提交。 */
    fun stop() {
        running = false
        choreographer.removeFrameCallback(frameCallback)
        pendingCommits.forEach { handler.removeCallbacks(it) }
        pendingCommits.clear()
    }

    private fun schedule() {
        if (running) {
            choreographer.postFrameCallback(frameCallback)
        }
    }
}

@Composable
fun VideoSurfaceCanvas(
    controller: RemoteSessionController,
    geometry: SessionViewportGeometry,
    modifier: Modifier = Modifier,
) {
    val colors = NnDeskTheme.colors
    val latestController = rememberUpdatedState(controller)

    DisposableEffect(controller) {
        onDispose {
            controller.detachSurface()
        }
    }

    val baseRect = geometry.baseVideoRect
    val baseWidthPx = baseRect.width.roundToInt().coerceAtLeast(1)
    val baseHeightPx = baseRect.height.roundToInt().coerceAtLeast(1)
    val zoom = geometry.transform.zoom
    val panX = geometry.transform.panX
    val surfaceTransY = geometry.surfaceTranslationYInVisibleBox

    Box(
        modifier = modifier
            .fillMaxSize()
            .clipToBounds()
            .background(colors.videoCanvasBackdrop),
        contentAlignment = Alignment.Center,
    ) {
        if (!baseRect.isEmpty) {
            AndroidView(
                modifier = Modifier
                    .fillMaxSize()
                    .clipToBounds(),
                factory = { ctx ->
                    val surfaceView = SurfaceView(ctx).apply {
                        // API 28+ 没有可用的 AMediaCodecOnFrameRendered，使用 traversal 后的主队列信号而非 release 推测呈现。
                        val presentationPump = PostCompositionFramePump(
                            choreographer = Choreographer.getInstance(),
                            captureCutoff = { latestController.value.captureSurfacePresentationCutoff() },
                            onCommit = { cutoff -> latestController.value.commitSurfacePresentation(cutoff) },
                        )
                        addOnLayoutChangeListener { v, left, top, right, bottom, _, _, _, _ ->
                            val w = (right - left).toFloat()
                            val h = (bottom - top).toFloat()
                            if (w > 0f && h > 0f) {
                                v.pivotX = w * 0.5f
                                v.pivotY = h * 0.5f
                            }
                        }
                        holder.addCallback(
                            object : SurfaceHolder.Callback {
                                override fun surfaceCreated(h: SurfaceHolder) {
                                    val frame = h.surfaceFrame
                                    val w = frame.width().coerceAtLeast(1)
                                    val ht = frame.height().coerceAtLeast(1)
                                    latestController.value.attachSurface(h.surface, w, ht)
                                    presentationPump.start()
                                }

                                override fun surfaceChanged(
                                    h: SurfaceHolder,
                                    format: Int,
                                    width: Int,
                                    height: Int,
                                ) {
                                    latestController.value.attachSurface(
                                        h.surface,
                                        width.coerceAtLeast(1),
                                        height.coerceAtLeast(1),
                                    )
                                    presentationPump.start()
                                }

                                override fun surfaceDestroyed(h: SurfaceHolder) {
                                    presentationPump.stop()
                                    // 把回调自己的 Surface 传给槽位，旧 View 迟到的销毁不会误拆新 Surface。
                                    latestController.value.detachSurface(h.surface)
                                }
                            },
                        )
                        addOnAttachStateChangeListener(object : View.OnAttachStateChangeListener {
                            override fun onViewAttachedToWindow(v: View) = Unit
                            override fun onViewDetachedFromWindow(v: View) {
                                presentationPump.stop()
                            }
                        })
                    }
                    FrameLayout(ctx).apply {
                        clipChildren = true
                        clipToPadding = true
                        addView(
                            surfaceView,
                            FrameLayout.LayoutParams(baseWidthPx, baseHeightPx, Gravity.CENTER),
                        )
                    }
                },
                update = { container ->
                    val surfaceView = container.getChildAt(0) as? SurfaceView ?: return@AndroidView
                    val lp = surfaceView.layoutParams as? FrameLayout.LayoutParams
                    if (lp != null && (lp.width != baseWidthPx || lp.height != baseHeightPx)) {
                        lp.width = baseWidthPx
                        lp.height = baseHeightPx
                        lp.gravity = Gravity.CENTER
                        surfaceView.layoutParams = lp
                    }
                    if (surfaceView.width > 0 && surfaceView.height > 0) {
                        surfaceView.pivotX = surfaceView.width * 0.5f
                        surfaceView.pivotY = surfaceView.height * 0.5f
                    }
                    surfaceView.scaleX = zoom
                    surfaceView.scaleY = zoom
                    surfaceView.translationX = panX
                    surfaceView.translationY = surfaceTransY
                },
            )
        }
    }
}

/**
 * 递归剥离 [ContextWrapper] 查找宿主 [Activity]。
 */
internal tailrec fun Context.findActivity(): Activity? =
    when (this) {
        is Activity -> this
        is ContextWrapper -> baseContext.findActivity()
        else -> null
    }

@Suppress("DEPRECATION")
private fun WindowManager.defaultDisplaySafe(): Display? = defaultDisplay

private fun resolveDisplayMaxRefreshHz(display: Display?): Float {
    if (display == null) return 60f
    val maxSupported = display.supportedModes.maxOfOrNull { it.refreshRate } ?: display.refreshRate
    return if (maxSupported.isFinite() && maxSupported >= 30f) maxSupported else 60f
}
