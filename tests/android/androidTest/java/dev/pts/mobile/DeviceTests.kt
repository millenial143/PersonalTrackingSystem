package dev.pts.mobile

import android.Manifest
import android.content.Context
import android.media.MediaExtractor
import android.media.MediaFormat
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createAndroidComposeRule
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.work.WorkManager
import org.junit.*
import org.junit.Assert.*
import org.junit.runner.RunWith
import java.io.FileOutputStream
import java.nio.ByteBuffer
import java.nio.ByteOrder
import java.util.UUID
import kotlin.math.PI
import kotlin.math.sin

@RunWith(AndroidJUnit4::class)
class DeviceTests {
    @get:Rule val compose = createAndroidComposeRule<MainActivity>()
    private val context get() = InstrumentationRegistry.getInstrumentation().targetContext
    private val repo get() = context.repository()

    @Before fun ready() {
        compose.waitUntil(20000) { repo.ready.value }
        InstrumentationRegistry.getInstrumentation().uiAutomation.executeShellCommand("pm grant ${context.packageName} ${Manifest.permission.RECORD_AUDIO}").close()
        InstrumentationRegistry.getInstrumentation().uiAutomation.executeShellCommand("pm grant ${context.packageName} android.permission.POST_NOTIFICATIONS").close()
    }

    @Test fun settingsTabsRealMicrophonePauseResumeAndFinish() {
        FakeApi().use { server ->
            compose.onNodeWithTag("tab-2").performClick()
            compose.onNodeWithTag("server-address").performTextReplacement(server.endpoint)
            compose.onNodeWithTag("server-token").performTextInput(server.token)
            compose.onNodeWithTag("server-port").performTextReplacement("0")
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("connect"))
            compose.onNodeWithTag("connect").performClick()
            compose.waitUntil(10000) { compose.onAllNodesWithTag("connection-error").fetchSemanticsNodes().isNotEmpty() }
            compose.onNodeWithTag("connection-error").assertTextEquals("Порт должен быть от 1 до 65535")
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("server-port"))
            compose.onNodeWithTag("server-port").performTextReplacement("")
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("connect"))
            compose.onNodeWithTag("connect").performClick()
            compose.waitUntil(15000) { repo.connected.value?.endpoint == server.endpoint }
            compose.onNodeWithTag("tab-0").performClick()
            compose.onNodeWithTag("project-selector").performClick()
            compose.onNodeWithTag("project-${server.projectId}").performClick()
            compose.onNodeWithTag("category-selector").performClick()
            compose.onNodeWithTag("category-idea").performClick()
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("start-recording"))
            compose.onNodeWithTag("start-recording").performClick()
            compose.waitUntil(15000) { repo.dao.recordings().any { it.status == "recording" && it.pcmBytes >= 32000 } }
            val row = repo.dao.recordings().first { it.status == "recording" }
            assertEquals(TaskCategory.IDEA, row.category)
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("pause-${row.id}"))
            compose.onNodeWithTag("pause-${row.id}").performClick()
            compose.waitUntil(10000) { repo.dao.recording(row.id)?.status == "paused" && RecordingService.activeId == null }
            compose.onNodeWithTag("main-list").performScrollToNode(hasText("Отложить черновик"))
            compose.onNodeWithText("Отложить черновик").performClick()
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("start-recording"))
            compose.onNodeWithTag("start-recording").assertIsEnabled()
            assertEquals("paused", repo.dao.recording(row.id)?.status)
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("category-selector"))
            compose.onNodeWithTag("category-selector").performClick()
            compose.onNodeWithTag("category-inactive").performClick()
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("open-draft-${row.id}"))
            compose.onNodeWithTag("open-draft-${row.id}").performClick()
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("resume-${row.id}"))
            val before = repo.pcm(row.id).length()
            compose.onNodeWithTag("resume-${row.id}").performClick()
            compose.waitUntil(15000) { (repo.dao.recording(row.id)?.pcmBytes ?: 0) > before + 16000 }
            assertEquals(TaskCategory.IDEA, repo.dao.recording(row.id)?.category)
            compose.onNodeWithTag("tab-1").performClick()
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("finish-${row.id}"))
            compose.onNodeWithTag("finish-${row.id}").assertIsDisplayed().assertIsEnabled().performClick()
            compose.waitUntil(30000) { repo.dao.recording(row.id)?.serverAck == true }
            assertTrue(repo.mp3(row.id).length() > 0)
            WorkManager.getInstance(context).cancelUniqueWork("recording-${row.id}").result.get()
            assertTrue(repo.uploadOrPoll(row.id))
            assertEquals("ready", repo.dao.recording(row.id)?.status)
            assertEquals(TaskCategory.IDEA, server.records[row.id]?.getString("category"))
            compose.onNodeWithTag("tab-1").performClick()
            compose.onNodeWithText("Мой дневник").assertExists()
            compose.onNodeWithTag("tab-2").performClick()
            compose.onNodeWithTag("main-list").performScrollToNode(hasTestTag("clear-sent"))
            compose.onNodeWithTag("clear-sent").performClick()
            compose.waitUntil(10000) { !repo.mp3(row.id).exists() }
            assertTrue(repo.dao.recording(row.id)?.serverAck == true)
        }
    }

    @Test fun durableAudioAckReplayIdentityAndKeystore() {
        FakeApi().use { server ->
            val namespace = "test-${UUID.randomUUID()}"
            val testRepo = Repository(context, "test-${UUID.randomUUID()}.sqlite", namespace)
            testRepo.initialize(false)
            testRepo.connect(server.endpoint, "", server.token, "")
            assertEquals(server.token, testRepo.settings.load()?.token)
            val stored = context.getSharedPreferences("pts.$namespace", Context.MODE_PRIVATE).all.toString()
            assertFalse(stored.contains(server.token))
            val row = testRepo.createDraft("task", server.projectId)
            writePcm(testRepo, row.id)
            testRepo.dao.update(row.copy(status = "encoding", pcmBytes = 32000))
            testRepo.encode(row.id)
            val extractor = MediaExtractor()
            try { extractor.setDataSource(testRepo.mp3(row.id).absolutePath); assertEquals("audio/mpeg", extractor.getTrackFormat(0).getString(MediaFormat.KEY_MIME)) } finally { extractor.release() }
            assertEquals(0, testRepo.clearSent())
            assertTrue(testRepo.mp3(row.id).exists())
            server.identity = UUID.randomUUID().toString()
            assertThrows(ApiException::class.java) { testRepo.uploadOrPoll(row.id) }
            assertEquals(0, server.uploads)
            server.identity = server.serverId
            for (field in listOf("id", "audio_sha256", "audio_bytes")) {
                server.corruptAckField = field
                assertThrows(IllegalArgumentException::class.java) { testRepo.uploadOrPoll(row.id) }
                assertFalse(testRepo.dao.recording(row.id)!!.serverAck)
                assertEquals(0, testRepo.clearSent())
                assertTrue(testRepo.mp3(row.id).exists())
            }
            server.corruptAckField = null
            server.loseFirstUploadResponse = true
            runCatching { testRepo.uploadOrPoll(row.id) }
            testRepo.uploadOrPoll(row.id)
            assertEquals(1, server.uploads)
            assertTrue(testRepo.dao.recording(row.id)!!.serverAck)
            assertEquals(1, testRepo.clearSent())
            assertFalse(testRepo.mp3(row.id).exists())
            assertTrue(testRepo.uploadOrPoll(row.id))
            testRepo.database.close()
        }
    }

    companion object {
        fun writePcm(repo: Repository, id: String) {
            val buffer = ByteBuffer.allocate(32000).order(ByteOrder.LITTLE_ENDIAN)
            repeat(16000) { buffer.putShort((sin(2 * PI * 440 * it / 16000) * 10000).toInt().toShort()) }
            FileOutputStream(repo.pcm(id)).use { it.write(buffer.array()); it.fd.sync() }
        }
    }
}

