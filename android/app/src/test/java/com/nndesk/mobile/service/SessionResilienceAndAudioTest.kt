// @author kongweiguang
package com.nndesk.mobile.service

import com.nndesk.mobile.bridge.RemoteMouseButton
import com.nndesk.mobile.bridge.RemoteSessionUiState
import com.nndesk.mobile.bridge.RustCoreMappers.toCoreMode
import com.nndesk.mobile.bridge.RustCoreMappers.toUiMode
import com.nndesk.mobile.bridge.SessionElevationCoordinator
import com.nndesk.mobile.bridge.SessionElevationPolicy
import com.nndesk.mobile.bridge.SessionInteractionMode
import com.nndesk.mobile.core.MobileInteractionMode
import com.nndesk.mobile.ui.session.HardwareKeyLatch
import com.nndesk.mobile.ui.session.reconcileMouseButtons
import com.nndesk.mobile.ui.session.remoteButtonBit
import java.util.concurrent.CountDownLatch
import java.util.concurrent.CopyOnWriteArrayList
import java.util.concurrent.TimeUnit
import java.util.concurrent.atomic.AtomicBoolean
import java.util.concurrent.atomic.AtomicInteger
import java.util.concurrent.atomic.AtomicLong
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.launch
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

/**
 * 覆盖 P0/P1 底层韧性与防卡键闭环的 JVM 单元测试：
 * 1. [SessionAudioPump] 切句柄热重启、快速开关麦克风无硬件重叠争抢、[PlaybackSilenceGate] 静音低功耗门控；
 * 2. [reconcileMouseButtons] 与 [HardwareKeyLatch] 在 `canSend == false` 时仅放行已按下键抬起；
 * 3. [SessionElevationPolicy] / [SessionElevationCoordinator] UIPI 被动探测、服务接管、代次守卫与超时复位；
 * 4. [SessionCloseFlush] 有界冲刷窗口；[mergeUiMode] 保留本地单指滚屏选择。
 */
class SessionResilienceAndAudioTest {

    @Test
    fun `audio pump switches handles safely and never overlaps mic hardware on rapid toggles`() {
        val activeTracks = AtomicInteger(0)
        val maxConcurrentTracks = AtomicInteger(0)
        val activeRecords = AtomicInteger(0)
        val maxConcurrentRecords = AtomicInteger(0)
        val lastPulledHandle = AtomicLong(0L)
        val switchedLatch = CountDownLatch(1)

        val fakeHw = object : AudioHardware {
            override fun openTrack(sampleRate: Int, framesPer10ms: Int): PlaybackSink {
                val cur = activeTracks.incrementAndGet()
                maxConcurrentTracks.accumulateAndGet(cur, ::maxOf)
                return object : PlaybackSink {
                    private var playing = false
                    override fun play() { playing = true }
                    override fun isPlaying(): Boolean = playing
                    override fun write(buffer: ShortArray, offset: Int, samples: Int): Int {
                        Thread.sleep(2L)
                        return samples
                    }
                    override fun pauseAndFlush() { playing = false }
                    override fun release() { activeTracks.decrementAndGet() }
                }
            }

            override fun openRecord(sampleRate: Int, framesPer10ms: Int): CaptureSource {
                val cur = activeRecords.incrementAndGet()
                maxConcurrentRecords.accumulateAndGet(cur, ::maxOf)
                return object : CaptureSource {
                    override fun start() = Unit
                    override fun read(buffer: ShortArray, samples: Int): Int {
                        Thread.sleep(5L)
                        return samples
                    }
                    override fun release() { activeRecords.decrementAndGet() }
                }
            }
        }

        val pump = SessionAudioPump(
            pullPlaybackPcm16 = { handle, out, frames ->
                lastPulledHandle.set(handle)
                if (handle == 202L) switchedLatch.countDown()
                out[0] = 1024
                frames
            },
            pushMicPcm16 = { _, _, _ -> true },
            hardware = fakeHw,
        )

        pump.setPlaybackActive(101L, true)
        assertEquals(101L, pump.playbackHandle)
        pump.setPlaybackActive(202L, true)
        assertEquals(202L, pump.playbackHandle)
        assertTrue("切会话句柄后应实际从新句柄拉流", switchedLatch.await(1, TimeUnit.SECONDS))
        assertEquals(202L, lastPulledHandle.get())
        assertEquals("旧 AudioTrack 释放后才可打开新实例", 1, maxConcurrentTracks.get())

        repeat(4) { i ->
            pump.setMicCaptureActive(202L + i, true)
            pump.setMicCaptureActive(202L + i, false)
        }
        pump.shutdown()
        assertEquals("快速开关麦克风不得并发持有两个 AudioRecord", 1, maxConcurrentRecords.get())
        assertEquals(0, activeTracks.get())
        assertEquals(0, activeRecords.get())
    }

