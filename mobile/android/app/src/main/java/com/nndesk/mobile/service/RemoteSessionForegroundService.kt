// @author kongweiguang
package com.nndesk.mobile.service

import android.Manifest
import android.app.Notification
import android.app.NotificationChannel
import android.app.NotificationManager
import android.app.PendingIntent
import android.app.Service
import android.content.Context
import android.content.Intent
import android.content.pm.PackageManager
import android.content.pm.ServiceInfo
import android.os.Build
import android.os.IBinder
import androidx.core.app.NotificationCompat
import androidx.core.content.ContextCompat
import com.nndesk.mobile.MainActivity
import com.nndesk.mobile.NnDeskApplication
import com.nndesk.mobile.R

/**
 * 远程桌面活跃会话轻量前台保活服务（适配 Android 14/15 `foregroundServiceType` 与 5s 前台提升强校验）。
 *
 * 核心职责与生命周期防崩保证：
 * 1. 维护全局 `ServiceLifecycleState` 状态机：未发起启动时 `stop()` 严格空操作，绝不乱调 `stopService`；
 * 2. 若 `ContextCompat.startForegroundService()` 已发出但 `onStartCommand` 尚未执行期间收到 `stop()`，
 *    绝不提前 `stopService`（否则触发 Android 15 `ForegroundServiceDidNotStartInTimeException`），
 *    而是标记 `pendingStopAfterPromote`，待 `onStartCommand` 先完成 `startForegroundCompat` 履约后同帧立即卸载；
 * 3. `onStartCommand` 任意分支（含 `ACTION_STOP_SERVICE` / `ACTION_DISCONNECT_NOW`）若当前实例尚未完成
 *    `startForeground`，均强制先执行一次 `startForegroundCompat` 再立刻 `stopForegroundCompat` + `stopSelf`。
 */
class RemoteSessionForegroundService : Service() {

    private var promotedInThisInstance: Boolean = false

    override fun onBind(intent: Intent?): IBinder? = null

    override fun onStartCommand(intent: Intent?, flags: Int, startId: Int): Int {
        when (intent?.action) {
            ACTION_STOP_SERVICE -> {
                ensureForegroundContractSatisfied(peerName = "远端电脑", micActive = false)
                stopForegroundAndResetState()
                return START_NOT_STICKY
            }

            ACTION_DISCONNECT_NOW -> {
                ensureForegroundContractSatisfied(peerName = "远端电脑", micActive = false)
                runCatching {
                    NnDeskApplication.from(this)
                        .consoleBridge
                        .disconnectAllSessions("user_notification_disconnect")
                }
                stopForegroundAndResetState()
                return START_NOT_STICKY
            }

            else -> {
                val peerName = intent?.getStringExtra(EXTRA_PEER_NAME)?.ifBlank { null } ?: "远端电脑"
                val micActive = intent?.getBooleanExtra(EXTRA_MIC_ACTIVE, false) == true
                promoteOrUpdateForeground(peerName = peerName, micActive = micActive)

                val stopImmediately = synchronized(stateLock) {
                    if (pendingStopAfterPromote) {
                        pendingStopAfterPromote = false
                        lifecycleState = ServiceLifecycleState.IDLE
                        true
                    } else {
                        lifecycleState = ServiceLifecycleState.FOREGROUND_ACTIVE
                        false
                    }
                }
                if (stopImmediately) {
                    stopForegroundCompat()
                    promotedInThisInstance = false
                    stopSelf()
                }
                return START_NOT_STICKY
            }
        }
    }

    override fun onTaskRemoved(rootIntent: Intent?) {
        // 用户从系统多任务卡片划掉进程时，同步触发底层断开以防被控端卡键或残留虚拟屏；
        // 再给后台关闭协程预留 <= 350ms 有界冲刷窗口，确保 `SessionClosing` 发出后才 `stopSelf()`。
        runCatching {
            NnDeskApplication.from(this)
                .consoleBridge
                .disconnectAllSessions("android_task_removed")
        }
        runCatching { SessionCloseFlush.awaitAllBlocking(SessionCloseFlush.TASK_REMOVED_FLUSH_MS) }
        stopForegroundAndResetState()
        super.onTaskRemoved(rootIntent)
    }

    override fun onDestroy() {
        promotedInThisInstance = false
        synchronized(stateLock) {
            pendingStopAfterPromote = false
            lifecycleState = ServiceLifecycleState.IDLE
        }
        super.onDestroy()
    }

