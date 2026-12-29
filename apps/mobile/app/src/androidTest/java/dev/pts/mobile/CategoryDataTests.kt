package dev.pts.mobile

import android.content.ContentValues
import android.content.Context
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.work.WorkManager
import kotlinx.coroutines.cancel
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith
import java.time.Instant
import java.util.UUID

@RunWith(AndroidJUnit4::class)
class CategoryDataTests {
    private val context get() = InstrumentationRegistry.getInstrumentation().targetContext

    @Test fun v1MigrationKeepsSettingsQueueAudioAndAcknowledgement() {
        val name = "category-v1-${UUID.randomUUID()}.sqlite"
        val namespace = "category-v1-${UUID.randomUUID()}"
        val cfg = ConnectionSettings("http://127.0.0.1:49199", "migration-test", serverId = UUID.randomUUID().toString(), databaseId = UUID.randomUUID().toString())
        SecureSettings(context, namespace).save(cfg)
        val paused = UUID.randomUUID().toString()
        val queued = UUID.randomUUID().toString()
        val accepted = UUID.randomUUID().toString()
        context.openOrCreateDatabase(name, Context.MODE_PRIVATE, null).use { db ->
            db.execSQL("CREATE TABLE projects (id TEXT NOT NULL PRIMARY KEY, name TEXT NOT NULL, description TEXT NOT NULL, parentId TEXT)")
            db.execSQL("""CREATE TABLE recordings (id TEXT NOT NULL PRIMARY KEY, kind TEXT NOT NULL, projectId TEXT, projectName TEXT NOT NULL,
                createdAt TEXT NOT NULL, endpoint TEXT NOT NULL, serverId TEXT NOT NULL, databaseId TEXT NOT NULL, status TEXT NOT NULL,
                pcmBytes INTEGER NOT NULL, audioSha TEXT, audioBytes INTEGER NOT NULL, serverAck INTEGER NOT NULL, serverState TEXT,
                taskId TEXT, transcript TEXT, resultText TEXT, error TEXT, errorCode TEXT, localAudioDeleted INTEGER NOT NULL, retryRequestId TEXT)""")
            for ((id, status, ack) in listOf(Triple(paused, "paused", false), Triple(queued, "queued", false), Triple(accepted, "processing", true))) {
                db.insertOrThrow("recordings", null, ContentValues().apply {
                    put("id", id); put("kind", "task"); put("projectId", "33333333-3333-4333-8333-333333333333"); put("projectName", "Старый проект")
                    put("createdAt", Instant.now().toString()); put("endpoint", cfg.endpoint); put("serverId", cfg.serverId); put("databaseId", cfg.databaseId)
                    put("status", status); put("pcmBytes", 32000); put("audioSha", "a".repeat(64)); put("audioBytes", 128); put("serverAck", if (ack) 1 else 0)
                    put("serverState", if (ack) "accepted" else null as String?); put("transcript", "Сохранённый текст"); put("localAudioDeleted", 0)
                    put("retryRequestId", "66666666-6666-4666-8666-666666666666")
                })
            }
            db.version = 1
        }
        val repo = Repository(context, name, namespace)
        try {
            repo.pcm(paused).writeBytes(ByteArray(32000) { 7 })
            repo.mp3(queued).writeBytes(ByteArray(128) { 9 })
            repo.initialize(false)
            assertEquals(cfg, repo.settings.load())
            assertEquals(4, repo.database.openHelper.readableDatabase.version)
            assertEquals(3, repo.dao.recordings().size)
            for (row in repo.dao.recordings()) {
                assertEquals(TaskCategory.ACTIVE, row.category)
                assertEquals("diary", row.diaryType)
                assertNull(row.diaryDate)
                assertNull(row.diaryMetadataSent)
                assertEquals("Сохранённый текст", row.transcript)
                assertEquals("66666666-6666-4666-8666-666666666666", row.retryRequestId)
            }
            assertEquals("paused", repo.dao.recording(paused)?.status)
            assertEquals("queued", repo.dao.recording(queued)?.status)
            assertTrue(repo.dao.recording(accepted)!!.serverAck)
            assertEquals("accepted", repo.dao.recording(accepted)?.serverState)
            assertArrayEquals(ByteArray(32000) { 7 }, repo.pcm(paused).readBytes())
            assertArrayEquals(ByteArray(128) { 9 }, repo.mp3(queued).readBytes())
        } finally { cleanup(repo, name, namespace) }
    }