    @Test
    fun `audio pump retries AudioTrack partial writes with advancing offsets`() {
        val writes = CopyOnWriteArrayList<Triple<Int, Int, Int>>()
        val completedFirstBlock = CountDownLatch(1)
        val fakeHw = object : AudioHardware {
            override fun openTrack(sampleRate: Int, framesPer10ms: Int): PlaybackSink =
                object : PlaybackSink {
                    private var playing = false
                    override fun play() { playing = true }
                    override fun isPlaying(): Boolean = playing
                    override fun write(buffer: ShortArray, offset: Int, samples: Int): Int {
                        val written = minOf(100, samples)
                        writes += Triple(offset, samples, written)
                        if (offset == 900 && samples == 60) completedFirstBlock.countDown()
                        return written
                    }
                    override fun pauseAndFlush() { playing = false }
                    override fun release() = Unit
                }

            override fun openRecord(sampleRate: Int, framesPer10ms: Int): CaptureSource =
                object : CaptureSource {
                    override fun start() = Unit
                    override fun read(buffer: ShortArray, samples: Int): Int = samples
                    override fun release() = Unit
                }
        }
        val pump = SessionAudioPump(
            pullPlaybackPcm16 = { _, out, frames ->
                out[0] = 1024
                frames
            },
            pushMicPcm16 = { _, _, _ -> false },
            hardware = fakeHw,
        )
        pump.setPlaybackActive(303L, true)
        assertTrue("partial write should be retried through the complete 10ms block", completedFirstBlock.await(2, TimeUnit.SECONDS))
        pump.shutdown()
        assertEquals(0, writes.first().first)
        assertEquals(100, writes[1].first)
        assertTrue(writes.any { it.first == 900 && it.second == 60 && it.third == 60 })
    }

    @Test
    fun `audio pump backs off and retries after AudioTrack write failure`() {
        val attempts = AtomicInteger(0)
        val writes = CopyOnWriteArrayList<Triple<Int, Int, Int>>()
        val recovered = CountDownLatch(1)
        val fakeHw = object : AudioHardware {
            override fun openTrack(sampleRate: Int, framesPer10ms: Int): PlaybackSink =
                object : PlaybackSink {
                    private var playing = false
                    override fun play() { playing = true }
                    override fun isPlaying(): Boolean = playing
                    override fun write(buffer: ShortArray, offset: Int, samples: Int): Int {
                        val attempt = attempts.incrementAndGet()
                        if (attempt == 1) {
                            writes += Triple(offset, samples, -1)
                            return -1
                        }
                        writes += Triple(offset, samples, samples)
                        if (offset == 0 && samples == 960) recovered.countDown()
                        return samples
                    }
                    override fun pauseAndFlush() { playing = false }
                    override fun release() = Unit
                }

            override fun openRecord(sampleRate: Int, framesPer10ms: Int): CaptureSource =
                object : CaptureSource {
                    override fun start() = Unit
                    override fun read(buffer: ShortArray, samples: Int): Int = samples
                    override fun release() = Unit
                }
        }
        val pump = SessionAudioPump(
            pullPlaybackPcm16 = { _, out, frames ->
                out[0] = 1024
                frames
            },
            pushMicPcm16 = { _, _, _ -> false },
            hardware = fakeHw,
        )
        pump.setPlaybackActive(304L, true)
        assertTrue("a failed write must be retried on a later pump iteration", recovered.await(2, TimeUnit.SECONDS))
        pump.shutdown()
        assertTrue(attempts.get() >= 2)
        assertEquals(Triple(0, 960, -1), writes.first())
        assertEquals(0, writes[1].first)
    }