    /**
     * 若当前服务实例尚未调用过 `startForeground`，先挂一次通知满足系统 `startForegroundService` 5s 契约。
     */
    private fun ensureForegroundContractSatisfied(peerName: String, micActive: Boolean) {
        if (!promotedInThisInstance) {
            promoteOrUpdateForeground(peerName = peerName, micActive = micActive)
        }
    }

    /**
     * 创建通知渠道并调用 `startForeground` 进入或更新前台保活状态。
     *
     * 约束：所有前台类型均被系统拒绝时不闪退，退化为普通远控通知并保持 `promotedInThisInstance = false`。
     */
    private fun promoteOrUpdateForeground(peerName: String, micActive: Boolean) {
        ensureNotificationChannel()
        val notification = buildSessionNotification(peerName)
        promotedInThisInstance = startForegroundCompat(notification, micActive)
        if (!promotedInThisInstance) {
            runCatching {
                (getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager)
                    ?.notify(NOTIFICATION_ID, notification)
            }
        }
    }

    /**
     * 退出前台通知、重置全局生命周期状态并销毁服务实例。
     */
    private fun stopForegroundAndResetState() {
        if (promotedInThisInstance) {
            stopForegroundCompat()
            promotedInThisInstance = false
        } else {
            runCatching {
                (getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager)?.cancel(NOTIFICATION_ID)
            }
        }
        synchronized(stateLock) {
            pendingStopAfterPromote = false
            lifecycleState = ServiceLifecycleState.IDLE
        }
        stopSelf()
    }

    /**
     * 按「媒体播放 + 麦克风 → 纯媒体播放」顺序尝试提升前台，返回是否成功。
     *
     * 设计原因：Android 14+ 应用处于后台（如锁屏后开启麦克风、会话重连触发更新）时，
     * 以 `microphone` 类型启动前台服务会抛 `SecurityException`；此时优雅回退到不含麦克风的基础远控前台，
     * 麦克风对讲可能被系统静音但远控主流程不闪退；仍失败（`ForegroundServiceStartNotAllowedException`）则返回 `false`。
     */
    private fun startForegroundCompat(notification: Notification, micActive: Boolean): Boolean {
        if (Build.VERSION.SDK_INT < Build.VERSION_CODES.Q) {
            return runCatching { startForeground(NOTIFICATION_ID, notification) }.isSuccess
        }
        val base = ServiceInfo.FOREGROUND_SERVICE_TYPE_MEDIA_PLAYBACK
        val micAllowed = micActive &&
            Build.VERSION.SDK_INT >= Build.VERSION_CODES.R &&
            ContextCompat.checkSelfPermission(this, Manifest.permission.RECORD_AUDIO) ==
            PackageManager.PERMISSION_GRANTED
        val candidates = if (micAllowed) {
            listOf(base or ServiceInfo.FOREGROUND_SERVICE_TYPE_MICROPHONE, base)
        } else {
            listOf(base)
        }
        for (type in candidates) {
            try {
                startForeground(NOTIFICATION_ID, notification, type)
                return true
            } catch (_: SecurityException) {
                // Android 14+ 后台不允许以麦克风类型启动，降级尝试下一个类型
            } catch (_: IllegalStateException) {
                // ForegroundServiceStartNotAllowedException 等后台启动限制
            } catch (_: IllegalArgumentException) {
                // 类型未在清单声明（防御性兜底）
            }
        }
        return false
    }

    private fun stopForegroundCompat() {
        runCatching { stopForeground(STOP_FOREGROUND_REMOVE) }
    }

    private fun ensureNotificationChannel() {
        val nm = getSystemService(Context.NOTIFICATION_SERVICE) as? NotificationManager ?: return
        if (nm.getNotificationChannel(CHANNEL_ID) != null) return
        val channel = NotificationChannel(
            CHANNEL_ID,
            getString(R.string.notif_channel_session_name),
            NotificationManager.IMPORTANCE_LOW,
        ).apply {
            description = getString(R.string.notif_channel_session_desc)
            setShowBadge(false)
        }
        nm.createNotificationChannel(channel)
    }