    @Test fun nonactiveUploadChecksFreshCapabilitiesAndIdentityAndRequiresMatchingAck() {
        FakeApi().use { server -> withRepository(server) { repo ->
            for (category in listOf(TaskCategory.INACTIVE, TaskCategory.IDEA)) {
                val row = queued(repo, repo.createDraft("task", server.projectId, category))
                val previousUploads = server.uploads
                val previousInfo = server.infoRequests
                server.categorySupport = false // A server can be downgraded after connecting.
                assertEquals("CATEGORY_UNSUPPORTED", assertThrows(ApiException::class.java) { repo.uploadOrPoll(row.id) }.code)
                assertTrue(server.infoRequests > previousInfo)
                assertEquals(previousUploads, server.uploads)
                assertFalse(repo.dao.recording(row.id)!!.serverAck)
                assertTrue(repo.mp3(row.id).exists())
                server.categorySupport = true
                server.reportedDatabaseId = UUID.randomUUID().toString()
                assertEquals("IDENTITY_MISMATCH", assertThrows(ApiException::class.java) { repo.uploadOrPoll(row.id) }.code)
                assertEquals(previousUploads, server.uploads)
                server.reportedDatabaseId = server.databaseId
                server.omitAckCategory = true
                assertEquals("CATEGORY_MISMATCH", assertThrows(ApiException::class.java) { repo.uploadOrPoll(row.id) }.code)
                server.omitAckCategory = false
                server.ackCategory = TaskCategory.ACTIVE
                assertEquals("CATEGORY_MISMATCH", assertThrows(ApiException::class.java) { repo.uploadOrPoll(row.id) }.code)
                assertFalse(repo.dao.recording(row.id)!!.serverAck)
                assertEquals(0, repo.clearSent())
                assertTrue(repo.mp3(row.id).exists())
                server.ackCategory = null
                assertFalse(repo.uploadOrPoll(row.id))
                assertEquals(category, server.records[row.id]!!.getString("category"))
                assertTrue(repo.dao.recording(row.id)!!.serverAck)
                assertTrue(repo.uploadOrPoll(row.id))
                // Keep the accepted file out of the next category's unsent cleanup assertion.
                repo.dao.delete(row.id); repo.pcm(row.id).delete(); repo.mp3(row.id).delete()
            }
        } }
    }

    @Test fun activeWorksWithOldServerAndDiaryOmitsCategory() {
        FakeApi().use { server -> withRepository(server) { repo ->
            server.categorySupport = false
            server.omitAckCategory = true
            val active = queued(repo, repo.createDraft("task", server.projectId))
            assertFalse(repo.uploadOrPoll(active.id))
            assertTrue(repo.dao.recording(active.id)!!.serverAck)
            server.omitAckCategory = false
            val diary = queued(repo, repo.createDraft("diary", null, TaskCategory.IDEA))
            assertFalse(repo.uploadOrPoll(diary.id))
            assertTrue(server.records[diary.id]!!.isNull("category"))
            assertTrue(repo.dao.recording(diary.id)!!.serverAck)
            assertThrows(IllegalArgumentException::class.java) { repo.createDraft("task", server.projectId, "unknown") }
        } }
    }

    @Test fun everyCategorySurvivesDatabaseAndSettingsReopen() {
        FakeApi().use { server ->
            val name = "category-reopen-${UUID.randomUUID()}.sqlite"
            val namespace = "category-reopen-${UUID.randomUUID()}"
            var repo = Repository(context, name, namespace)
            try {
                repo.connect(server.endpoint, "", server.token, "")
                val drafts = TaskCategory.values.associateWith { repo.createDraft("task", server.projectId, it).id }
                drafts.values.forEach { repo.pcm(it).writeBytes(ByteArray(16) { 4 }) }
                repo.scope.cancel(); repo.database.close()
                repo = Repository(context, name, namespace)
                repo.initialize(false)
                assertEquals(server.endpoint, repo.connected.value?.endpoint)
                for ((category, id) in drafts) {
                    assertEquals(category, repo.dao.recording(id)?.category)
                    assertEquals("paused", repo.dao.recording(id)?.status)
                    assertArrayEquals(ByteArray(16) { 4 }, repo.pcm(id).readBytes())
                }
            } finally { cleanup(repo, name, namespace) }
        }
    }