    @Test
    fun `audio pump preserves unwritten PCM across zero progress retries`() {
        val pulls = AtomicInteger(0)
        val writes = CopyOnWriteArrayList<Triple<Int, Int, Int>>()
        val recovered = CountDownLatch(1)
        val fakeHw = object : AudioHardware {
            override fun openTrack(sampleRate: Int, framesPer10ms: Int): PlaybackSink =
                object : PlaybackSink {
                    private var playing = false
                    private var calls = 0
                    override fun play() { playing = true }
                    override fun isPlaying(): Boolean = playing
                    override fun write(buffer: ShortArray, offset: Int, samples: Int): Int {
                        calls += 1
                        writes += Triple(offset, samples, buffer[offset].toInt())
                        return when (calls) {
                            1 -> 100
                            2 -> 0
                            else -> {
                                recovered.countDown()
                                samples
                            }
                        }
                    }
                    override fun pauseAndFlush() { playing = false }
                    override fun release() = Unit
                }

            override fun openRecord(sampleRate: Int, framesPer10ms: Int): CaptureSource =
                object : CaptureSource {
                    override fun start() = Unit
                    override fun read(buffer: ShortArray, samples: Int): Int = samples
                    override fun release() = Unit
                }
        }
        val pump = SessionAudioPump(
            pullPlaybackPcm16 = { _, out, frames ->
                if (pulls.incrementAndGet() == 1) {
                    for (i in 0 until frames * 2) out[i] = (i + 1).toShort()
                    frames
                } else {
                    0
                }
            },
            pushMicPcm16 = { _, _, _ -> false },
            hardware = fakeHw,
        )
        pump.setPlaybackActive(305L, true)
        assertTrue(recovered.await(2, TimeUnit.SECONDS))
        pump.shutdown()
        assertEquals(Triple(0, 960, 1), writes[0])
        assertEquals(Triple(100, 860, 101), writes[1])
        assertEquals(Triple(100, 860, 101), writes[2])
    }

    @Test
    fun `audio pump recreates dead AudioTrack without losing the pending offset`() {
        val openCount = AtomicInteger(0)
        val firstReleased = AtomicBoolean(false)
        val recovered = CountDownLatch(1)
        val secondWrite = AtomicInteger(-1)
        val fakeHw = object : AudioHardware {
            override fun openTrack(sampleRate: Int, framesPer10ms: Int): PlaybackSink {
                val index = openCount.incrementAndGet()
                return object : PlaybackSink {
                    private var playing = false
                    private var calls = 0
                    override fun play() { playing = true }
                    override fun isPlaying(): Boolean = playing
                    override fun write(buffer: ShortArray, offset: Int, samples: Int): Int {
                        if (index == 1) {
                            calls += 1
                            return if (calls == 1) 100 else -6
                        }
                        secondWrite.compareAndSet(-1, offset)
                        recovered.countDown()
                        return samples
                    }
                    override fun pauseAndFlush() { playing = false }
                    override fun release() {
                        if (index == 1) firstReleased.set(true)
                    }
                }
            }

            override fun openRecord(sampleRate: Int, framesPer10ms: Int): CaptureSource =
                object : CaptureSource {
                    override fun start() = Unit
                    override fun read(buffer: ShortArray, samples: Int): Int = samples
                    override fun release() = Unit
                }
        }
        val pump = SessionAudioPump(
            pullPlaybackPcm16 = { _, out, frames ->
                out[0] = 7
                frames
            },
            pushMicPcm16 = { _, _, _ -> false },
            hardware = fakeHw,
        )
        pump.setPlaybackActive(306L, true)
        assertTrue(recovered.await(2, TimeUnit.SECONDS))
        pump.shutdown()
        assertTrue(firstReleased.get())
        assertEquals(2, openCount.get())
        assertEquals(100, secondWrite.get())
    }

    @Test
    fun `microphone partial reads are carried into complete blocks without losing remainder`() {
        val chunkSizes = listOf(200, 300, 400, 400, 160)
        val readIndex = AtomicInteger(0)
        val nextSample = AtomicInteger(0)
        val releaseCount = AtomicInteger(0)
        val record = object : CaptureSource {
            override fun start() = Unit
            override fun read(buffer: ShortArray, samples: Int): Int {
                val index = readIndex.getAndIncrement()
                if (index >= chunkSizes.size) return -1
                val count = chunkSizes[index]
                for (i in 0 until count) buffer[i] = nextSample.getAndIncrement().toShort()
                return count
            }
            override fun release() { releaseCount.incrementAndGet() }
        }
        val pushed = CopyOnWriteArrayList<ShortArray>()
        val completed = CountDownLatch(3)
        val hardware = object : AudioHardware {
            override fun openTrack(sampleRate: Int, framesPer10ms: Int): PlaybackSink? = null
            override fun openRecord(sampleRate: Int, framesPer10ms: Int): CaptureSource = record
        }
        val pump = SessionAudioPump(
            pullPlaybackPcm16 = { _, _, _ -> 0 },
            pushMicPcm16 = { _, buffer, samples ->
                pushed += buffer.copyOf(samples)
                completed.countDown()
                true
            },
            hardware = hardware,
        )

        pump.setMicCaptureActive(77L, true)
        assertTrue("partial reads must produce three complete blocks", completed.await(2, TimeUnit.SECONDS))
        pump.shutdown()
        assertEquals(3, pushed.size)
        assertEquals((0 until 1440).map { it.toShort() }, pushed.flatMap { it.toList() })
        assertEquals(1, releaseCount.get())
    }

