package dev.pts.mobile

import android.content.Intent
import androidx.test.ext.junit.runners.AndroidJUnit4
import androidx.test.platform.app.InstrumentationRegistry
import androidx.work.WorkManager
import java.io.File
import java.io.FileOutputStream
import org.json.JSONObject
import org.junit.Assert.*
import org.junit.Test
import org.junit.runner.RunWith

/** Test APK only: synthetic PCM traverses the actual production encoding and upload workers. */
@RunWith(AndroidJUnit4::class)
class E2ETests {
    @Test fun uploadTaskAndDiaryToActualServer() {
        val context = InstrumentationRegistry.getInstrumentation().targetContext
        val arguments = InstrumentationRegistry.getArguments()
        val repo = context.repository()
        val deadline = System.currentTimeMillis() + 20000
        while (!repo.ready.value && System.currentTimeMillis() < deadline) Thread.sleep(50)
        val keyFile = File(context.filesDir, "e2e/device-key")
        val key = try { keyFile.readText().trim() } finally { keyFile.delete() }
        val source = File(context.filesDir, "e2e/synthetic.pcm")
        val endpoint = requireNotNull(arguments.getString("endpoint"))
        val project = requireNotNull(arguments.getString("project_id"))
        val caFile = File(context.filesDir, "e2e/root-ca.pem")
        val ca = if (caFile.exists()) try { caFile.readText() } finally { caFile.delete() } else ""
        if (ca.isNotEmpty()) {
            assertThrows(javax.net.ssl.SSLException::class.java) { repo.connect(endpoint, "", key, "") }
            assertNull("An untrusted server must not become the saved connection", repo.settings.load())
        }
        repo.connect(endpoint, "", key, ca)
        val rows = listOf(repo.createDraft("task", project), repo.createDraft("diary", null))
        for (row in rows) {
            FileOutputStream(repo.pcm(row.id)).use { output -> source.inputStream().use { it.copyTo(output) }; output.fd.sync() }
            repo.dao.update(row.copy(pcmBytes = source.length()))
            repo.finish(row.id)
        }
        val uploadDeadline = System.currentTimeMillis() + 120000
        while (System.currentTimeMillis() < uploadDeadline && rows.any { repo.dao.recording(it.id)?.serverAck != true }) Thread.sleep(250)
        for (row in rows) {
            val stored = requireNotNull(repo.dao.recording(row.id))
            assertTrue("Actual server did not acknowledge ${row.kind}: ${stored.error}", stored.serverAck)
            val repeated = ApiClient(requireNotNull(repo.settings.load())).upload(stored, repo.mp3(row.id)).getJSONObject("recording")
            assertEquals(row.id, repeated.getString("id"))
            WorkManager.getInstance(context).cancelUniqueWork("recording-${row.id}").result.get()
        }
        source.delete()
        val result = JSONObject().put("task_recording_id", rows[0].id).put("diary_recording_id", rows[1].id).put("project_id", project)
            .put("tls_custom_ca_verified", ca.isNotEmpty())
        File(context.filesDir, "e2e/result.json").writeText(result.toString())
        println("PTS_E2E_RESULT=$result")
        context.startActivity(Intent(context, MainActivity::class.java).addFlags(Intent.FLAG_ACTIVITY_NEW_TASK))
    }
}
