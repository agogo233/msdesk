// @author kongweiguang
package com.nndesk.mobile.service

import java.util.concurrent.ConcurrentHashMap
import kotlinx.coroutines.Job
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeoutOrNull

/**
 * 会话关闭冲刷登记簿：登记每个正在后台发送 `SessionClosing` / 释放修饰键的关闭协程，
 * 供前台服务 `onTaskRemoved` 在 `stopSelf()` 前做**有界短阻塞**等待。
 *
 * 设计原因：用户划掉多任务卡片后进程随时可能被回收，若立即 `stopSelf()`，后台关闭协程可能来不及把
 * `SessionClosing` 发到被控端，导致远端残留卡键与虚拟屏；但无限等待又会拖慢系统回收甚至 ANR，
 * 因此等待上限固定为 [TASK_REMOVED_FLUSH_MS]（350ms），超时即放弃。
 */
object SessionCloseFlush {
    /** `onTaskRemoved` 冲刷窗口上限（毫秒）。 */
    const val TASK_REMOVED_FLUSH_MS: Long = 350L

    private val pending: MutableSet<Job> = ConcurrentHashMap.newKeySet()

    /** 登记一个关闭协程，完成后自动注销。 */
    fun track(job: Job) {
        pending += job
        job.invokeOnCompletion { pending -= job }
    }

    /** 当前仍在冲刷中的关闭协程数量（诊断/测试用）。 */
    fun pendingCount(): Int = pending.count { it.isActive }

    /**
     * 阻塞当前线程至多 [timeoutMs] 等待全部已登记关闭协程完成；返回 `true` 表示在窗口内全部冲刷完毕。
     */
    fun awaitAllBlocking(timeoutMs: Long = TASK_REMOVED_FLUSH_MS): Boolean = runBlocking {
        withTimeoutOrNull(timeoutMs.coerceAtLeast(0L)) {
            pending.toList().forEach { it.join() }
            true
        } ?: false
    }
}
