// @author kongweiguang
package com.nndesk.mobile.bridge

import com.nndesk.mobile.core.MobileAccountSnapshot
import com.nndesk.mobile.core.MobileCoreRuntime
import com.nndesk.mobile.core.MobileServerProbe
import java.util.concurrent.CountDownLatch
import java.util.concurrent.TimeUnit
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.cancel
import kotlinx.coroutines.delay
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.joinAll
import kotlinx.coroutines.runBlocking
import kotlinx.coroutines.withTimeout
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test
import org.mockito.ArgumentMatchers.anyString
import org.mockito.Mockito.doAnswer
import org.mockito.Mockito.mock
import org.mockito.Mockito.`when`

/** 账号探测与认证共享代次的回归测试，晚到的旧探测不得覆盖新登录。 */
class RustAccountCoordinatorTest {
    @Test
    fun `late probe cannot overwrite newer login registration state`() = runBlocking {
        val url = "https://account.example.com"
        val runtime = mock(MobileCoreRuntime::class.java)
        val probeStarted = CountDownLatch(1)
        val releaseProbe = CountDownLatch(1)
        doAnswer {
            probeStarted.countDown()
            releaseProbe.await(2, TimeUnit.SECONDS)
            MobileServerProbe(12, "0.2.0", "invite", "ready", null, null)
        }.`when`(runtime).probeServer(anyString())
        val account = MobileAccountSnapshot(
            true, "kong", url, "已同步", 0, null, null, null,
        )
        doAnswer { account }.`when`(runtime).loginAccount(anyString(), anyString(), anyString())
        `when`(runtime.accountSnapshot()).thenReturn(account)

        val job = SupervisorJob()
        val scope = CoroutineScope(job + Dispatchers.IO)
        val state = MutableStateFlow(ConsoleUiState())
        val loginBanner = CountDownLatch(1)
        val coordinator = RustAccountCoordinator(
            runtime,
            scope,
            state,
            {},
            { _, isError -> if (!isError) loginBanner.countDown() },
        )
        try {
            coordinator.onServerUrlDraftChanged(url)
            coordinator.probeServer(url)
            assertTrue(probeStarted.await(2, TimeUnit.SECONDS))

            coordinator.loginAccount(url, "kong", "secret")
            // 登录成功的横幅在 startPeriodicSync 之后发出，等到它再停止周期任务可避免竞态。
            assertTrue(loginBanner.await(2, TimeUnit.SECONDS))
            withTimeout(2_000) {
                while (!state.value.account.loggedIn) delay(10)
            }
            val authGeneration = state.value.account.registration.generation
            assertTrue(authGeneration > 0)

            releaseProbe.countDown()
            // 登录成功会启动 60s 周期静默同步无限循环任务，先停止避免 joinAll 永远等待。
            coordinator.stopPeriodicSync()
            job.children.toList().joinAll()
            assertEquals(authGeneration, state.value.account.registration.generation)
            assertEquals(RegistrationModeUi.UNKNOWN, state.value.account.registration.mode)
            assertFalse(state.value.account.probing)
            assertTrue(state.value.account.loggedIn)
        } finally {
            releaseProbe.countDown()
            scope.cancel()
        }
    }

    @Test
    fun `new probe invalidates in flight login and clears authenticating state`() = runBlocking {
        val url = "https://race.example.com"
        val runtime = mock(MobileCoreRuntime::class.java)
        val loginStarted = CountDownLatch(1)
        val releaseLogin = CountDownLatch(1)
        val account = MobileAccountSnapshot(
            true, "kong", url, "已同步", 0, null, null, null,
        )
        doAnswer {
            loginStarted.countDown()
            releaseLogin.await(2, TimeUnit.SECONDS)
            account
        }.`when`(runtime).loginAccount(anyString(), anyString(), anyString())
        doAnswer {
            MobileServerProbe(12, "0.2.0", "open", "ready", null, null)
        }.`when`(runtime).probeServer(anyString())

        val job = SupervisorJob()
        val scope = CoroutineScope(job + Dispatchers.IO)
        val state = MutableStateFlow(ConsoleUiState())
        val coordinator = RustAccountCoordinator(runtime, scope, state, {}, { _, _ -> })
        try {
            coordinator.loginAccount(url, "kong", "secret")
            assertTrue(loginStarted.await(2, TimeUnit.SECONDS))
            assertTrue(state.value.account.authenticating)

            coordinator.probeServer(url)
            withTimeout(2_000) {
                while (state.value.account.registration.mode != RegistrationModeUi.OPEN) delay(10)
            }
            val probeGeneration = state.value.account.registration.generation
            assertFalse(state.value.account.authenticating)

            releaseLogin.countDown()
            // 统一停止可能启动的周期静默同步任务，确保 joinAll 只等待测试内的短任务。
            coordinator.stopPeriodicSync()
            job.children.toList().joinAll()
            assertEquals(probeGeneration, state.value.account.registration.generation)
            assertEquals(RegistrationModeUi.OPEN, state.value.account.registration.mode)
            assertFalse(state.value.account.loggedIn)
            assertFalse(state.value.account.authenticating)
        } finally {
            releaseLogin.countDown()
            scope.cancel()
        }
    }
}
