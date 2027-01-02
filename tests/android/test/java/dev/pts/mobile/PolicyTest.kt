package dev.pts.mobile

import org.junit.Assert.*
import org.junit.Test

class PolicyTest {
    @Test fun endpointAllowsVerifiedHttpsAndDebugLoopbackOnly() {
        assertEquals("https://example.com:8443", EndpointPolicy.normalize("example.com", "8443"))
        assertEquals("http://10.0.2.2:18766", EndpointPolicy.normalize("http://10.0.2.2", "18766", true))
        for (address in listOf("http://example.com", "http://192.168.1.1", "https://user:pass@example.com", "https://example.com/path", "https://example.com?token=secret", "https://example.com#fragment")) {
            assertThrows(IllegalArgumentException::class.java) { EndpointPolicy.normalize(address, debug = true) }
        }
        assertThrows(IllegalArgumentException::class.java) { EndpointPolicy.normalize("http://localhost", debug = false) }
    }
    @Test fun cleanupRequiresDurableAcknowledgementAndValidMetadata() {
        assertFalse(RecordingPolicy.mayClear(false, "a".repeat(64), 100))
        assertFalse(RecordingPolicy.mayClear(true, null, 100))
        assertFalse(RecordingPolicy.mayClear(true, "a".repeat(64), 0))
        assertTrue(RecordingPolicy.mayClear(true, "a".repeat(64), 100))
        assertEquals(32000L, RecordingPolicy.alignedBytes(32001))
        assertEquals(230368000L, RecordingPolicy.MAX_PCM_BYTES)
    }
    @Test fun persistenceFailureStillReleasesMicrophoneCpuAndService() {
        val called = mutableListOf<String>()
        finishCapture(stopAudio = { called += "audio" }, persist = { called += "persist"; throw java.io.IOException("disk full") }, releaseCpu = { called += "wake" }, finishService = { called += "service" }, report = { called += "error" })
        assertEquals(listOf("audio", "persist", "error", "wake", "service"), called)
    }
}