    @Test
    fun `shutdown releases blocking playback and never replaces a live old worker`() {
        val writeStarted = CountDownLatch(1)
        val allowWriteReturn = CountDownLatch(1)
        val secondOpen = CountDownLatch(1)
        val openCount = AtomicInteger(0)
        val releaseCount = AtomicInteger(0)
        val sink = object : PlaybackSink {
            @Volatile private var playing = false
            override fun play() { playing = true }
            override fun isPlaying(): Boolean = playing
            override fun write(buffer: ShortArray, offset: Int, samples: Int): Int {
                writeStarted.countDown()
                // 模拟不受线程 interrupt 影响的底层阻塞写，验证 join 超时后也不重叠替换。
                while (allowWriteReturn.getCount() > 0L) {
                    try {
                        allowWriteReturn.await(100, TimeUnit.MILLISECONDS)
                    } catch (_: InterruptedException) {
                        // 硬件释放才是真正的唤醒路径，中断不能代替旧 worker 退出。
                    }
                }
                return samples
            }
            override fun pauseAndFlush() { playing = false }
            override fun release() { releaseCount.incrementAndGet() }
        }
        val hardware = object : AudioHardware {
            override fun openTrack(sampleRate: Int, framesPer10ms: Int): PlaybackSink {
                if (openCount.incrementAndGet() == 2) secondOpen.countDown()
                return sink
            }
            override fun openRecord(sampleRate: Int, framesPer10ms: Int): CaptureSource? = null
        }
        val pump = SessionAudioPump(
            pullPlaybackPcm16 = { _, out, _ -> out.fill(1); 480 },
            pushMicPcm16 = { _, _, _ -> false },
            hardware = hardware,
        )

        pump.setPlaybackActive(1L, true)
        assertTrue(writeStarted.await(2, TimeUnit.SECONDS))
        // release 是在线程 join 前调用的；但 fake write 仍阻塞时，绝不能开放第二实例。
        pump.setPlaybackActive(2L, true)
        assertEquals(1, releaseCount.get())
        assertEquals(1, openCount.get())

        allowWriteReturn.countDown()
        pump.setPlaybackActive(2L, true)
        assertTrue("old worker exit must precede replacement", secondOpen.await(2, TimeUnit.SECONDS))
        pump.shutdown()
    }

    @Test
    fun `playback silence gate enters low power idle after silent blocks and wakes on sound`() {
        val gate = PlaybackSilenceGate(idleAfterBlocks = 4)
        val zeros = ShortArray(960)
        assertEquals(PlaybackSilenceGate.Decision.WRITE, gate.onBlock(zeros, 960))
        assertEquals(PlaybackSilenceGate.Decision.WRITE, gate.onBlock(zeros, 960))
        assertEquals(PlaybackSilenceGate.Decision.WRITE, gate.onBlock(zeros, 960))
        assertEquals(PlaybackSilenceGate.Decision.IDLE, gate.onBlock(zeros, 960))

        // 出现非零音频样本瞬间恢复写入
        zeros[12] = 42
        assertEquals(PlaybackSilenceGate.Decision.WRITE, gate.onBlock(zeros, 960))
    }