    @Test fun draftCategorySurvivesRecoveryRetryAndProjectReselection() {
        FakeApi().use { server -> withRepository(server) { repo ->
            val idea = repo.createDraft("task", server.projectId, TaskCategory.IDEA)
            repo.pcm(idea.id).writeBytes(ByteArray(32001) { 1 })
            repo.dao.update(idea.copy(status = "recording"))
            repo.initialize(false)
            assertEquals("paused", repo.dao.recording(idea.id)?.status)
            assertEquals(TaskCategory.IDEA, repo.dao.recording(idea.id)?.category)
            assertEquals(32000L, repo.pcm(idea.id).length())
            val nextChoice = repo.createDraft("task", server.projectId, TaskCategory.INACTIVE)
            assertEquals(TaskCategory.INACTIVE, nextChoice.category)
            assertEquals(TaskCategory.IDEA, repo.dao.recording(idea.id)?.category)
            queued(repo, repo.dao.recording(idea.id)!!)
            server.rejectProject = true
            val error = assertThrows(ApiException::class.java) { repo.uploadOrPoll(idea.id) }
            repo.recordError(idea.id, error)
            val newProject = ProjectRow(UUID.randomUUID().toString(), "Другой проект", "")
            repo.dao.putProjects(listOf(newProject))
            repo.reselectProject(idea.id, newProject.id)
            WorkManager.getInstance(context).cancelUniqueWork("recording-${idea.id}").result.get()
            assertEquals(newProject.id, repo.dao.recording(idea.id)?.projectId)
            assertEquals(TaskCategory.IDEA, repo.dao.recording(idea.id)?.category)
            repo.dao.update(repo.dao.recording(idea.id)!!.copy(status = "failed"))
            repo.retry(idea.id)
            WorkManager.getInstance(context).cancelUniqueWork("recording-${idea.id}").result.get()
            assertEquals(TaskCategory.IDEA, repo.dao.recording(idea.id)?.category)
            server.rejectProject = false
            assertFalse(repo.uploadOrPoll(idea.id))
            assertEquals(TaskCategory.IDEA, server.records[idea.id]!!.getString("category"))
        } }
    }

    @Test fun diaryTypeAndDateSurviveRestartLostAckAndCapabilityDowngrade() {
        FakeApi().use { server ->
            server.diarySupport = true
            val name = "diary-${UUID.randomUUID()}.sqlite"
            val namespace = "diary-${UUID.randomUUID()}"
            var repo = Repository(context, name, namespace)
            try {
                repo.connect(server.endpoint, "", server.token, "")
                assertEquals(listOf("diary", "custom"), repo.diaryTypes.value.map { it.id })
                val draft = repo.createDraft("diary", null, diaryType = "custom")
                assertEquals(java.time.LocalDate.now().toString(), draft.diaryDate)
                queued(repo, draft)
                repo.scope.cancel(); repo.database.close()
                repo = Repository(context, name, namespace)
                repo.initialize(false)
                assertEquals("custom", repo.dao.recording(draft.id)!!.diaryType)
                assertEquals(draft.diaryDate, repo.dao.recording(draft.id)!!.diaryDate)
                assertTrue(repo.diaryTypes.value.any { it.id == "custom" })
                server.diarySupport = false
                assertEquals("DIARY_TYPE_UNSUPPORTED", assertThrows(ApiException::class.java) { repo.uploadOrPoll(draft.id) }.code)
                assertEquals(0, server.uploads)
                server.diarySupport = true
                server.loseFirstUploadResponse = true
                assertThrows(Exception::class.java) { repo.uploadOrPoll(draft.id) }
                assertFalse(repo.dao.recording(draft.id)!!.serverAck)
                assertEquals(1, server.uploads)
                for (field in listOf("diary_type", "diary_date")) {
                    server.corruptAckField = field
                    assertEquals("DIARY_METADATA_MISMATCH", assertThrows(ApiException::class.java) { repo.uploadOrPoll(draft.id) }.code)
                    assertFalse(repo.dao.recording(draft.id)!!.serverAck)
                    assertEquals(0, repo.clearSent())
                }
                server.corruptAckField = null
                assertFalse(repo.uploadOrPoll(draft.id))
                assertEquals(1, server.uploads)
                assertTrue(repo.dao.recording(draft.id)!!.serverAck)
                assertEquals("custom", server.records[draft.id]!!.getString("diary_type"))
                assertEquals(draft.diaryDate, server.records[draft.id]!!.getString("diary_date"))
            } finally { cleanup(repo, name, namespace) }
        }
    }

