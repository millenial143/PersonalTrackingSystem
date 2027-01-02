package dev.pts.toolchainsmoke

import org.junit.Assert.assertEquals
import org.junit.Test

class RuntimeTest {
    @Test fun kotlinDataClassRunsOnJvm17() {
        val original = ProbeRow(1, "toolchain")
        assertEquals(ProbeRow(1, "ready"), original.copy(text = "ready"))
    }
}