    @Test
    fun `external peripherals block down when cannot send but always pass up for held keys`() {
        // 物理鼠标：允许发送时按下左键，随后禁止发送 -> 右键新按下被拦截，左键抬起必须放行
        val leftBit = remoteButtonBit(RemoteMouseButton.LEFT)
        val rightBit = remoteButtonBit(RemoteMouseButton.RIGHT)
        val (downEvents, heldAfterDown) = reconcileMouseButtons(0, leftBit, canSend = true)
        assertEquals(listOf(RemoteMouseButton.LEFT to true), downEvents)
        assertEquals(leftBit, heldAfterDown)

        val (blockedEvents, heldAfterReleaseAndRight) = reconcileMouseButtons(heldAfterDown, rightBit, canSend = false)
        assertEquals(listOf(RemoteMouseButton.LEFT to false), blockedEvents)
        assertEquals(0, heldAfterReleaseAndRight)

        // 物理键盘：按下 0x04 后切为不可发送 -> 新键 0x05 按下拦截，已按 0x04 抬起放行
        val latch = HardwareKeyLatch()
        assertTrue(latch.shouldForward(0x04, isDown = true, canSend = true))
        assertFalse(latch.shouldForward(0x05, isDown = true, canSend = false))
        assertFalse(latch.shouldForward(0x05, isDown = false, canSend = false))
        assertTrue(latch.shouldForward(0x04, isDown = false, canSend = false))
    }

    @Test
    fun `elevation policy and generation guarded timeout follow iOS parity`() {
        val initial = RemoteSessionUiState()
        val probed = SessionElevationPolicy.reduceAck(initial, "InputElevationRequired", accepted = false, detail = null)!!
        assertTrue(probed.inputElevationRequired)

        val takenOver = SessionElevationPolicy.reduceAck(
            probed.copy(inputElevationPending = true),
            "HostServiceTakeover",
            accepted = true,
            detail = null,
        )!!
        assertFalse(takenOver.inputElevationRequired)
        assertFalse(takenOver.inputElevationPending)
        assertEquals(SessionElevationPolicy.TAKEOVER_RECONNECT_HINT, takenOver.bannerMessage)

        // 协调器 30s 超时守卫（测试缩为 60ms）及换代隔离
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Default)
        val gen = AtomicLong(1L)
        val flow = MutableStateFlow(probed)
        val coord = SessionElevationCoordinator(scope, flow, gen::get, timeoutMs = 60L)
        try {
            val sentCount = AtomicInteger(0)
            coord.request { sentCount.incrementAndGet() }
            coord.request { sentCount.incrementAndGet() } // 防重入
            Thread.sleep(150L)
            assertEquals(1, sentCount.get())
            assertFalse(flow.value.inputElevationPending)
            assertEquals(SessionElevationPolicy.ELEVATION_TIMEOUT_HINT, flow.value.bannerMessage)

            // 发起后立即换代（重连），旧超时不得覆写新代次状态
            flow.value = probed
            coord.request { }
            gen.incrementAndGet()
            flow.value = RemoteSessionUiState(inputElevationPending = true, bannerMessage = null)
            Thread.sleep(120L)
            assertTrue(flow.value.inputElevationPending)
        } finally {
            scope.cancel()
        }
    }

    @Test
    fun `session close flush bounds wait time and interaction modes roundtrip 1 to 1 with core`() {
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.IO)
        try {
            val completed = AtomicBoolean(false)
            SessionCloseFlush.track(
                scope.launch {
                    delay(40L)
                    completed.set(true)
                },
            )
            assertTrue(SessionCloseFlush.awaitAllBlocking(350L))
            assertTrue(completed.get())

            // 超长卡死任务须在窗口内准时返回 false 而不阻塞系统回收
            val stuck = scope.launch { delay(5_000L) }
            SessionCloseFlush.track(stuck)
            val t0 = System.nanoTime()
            assertFalse(SessionCloseFlush.awaitAllBlocking(80L))
            val elapsedMs = (System.nanoTime() - t0) / 1_000_000L
            assertTrue("冲刷等待应受有界上限约束: ${elapsedMs}ms", elapsedMs < 250L)
            stuck.cancel()
        } finally {
            scope.cancel()
        }

        // 四态操控模式（含 SCROLL <-> TOUCH_SCROLL）严格 1:1 往返无降级
        assertEquals(MobileInteractionMode.TOUCH_SCROLL, SessionInteractionMode.SCROLL.toCoreMode())
        assertEquals(SessionInteractionMode.SCROLL, MobileInteractionMode.TOUCH_SCROLL.toUiMode())
        assertEquals(SessionInteractionMode.TOUCH, MobileInteractionMode.DIRECT_TOUCH.toUiMode())
        assertEquals(SessionInteractionMode.POINTER, MobileInteractionMode.MOUSE_POINTER.toUiMode())
        assertEquals(SessionInteractionMode.VIEW_ONLY, MobileInteractionMode.VIEW_ONLY.toUiMode())
    }
}