    @Test fun legacyDiaryWirePolicySurvivesCapabilityUpgradeAndLostAck() {
        for (loseAck in listOf(false, true)) FakeApi().use { server ->
            val name = "diary-wire-${UUID.randomUUID()}.sqlite"
            val namespace = "diary-wire-${UUID.randomUUID()}"
            var repo = Repository(context, name, namespace)
            try {
                repo.connect(server.endpoint, "", server.token, "")
                val draft = queued(repo, repo.createDraft("diary", null))
                server.loseFirstUploadResponse = loseAck
                if (loseAck) assertThrows(Exception::class.java) { repo.uploadOrPoll(draft.id) }
                else assertFalse(repo.uploadOrPoll(draft.id))
                assertEquals(false, repo.dao.recording(draft.id)!!.diaryMetadataSent)
                assertEquals(!loseAck, repo.dao.recording(draft.id)!!.serverAck)
                repo.scope.cancel(); repo.database.close()
                server.diarySupport = true
                // Real sync migration defaults the type but preserves the omitted date.
                server.records[draft.id]!!.put("diary_type", "diary")
                repo = Repository(context, name, namespace)
                repo.initialize(false)
                assertEquals(false, repo.dao.recording(draft.id)!!.diaryMetadataSent)
                if (loseAck) assertFalse(repo.uploadOrPoll(draft.id))
                assertTrue(repo.uploadOrPoll(draft.id))
                assertEquals(1, server.uploads)
                assertTrue(server.uploadRoutes.all { !it.contains("diary_date") && !it.contains("diary_type") })
                assertEquals(1, server.uploadRoutes.distinct().size)
                assertTrue(repo.dao.recording(draft.id)!!.serverAck)
                assertEquals(draft.diaryDate, repo.dao.recording(draft.id)!!.diaryDate)
            } finally { cleanup(repo, name, namespace) }
        }
    }

    @Test fun migratedUnknownDiaryPolicyRecoversAcceptedUuidBeforeAnotherPut() {
        FakeApi().use { server -> withRepository(server) { repo ->
            repo.connect(server.endpoint, "", server.token, "")
            val draft = queued(repo, repo.createDraft("diary", null))
            server.loseFirstUploadResponse = true
            assertThrows(Exception::class.java) { repo.uploadOrPoll(draft.id) }
            // A pre-v4 row has no durable wire-policy field, even after an attempted PUT.
            repo.dao.update(repo.dao.recording(draft.id)!!.copy(diaryMetadataSent = null))
            server.diarySupport = true
            server.records[draft.id]!!.put("diary_type", "diary")
            assertTrue(repo.uploadOrPoll(draft.id))
            assertEquals(1, server.uploadRoutes.size)
            assertEquals(false, repo.dao.recording(draft.id)!!.diaryMetadataSent)
            assertTrue(repo.dao.recording(draft.id)!!.serverAck)
        } }
    }

    @Test fun failedSchedulingKeepsPcmAndLetsUserFinishAgain() {
        FakeApi().use { server -> withRepository(server) { repo ->
            val draft = repo.createDraft("diary", null)
            val pcm = ByteArray(16000) { 3 }
            repo.pcm(draft.id).writeBytes(pcm)
            repo.finish(draft.id) { throw IllegalStateException("WorkManager unavailable") }
            val paused = repo.dao.recording(draft.id)!!
            assertEquals("paused", paused.status)
            assertTrue(paused.error.orEmpty().contains("нажмите «Завершить»"))
            assertArrayEquals(pcm, repo.pcm(draft.id).readBytes())
            var scheduled: String? = null
            repo.finish(draft.id) { scheduled = it }
            assertEquals(draft.id, scheduled)
            assertEquals("encoding", repo.dao.recording(draft.id)?.status)
        } }
    }

    private fun queued(repo: Repository, row: RecordingRow): RecordingRow {
        // Data/protocol fixture; the existing recorder test separately verifies real MP3 encoding.
        repo.mp3(row.id).writeBytes(ByteArray(128) { 3 })
        return row.copy(status = "queued", audioBytes = 128, audioSha = Repository.sha256(repo.mp3(row.id))).also(repo.dao::update)
    }

    private fun withRepository(server: FakeApi, block: (Repository) -> Unit) {
        val name = "category-${UUID.randomUUID()}.sqlite"
        val namespace = "category-${UUID.randomUUID()}"
        val repo = Repository(context, name, namespace)
        try { repo.initialize(false); repo.connect(server.endpoint, "", server.token, ""); block(repo) }
        finally { cleanup(repo, name, namespace) }
    }

    private fun cleanup(repo: Repository, name: String, namespace: String) {
        repo.dao.recordings().forEach { row ->
            WorkManager.getInstance(context).cancelUniqueWork("recording-${row.id}").result.get()
            repo.pcm(row.id).delete(); repo.mp3(row.id).delete(); repo.partialMp3(row.id).delete()
        }
        repo.scope.cancel(); repo.database.close(); context.deleteDatabase(name)
        context.getSharedPreferences("pts.$namespace", Context.MODE_PRIVATE).edit().clear().commit()
    }
}
