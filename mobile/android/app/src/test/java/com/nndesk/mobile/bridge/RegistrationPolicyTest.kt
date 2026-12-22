// @author kongweiguang
package com.nndesk.mobile.bridge

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Assert.assertTrue
import org.junit.Test

class RegistrationPolicyTest {
    @Test
    fun `registration mode normalization and URL scoping are deterministic`() {
        assertEquals(RegistrationModeUi.OPEN, RegistrationModeUi.from(" OPEN "))
        assertEquals(RegistrationModeUi.INVITE, RegistrationModeUi.from("invite_only"))
        assertEquals(RegistrationModeUi.CLOSED, RegistrationModeUi.from("registration_disabled"))
        assertEquals(RegistrationModeUi.UNKNOWN, RegistrationModeUi.from("future"))

        val account = AccountStateUi(
            serverUrl = "https://desk.example.com/",
            registration = RegistrationPolicyStateUi(
                normalizedUrl = "https://desk.example.com",
                mode = RegistrationModeUi.INVITE,
                errorCode = RegistrationPolicy.INVITE_CODE_INVALID,
                generation = 3,
            ),
        )
        assertEquals(RegistrationModeUi.INVITE, account.registrationModeFor("https://desk.example.com"))
        assertEquals(RegistrationPolicy.INVITE_CODE_INVALID, account.registrationErrorCodeFor("https://desk.example.com/"))
        assertEquals(RegistrationModeUi.UNKNOWN, account.registrationModeFor("https://other.example.com"))
        assertNull(account.registrationErrorCodeFor("https://other.example.com"))
    }

    @Test
    fun `registration snapshot rejects a superseded generation and normalized URL`() {
        val current = RegistrationPolicyStateUi(
            normalizedUrl = "https://new.example.com",
            mode = RegistrationModeUi.OPEN,
            generation = 2,
        )
        val account = AccountStateUi(
            serverUrl = "https://new.example.com/",
            registration = current,
        )
        assertTrue(account.canApplyRegistrationProbe("https://new.example.com", 2, 2))
        assertTrue(!account.canApplyRegistrationProbe("https://old.example.com", 1, 2))
        assertTrue(!account.canApplyRegistrationProbe("https://new.example.com", 1, 2))
        assertTrue(!account.canApplyRegistrationProbe("https://new.example.com", 2, 3))
        assertEquals(RegistrationModeUi.UNKNOWN, account.registrationModeFor("https://old.example.com"))
        assertEquals(RegistrationModeUi.OPEN, account.registrationModeFor("https://new.example.com/"))

        assertNull(RegistrationModeUi.OPEN.sanitizeInviteCode(" must-not-be-sent "))
        assertEquals("legacy-code", RegistrationModeUi.UNKNOWN.sanitizeInviteCode(" legacy-code "))
        assertEquals("invite-code", RegistrationModeUi.INVITE.sanitizeInviteCode(" invite-code "))
    }

    @Test
    fun `structured registration errors have actionable recovery copy`() {
        assertTrue(RegistrationPolicy.recoveryMessage(RegistrationPolicy.INVITE_CODE_INVALID, "bad").contains("邀请码无效"))
        assertTrue(RegistrationPolicy.recoveryMessage(RegistrationPolicy.REGISTRATION_CLOSED, "closed").contains("已关闭注册"))
    }
}
