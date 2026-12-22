// @author kongweiguang
package com.nndesk.mobile.bridge

import java.util.Base64
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Test

class AssistTicketParserTest {

    @Test
    fun `parses composite share text containing nnd1 ticket and grouped 6 digit PIN`() {
        val json = """
            {
              "address": {
                "endpoint_id": "75181FFF98AB45EF0AC4",
                "direct_addrs": ["192.168.31.18:7443"],
                "relay_url": null
              },
              "device_name": "Studio-PC",
              "os": "Windows"
            }
        """.trimIndent()
        val encoded = Base64.getUrlEncoder().withoutPadding().encodeToString(json.toByteArray())
        val shareText = "【nnDesk 远程协助】连接票据：nnd1:$encoded\n临时验证码：847 291（15 分钟有效）"

        val parsed = AssistTicketParser.parse(shareText)

        assertTrue(parsed.validTarget)
        assertEquals("nnd1:$encoded", parsed.targetTicketOrEndpoint)
        assertEquals("75181fff98ab45ef0ac4", parsed.endpointId)
        assertEquals("847291", parsed.pin)
        assertEquals("Studio-PC", parsed.deviceHint)
        assertEquals(DeviceOsKind.WINDOWS, parsed.osHint)
    }

    @Test
    fun `parses raw endpoint id alongside contiguous 6 digit PIN`() {
        val raw = "节点标识 a9f8e7d6c5b4a3928170 验证码 039482"
        val parsed = AssistTicketParser.parse(raw)

        assertTrue(parsed.validTarget)
        assertEquals("a9f8e7d6c5b4a3928170", parsed.targetTicketOrEndpoint)
        assertEquals("a9f8e7d6c5b4a3928170", parsed.endpointId)
        assertEquals("039482", parsed.pin)
    }

    @Test
    fun `rejects malformed nnd1 ticket with invalid base64 payload`() {
        val parsed = AssistTicketParser.parse("nnd1:not_valid_json_at_all 123456")

        assertFalse(parsed.validTarget)
        assertEquals("123456", parsed.pin)
    }

    @Test
    fun `shortens long endpoint id safely along code point boundaries`() {
        val shortened = shortenEndpointId("75181fff98ab45ef0ac4")
        assertEquals("75181f…0ac4", shortened)
        assertEquals("short123", shortenEndpointId("short123"))
    }
}