/** Invoked before a genuine am force-stop by scripts/mobile.sh, in the isolated test AVD. */
@RunWith(AndroidJUnit4::class)
class PersistenceSeedTest {
    @Test fun seed() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val repo = context.repository()
        val deadline = System.currentTimeMillis() + 15000
        while (!repo.ready.value && System.currentTimeMillis() < deadline) Thread.sleep(50)
        val cfg = ConnectionSettings("http://127.0.0.1:49199", "restart-test-token", serverId = "11111111-1111-4111-8111-111111111111", databaseId = "22222222-2222-4222-8222-222222222222")
        repo.settings.save(cfg)
        for ((id, status) in listOf(DRAFT to "recording", QUEUED to "encoding")) {
            repo.dao.delete(id)
            val row = RecordingRow(id, "task", "33333333-3333-4333-8333-333333333333", "Проект", java.time.Instant.now().toString(), cfg.endpoint, cfg.serverId, cfg.databaseId, status, category = TaskCategory.IDEA)
            repo.dao.insert(row); DeviceTests.writePcm(repo, id)
            if (status == "encoding") { repo.encode(id); repo.enqueue(id) }
        }
        FileOutputStream(repo.pcm(DRAFT), true).use { it.write(1); it.fd.sync() }
        assertTrue(repo.mp3(QUEUED).exists())
    }
    companion object { const val DRAFT = "44444444-4444-4444-8444-444444444444"; const val QUEUED = "55555555-5555-4555-8555-555555555555" }
}

@RunWith(AndroidJUnit4::class)
class PersistenceVerifyTest {
    @Test fun verify() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val repo = context.repository()
        val deadline = System.currentTimeMillis() + 15000
        while (!repo.ready.value && System.currentTimeMillis() < deadline) Thread.sleep(50)
        assertEquals("paused", repo.dao.recording(PersistenceSeedTest.DRAFT)?.status)
        assertEquals(TaskCategory.IDEA, repo.dao.recording(PersistenceSeedTest.DRAFT)?.category)
        assertEquals(32000L, repo.pcm(PersistenceSeedTest.DRAFT).length())
        assertNotNull(repo.dao.recording(PersistenceSeedTest.QUEUED))
        assertEquals(TaskCategory.IDEA, repo.dao.recording(PersistenceSeedTest.QUEUED)?.category)
        assertTrue(repo.mp3(PersistenceSeedTest.QUEUED).exists())
        assertFalse(repo.dao.recording(PersistenceSeedTest.QUEUED)!!.serverAck)
        WorkManager.getInstance(context).cancelUniqueWork("recording-${PersistenceSeedTest.QUEUED}").result.get()
    }
}