    private fun buildSessionNotification(peerName: String): Notification {
        val returnIntent = Intent(this, MainActivity::class.java).apply {
            flags = Intent.FLAG_ACTIVITY_SINGLE_TOP or Intent.FLAG_ACTIVITY_CLEAR_TOP
            putExtra(MainActivity.EXTRA_RETURN_TO_SESSION, true)
        }
        val returnPending = PendingIntent.getActivity(
            this,
            1001,
            returnIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        val disconnectIntent = Intent(this, RemoteSessionForegroundService::class.java).apply {
            action = ACTION_DISCONNECT_NOW
        }
        val disconnectPending = PendingIntent.getService(
            this,
            1002,
            disconnectIntent,
            PendingIntent.FLAG_UPDATE_CURRENT or PendingIntent.FLAG_IMMUTABLE,
        )

        return NotificationCompat.Builder(this, CHANNEL_ID)
            .setSmallIcon(R.drawable.ic_notification_remote)
            .setContentTitle("正在远控 $peerName")
            .setContentText("端到端加密低延迟连接保持中")
            .setOngoing(true)
            .setOnlyAlertOnce(true)
            .setCategory(NotificationCompat.CATEGORY_SERVICE)
            .setContentIntent(returnPending)
            .addAction(0, getString(R.string.notif_action_return), returnPending)
            .addAction(0, getString(R.string.notif_action_disconnect), disconnectPending)
            .build()
    }

    companion object {
        private enum class ServiceLifecycleState {
            IDLE,
            START_REQUESTED,
            FOREGROUND_ACTIVE,
        }

        private const val CHANNEL_ID = "nndesk_remote_session"
        private const val NOTIFICATION_ID = 4201

        const val ACTION_START_OR_UPDATE = "com.nndesk.mobile.action.START_OR_UPDATE_SESSION"
        const val ACTION_STOP_SERVICE = "com.nndesk.mobile.action.STOP_SESSION_SERVICE"
        const val ACTION_DISCONNECT_NOW = "com.nndesk.mobile.action.DISCONNECT_SESSION_NOW"

        private const val EXTRA_PEER_NAME = "extra_peer_name"
        private const val EXTRA_MIC_ACTIVE = "extra_mic_active"

        private val stateLock = Any()
        private var lifecycleState = ServiceLifecycleState.IDLE
        private var pendingStopAfterPromote = false

        /**
         * 启动或更新远控前台通知状态。
         */
        fun startOrUpdate(context: Context, peerName: String, micActive: Boolean = false) {
            val appCtx = context.applicationContext
            val intent = Intent(appCtx, RemoteSessionForegroundService::class.java).apply {
                action = ACTION_START_OR_UPDATE
                putExtra(EXTRA_PEER_NAME, peerName)
                putExtra(EXTRA_MIC_ACTIVE, micActive)
            }
            synchronized(stateLock) {
                pendingStopAfterPromote = false
                if (lifecycleState == ServiceLifecycleState.IDLE) {
                    lifecycleState = ServiceLifecycleState.START_REQUESTED
                }
            }
            runCatching {
                ContextCompat.startForegroundService(appCtx, intent)
            }.onFailure {
                synchronized(stateLock) {
                    lifecycleState = ServiceLifecycleState.IDLE
                    pendingStopAfterPromote = false
                }
            }
        }

        /**
         * 安全请求停止远控前台保活服务：
         * - 若从未启动（`IDLE`），直接返回不触碰系统服务；
         * - 若 `startForegroundService` 已入队但尚未执行 `startForeground`（`START_REQUESTED`），
         *   仅置位 `pendingStopAfterPromote`，由 `onStartCommand` 完成前台履约后同帧卸载；
         * - 若已处于 `FOREGROUND_ACTIVE`，派发 `ACTION_STOP_SERVICE` 平滑退出前台并停止服务。
         */
        fun stop(context: Context) {
            val appCtx = context.applicationContext
            val dispatchStopIntent = synchronized(stateLock) {
                when (lifecycleState) {
                    ServiceLifecycleState.IDLE -> false
                    ServiceLifecycleState.START_REQUESTED -> {
                        pendingStopAfterPromote = true
                        false
                    }
                    ServiceLifecycleState.FOREGROUND_ACTIVE -> {
                        pendingStopAfterPromote = true
                        true
                    }
                }
            }
            if (dispatchStopIntent) {
                runCatching {
                    val stopIntent = Intent(appCtx, RemoteSessionForegroundService::class.java).apply {
                        action = ACTION_STOP_SERVICE
                    }
                    appCtx.startService(stopIntent)
                }.onFailure {
                    runCatching {
                        appCtx.stopService(Intent(appCtx, RemoteSessionForegroundService::class.java))
                    }
                }
            }
        }
    }
}
