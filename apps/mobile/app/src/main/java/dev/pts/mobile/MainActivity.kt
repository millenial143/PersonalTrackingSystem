package dev.pts.mobile

import android.Manifest
import android.content.Intent
import android.content.pm.PackageManager
import android.os.Build
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.enableEdgeToEdge
import androidx.activity.compose.setContent
import androidx.activity.result.contract.ActivityResultContracts
import androidx.activity.compose.rememberLauncherForActivityResult
import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.layout.*
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.*
import androidx.compose.runtime.*
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.PasswordVisualTransformation
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.launch
import kotlinx.coroutines.withContext
import java.net.URI
import java.time.Instant
import java.time.ZoneId
import java.time.format.DateTimeFormatter

class MainActivity : ComponentActivity() {
    private val startTab = mutableIntStateOf(0)
    private val navigationEvent = mutableIntStateOf(0)
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        enableEdgeToEdge()
        if (BuildConfig.DEBUG) startTab.intValue = intent.getIntExtra("start_tab", 0).coerceIn(0, 2)
        setContent { TrackerScreen(this, startTab.intValue, navigationEvent.intValue) }
    }
    override fun onNewIntent(intent: Intent) {
        super.onNewIntent(intent)
        if (BuildConfig.DEBUG && intent.hasExtra("start_tab")) {
            startTab.intValue = intent.getIntExtra("start_tab", startTab.intValue).coerceIn(0, 2)
            navigationEvent.intValue++
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun TrackerScreen(activity: ComponentActivity, initialTab: Int = 0, navigationEvent: Int = 0) {
    val repo = remember { activity.repository() }
    val ready by repo.ready.collectAsState()
    val projects by repo.dao.observeProjects().collectAsState(initial = emptyList())
    val recordings by repo.dao.observeRecordings().collectAsState(initial = emptyList())
    val connection by repo.connected.collectAsState()
    val activeId by RecordingService.activeRecording.collectAsState()
    var selectedDraft by remember { mutableStateOf<String?>(null) }
    var stoppingRecording by remember { mutableStateOf<String?>(null) }
    val current = currentRecording(recordings, activeId, selectedDraft)
    val message by repo.message.collectAsState()
    val diaryTypes by repo.diaryTypes.collectAsState()
    var selectedDiaryType by remember { mutableStateOf("diary") }
    val scope = rememberCoroutineScope()
    var tab by remember { mutableIntStateOf(initialTab) }
    val listState = rememberLazyListState()
    LaunchedEffect(initialTab, navigationEvent) { tab = initialTab }
    LaunchedEffect(tab) { listState.scrollToItem(0) }
    LaunchedEffect(activeId) {
        if (stoppingRecording != activeId) stoppingRecording = null
        activeId?.let {
            selectedDraft = it
            if (tab != 2) listState.scrollToItem(0)
        }
    }
    var selectedProject by remember { mutableStateOf<String?>(null) }
    var selectedCategory by remember { mutableStateOf(TaskCategory.ACTIVE) }
    var busy by remember { mutableStateOf(false) }
    var pendingRecord by remember { mutableStateOf<(() -> Unit)?>(null) }
    var deleteDraft by remember { mutableStateOf<RecordingRow?>(null) }
    var retarget by remember { mutableStateOf<RecordingRow?>(null) }
    fun action(block: () -> Unit) {
        if (busy) return
        scope.launch {
            busy = true
            try { withContext(Dispatchers.IO) { block() } } catch (error: Exception) { repo.message.value = Repository.safeMessage(error) }
            finally { busy = false }
        }
    }
    fun startService(id: String) {
        try { activity.startForegroundService(Intent(activity, RecordingService::class.java).setAction(RecordingService.START).putExtra("id", id)) }
        catch (error: Exception) { repo.message.value = Repository.safeMessage(error) }
    }
    fun start(kind: String, project: String?, resumeId: String? = null, category: String = TaskCategory.ACTIVE, diaryType: String = "diary") {
        if (busy || RecordingService.activeId != null) return
        scope.launch {
            busy = true
            try {
                val id = resumeId ?: withContext(Dispatchers.IO) { repo.createDraft(kind, project, category, diaryType).id }
                selectedDraft = id
                startService(id)
            } catch (error: Exception) { repo.message.value = Repository.safeMessage(error) }
            finally { busy = false }
        }
    }
    fun controlRecording(action: String, id: String) {
        if (stoppingRecording != null || RecordingService.activeId != id) return
        stoppingRecording = id
        try {
            activity.startService(Intent(activity, RecordingService::class.java).setAction(action).putExtra("id", id))
        } catch (_: IllegalStateException) {
            stoppingRecording = null
            repo.message.value = "Откройте приложение, чтобы управлять записью."
        }
    }

    val permission = rememberLauncherForActivityResult(ActivityResultContracts.RequestMultiplePermissions()) {
        if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) pendingRecord?.invoke()
        else repo.message.value = "Для записи нужен доступ к микрофону. Черновики сохранены; разрешение можно включить в настройках Android."
        pendingRecord = null
    }
    fun withMicrophone(block: () -> Unit) {
        if (activity.checkSelfPermission(Manifest.permission.RECORD_AUDIO) == PackageManager.PERMISSION_GRANTED) block()
        else {
            pendingRecord = block
            permission.launch(if (Build.VERSION.SDK_INT >= 33) arrayOf(Manifest.permission.RECORD_AUDIO, Manifest.permission.POST_NOTIFICATIONS) else arrayOf(Manifest.permission.RECORD_AUDIO))
        }
    }

    TrackerTheme {
        Scaffold(containerColor = MaterialTheme.colorScheme.background, topBar = {
            Surface(color = MaterialTheme.colorScheme.surface) {
                Column(Modifier.fillMaxWidth().statusBarsPadding()) {
                    Text("Personal Tracking System", style = MaterialTheme.typography.titleMedium, modifier = Modifier.padding(horizontal = 16.dp, vertical = 14.dp))
                    HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                }
            }
        }, bottomBar = {
            Column {
                HorizontalDivider(color = MaterialTheme.colorScheme.outlineVariant)
                NavigationBar(containerColor = MaterialTheme.colorScheme.surface, tonalElevation = 0.dp) {
                    listOf("Задачи" to TrackerIcons.Tasks, "Дневник" to TrackerIcons.Diary, "Настройки" to TrackerIcons.Settings).forEachIndexed { index, (label, icon) ->
                        NavigationBarItem(selected = tab == index, onClick = { tab = index }, icon = { Icon(icon, contentDescription = null) }, label = { Text(label) }, modifier = Modifier.testTag("tab-$index"))
                    }
                }
            }
        }) { padding ->
            if (!ready) Box(Modifier.fillMaxSize().padding(padding), contentAlignment = Alignment.Center) { CircularProgressIndicator() }
            else LazyColumn(Modifier.fillMaxSize().padding(padding).testTag("main-list"), state = listState, contentPadding = PaddingValues(horizontal = 16.dp, vertical = 16.dp), verticalArrangement = Arrangement.spacedBy(12.dp)) {
                if (message != null) item {
                    TrackerCard {
                        Column(Modifier.padding(14.dp)) { Text(message.orEmpty(), style = MaterialTheme.typography.bodyMedium, modifier = Modifier.testTag("message")); TextButton(onClick = { repo.message.value = null }) { Text("Понятно") } }
                    }
                }
                if (tab == 2) item(key = "connection-settings") {
                    SettingsPanel(activity, connection, busy, clearSent = { action { repo.clearSent() } }, connect = { address, port, token, ca, respond ->
                        if (!busy) scope.launch {
                            busy = true
                            try {
                                withContext(Dispatchers.IO) { repo.connect(address, port, token, ca) }
                                respond(null)
                            } catch (error: kotlinx.coroutines.CancellationException) { throw error }
                            catch (error: Exception) { respond(connectionProblem(error)) }
                            finally { busy = false }
                        }
                    })
                }
                else {
                    item {
                        Text(if (tab == 0) "Голосовые задачи" else "Мой дневник", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
                    }
                    if (connection == null) item {
                        TrackerCard { Column(Modifier.padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) { Text("Подключите свой сервер", style = MaterialTheme.typography.titleMedium); Text("Адрес и ключ устройства нужны для отправки записей.", style = MaterialTheme.typography.bodyMedium); Button(onClick = { tab = 2 }, shape = MaterialTheme.shapes.medium, modifier = Modifier.heightIn(min = 48.dp)) { Text("Настроить подключение") } } }
                    }
                    if (activeId != null && current == null) item { Text("Подготавливаем запись…") }
                    current?.let { row -> item(key = "current-recording") {
                        CurrentRecordingPanel(
                            row, diaryTypes.firstOrNull { it.id == row.diaryType }?.name,
                            busy, activeId == row.id, stopping = stoppingRecording == row.id,
                            pause = { controlRecording(RecordingService.PAUSE, row.id) },
                            resume = { withMicrophone { start(row.kind, row.projectId, row.id) } },
                            finish = {
                                if (RecordingService.activeId == row.id) controlRecording(RecordingService.FINISH, row.id)
                                else action { repo.finish(row.id) }
                            },
                            newRecording = { selectedDraft = null },
                            delete = { deleteDraft = row }
                        )
                    } }
                    if (tab == 0 && connection != null && activeId == null && current == null) item {
                        TaskDestinationPicker(projects, selectedProject, selectedCategory, busy,
                            selectProject = { selectedProject = it }, selectCategory = { selectedCategory = it },
                            refresh = { action { repo.refreshProjects() } })
                    }
                    if (tab == 1 && connection != null && activeId == null && current == null) item {
                        DiaryTypePicker(diaryTypes, selectedDiaryType, busy, select = { selectedDiaryType = it }, refresh = { action { repo.refreshProjects() } })
                    }
                    if (current == null && activeId == null) item {
                        Button(onClick = {
                            // Capture the destination before a permission dialog can delay creation.
                            val kind = if (tab == 0) "task" else "diary"
                            val project = if (tab == 0) selectedProject else null
                            val category = if (tab == 0) selectedCategory else TaskCategory.ACTIVE
                            val diaryType = selectedDiaryType
                            withMicrophone { start(kind, project, category = category, diaryType = diaryType) }
                        },
                            enabled = connection != null && !busy && recordings.none { it.status == "recording" } && ((tab == 1 && diaryTypes.any { it.id == selectedDiaryType }) || (tab == 0 && projects.any { it.id == selectedProject })),
                            modifier = Modifier.fillMaxWidth().heightIn(min = 72.dp).testTag("start-recording"), shape = RoundedCornerShape(8.dp)) {
                            Icon(TrackerIcons.Microphone, contentDescription = null)
                            Spacer(Modifier.width(10.dp))
                            Text(if (tab == 0) "Надиктовать задачу" else "Сделать запись", style = MaterialTheme.typography.titleMedium)
                        }
                    }
                    item { Text("Мои записи", style = MaterialTheme.typography.titleMedium) }
                    val filtered = recordings.filter { it.id != current?.id && it.kind == if (tab == 0) "task" else "diary" }
                    if (filtered.isEmpty() && current == null) item { Text("Здесь появятся черновики и отправленные записи. Можно поставить запись на паузу и вернуться позже.", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.padding(vertical = 14.dp)) }
                    items(filtered, key = { it.id }) { row ->
                        RecordingCard(row, busy || activeId != null, resume = {
                            selectedDraft = row.id
                            scope.launch { listState.scrollToItem(0) }
                        }, pause = { controlRecording(RecordingService.PAUSE, row.id) }, retry = { action { repo.retry(row.id) } }, reselect = { retarget = row })
                    }
                }
                item { Spacer(Modifier.height(12.dp)) }
            }
        }
        deleteDraft?.let { row -> AlertDialog(onDismissRequest = { deleteDraft = null }, title = { Text("Удалить черновик?") }, text = { Text("Эта запись ещё не отправлена. Восстановить её после удаления не получится.") }, confirmButton = { TextButton(onClick = { deleteDraft = null; action { repo.discardDraft(row.id) } }) { Text("Удалить") } }, dismissButton = { TextButton(onClick = { deleteDraft = null }) { Text("Отмена") } }) }
        retarget?.let { row -> AlertDialog(onDismissRequest = { retarget = null }, title = { Text("Выберите другой проект") }, text = { Column { projects.forEach { project -> TextButton(onClick = { retarget = null; action { repo.reselectProject(row.id, project.id) } }) { Text(project.name) } } } }, confirmButton = {}, dismissButton = { TextButton(onClick = { retarget = null }) { Text("Отмена") } }) }
    }
}

@Composable
private fun TrackerCard(modifier: Modifier = Modifier, content: @Composable ColumnScope.() -> Unit) {
    Card(modifier.fillMaxWidth(), shape = RoundedCornerShape(8.dp), border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant),
        colors = CardDefaults.cardColors(containerColor = MaterialTheme.colorScheme.surface), content = content)
}

@Composable
internal fun TaskDestinationPicker(projects: List<ProjectRow>, selectedProject: String?, selectedCategory: String, busy: Boolean,
    selectProject: (String) -> Unit, selectCategory: (String) -> Unit, refresh: () -> Unit) {
    var projectMenu by remember { mutableStateOf(false) }
    var categoryMenu by remember { mutableStateOf(false) }
    val projectName = projects.find { it.id == selectedProject }?.let { it.name.takeIf(String::isNotBlank) ?: "Без названия" } ?: "Выберите проект"
    TrackerCard {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Row(verticalAlignment = Alignment.CenterVertically, horizontalArrangement = Arrangement.spacedBy(4.dp)) {
                Box(Modifier.weight(1f)) {
                    OutlinedButton(onClick = { projectMenu = true }, enabled = !busy && projects.isNotEmpty(), shape = MaterialTheme.shapes.medium,
                        modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("project-selector").semantics { stateDescription = projectName },
                        contentPadding = PaddingValues(horizontal = 12.dp), border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
                        Column(Modifier.weight(1f), horizontalAlignment = Alignment.Start) {
                            Text("Проект", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
                            Text(projectName, style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurface)
                        }
                        Icon(TrackerIcons.Chevron, contentDescription = null, modifier = Modifier.size(20.dp))
                    }
                    DropdownMenu(expanded = projectMenu, onDismissRequest = { projectMenu = false }, modifier = Modifier.heightIn(max = 320.dp)) {
                        projects.forEach { project ->
                            DropdownMenuItem(text = {
                                Column {
                                    Text(project.name.takeIf { it.isNotBlank() } ?: "Без названия")
                                    projects.find { it.id == project.parentId }?.name?.takeIf { it.isNotBlank() }?.let { Text(it, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant) }
                                }
                            }, onClick = { selectProject(project.id); projectMenu = false },
                                modifier = Modifier.heightIn(min = 48.dp).testTag("project-${project.id}").semantics { stateDescription = if (project.id == selectedProject) "Выбран" else "Не выбран" })
                        }
                    }
                }
                IconButton(onClick = refresh, enabled = !busy, modifier = Modifier.size(48.dp).testTag("refresh-projects")) {
                    Icon(TrackerIcons.Refresh, contentDescription = "Обновить проекты")
                }
            }
            if (projects.isEmpty()) Text("Сначала синхронизируйте проекты с компьютера, затем обновите список.", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
            Box {
                OutlinedButton(onClick = { categoryMenu = true }, enabled = !busy, shape = MaterialTheme.shapes.medium,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("category-selector").semantics { stateDescription = TaskCategory.label(selectedCategory) },
                    contentPadding = PaddingValues(horizontal = 12.dp), border = BorderStroke(1.dp, MaterialTheme.colorScheme.outlineVariant)) {
                    Text("Категория", style = MaterialTheme.typography.bodyMedium, color = MaterialTheme.colorScheme.onSurfaceVariant)
                    Spacer(Modifier.weight(1f))
                    Text(TaskCategory.label(selectedCategory), style = MaterialTheme.typography.bodyMedium)
                    Spacer(Modifier.width(8.dp))
                    Icon(TrackerIcons.Chevron, contentDescription = null, modifier = Modifier.size(20.dp))
                }
                DropdownMenu(expanded = categoryMenu, onDismissRequest = { categoryMenu = false }) {
                    TaskCategory.values.forEach { category ->
                        DropdownMenuItem(text = { Text(TaskCategory.label(category)) }, onClick = { selectCategory(category); categoryMenu = false },
                            modifier = Modifier.heightIn(min = 48.dp).testTag("category-$category").semantics { stateDescription = if (category == selectedCategory) "Выбрана" else "Не выбрана" })
                    }
                }
            }
        }
    }
}

@Composable
internal fun DiaryTypePicker(types: List<DiaryType>, selected: String, busy: Boolean, select: (String) -> Unit, refresh: () -> Unit) {
    TrackerCard { Column(Modifier.padding(16.dp)) {
        Text("Тип записи", style = MaterialTheme.typography.titleMedium)
        types.forEach { type ->
            FilterChip(selected = selected == type.id, onClick = { select(type.id) }, enabled = !busy, label = { Text(type.name) }, modifier = Modifier.heightIn(min = 48.dp).testTag("diary-type-${type.id}"))
        }
        if (types.isEmpty()) Text("Нет доступных типов. Включите тип в настройках обработки на компьютере.")
        TextButton(onClick = refresh, enabled = !busy, modifier = Modifier.heightIn(min = 48.dp).testTag("refresh-diary-types")) { Text("Обновить типы") }
    } }
}

internal fun currentRecording(rows: List<RecordingRow>, activeId: String?, selectedDraft: String?): RecordingRow? =
    if (activeId != null) rows.find { it.id == activeId && it.status in setOf("recording", "paused") }
    else rows.find { it.id == selectedDraft && it.status == "paused" }

private fun recordingTime(bytes: Long): String {
    val seconds = bytes / RecordingPolicy.BYTES_PER_SECOND
    return "${(seconds / 60).toString().padStart(2, '0')}:${(seconds % 60).toString().padStart(2, '0')}"
}

@Composable
internal fun CurrentRecordingPanel(
    row: RecordingRow, diaryTypeName: String?, busy: Boolean, capturing: Boolean, stopping: Boolean,
    pause: () -> Unit, resume: () -> Unit, finish: () -> Unit, newRecording: () -> Unit, delete: () -> Unit
) {
    val recording = row.status == "recording"
    val state = when {
        stopping -> "Сохраняем запись…"
        recording -> "Идёт запись"
        capturing -> "Сохраняем запись…"
        else -> "На паузе"
    }
    val destination = if (row.kind == "task") "${row.projectName.ifBlank { "Голосовая задача" }} · ${TaskCategory.label(row.category)}"
        else "Дневник · ${diaryTypeName ?: row.diaryType}"
    TrackerCard(Modifier.testTag("recording-${row.id}")) {
        Column(Modifier.fillMaxWidth().padding(16.dp), verticalArrangement = Arrangement.spacedBy(8.dp)) {
            Text("$state · ${recordingTime(row.pcmBytes)}", style = MaterialTheme.typography.titleMedium)
            Text(destination, color = MaterialTheme.colorScheme.onSurfaceVariant)
            row.error?.let { Text(it, color = MaterialTheme.colorScheme.error) }
            Row(horizontalArrangement = Arrangement.spacedBy(8.dp)) {
                if (recording) {
                    OutlinedButton(onClick = pause, enabled = !stopping, modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("pause-${row.id}")) { Text("Пауза") }
                } else {
                    Button(onClick = resume, enabled = !busy && !capturing && row.pcmBytes < RecordingPolicy.MAX_PCM_BYTES,
                        modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("resume-${row.id}")) { Text("Продолжить") }
                }
                val canFinish = if (recording) capturing else !capturing && row.pcmBytes >= RecordingPolicy.BYTES_PER_SECOND / 4
                Button(onClick = finish, enabled = !busy && !stopping && canFinish, modifier = Modifier.weight(1f).heightIn(min = 48.dp).testTag("finish-${row.id}")) {
                    Text("Завершить")
                }
            }
            if (!recording && !capturing) {
                TextButton(onClick = newRecording, enabled = !busy, modifier = Modifier.heightIn(min = 48.dp)) { Text("Отложить черновик") }
                TextButton(onClick = delete, enabled = !busy, modifier = Modifier.heightIn(min = 48.dp)) { Text("Удалить черновик") }
            }
        }
    }
}

@Composable
internal fun RecordingCard(row: RecordingRow, busy: Boolean, resume: () -> Unit, pause: () -> Unit, retry: () -> Unit, reselect: () -> Unit) {
    val state = when (row.status) { "recording" -> "Идёт запись"; "paused" -> "На паузе"; "encoding" -> "Подготовка MP3"; "queued" -> "Ожидает отправки"; "uploading" -> "Отправка"; "processing" -> "Отправлено · обработка"; "ready" -> "Готово"; else -> "Нужно внимание" }
    TrackerCard(Modifier.testTag("recording-${row.id}")) {
        Column(Modifier.padding(12.dp), verticalArrangement = Arrangement.spacedBy(6.dp)) {
            Row(Modifier.fillMaxWidth()) { Text(state, style = MaterialTheme.typography.labelMedium, color = if (row.status == "recording") MaterialTheme.colorScheme.error else MaterialTheme.colorScheme.primary, modifier = Modifier.weight(1f)); Text(recordingTime(row.pcmBytes), style = MaterialTheme.typography.labelMedium) }
            Text(if (row.kind == "task") row.resultText?.trim()?.takeIf { it.isNotEmpty() }?.take(160) ?: row.projectName.takeIf { it.isNotBlank() } ?: "Голосовая задача" else "Дневниковая запись", style = MaterialTheme.typography.titleMedium, modifier = Modifier.testTag("recording-title-${row.id}"))
            if (row.kind == "task") Text(TaskCategory.label(row.category), style = MaterialTheme.typography.labelMedium, color = MaterialTheme.colorScheme.onSurfaceVariant, modifier = Modifier.testTag("recording-category-${row.id}"))
            Text(runCatching { DateTimeFormatter.ofPattern("d MMM · HH:mm").withZone(ZoneId.systemDefault()).format(Instant.parse(row.createdAt)) }.getOrDefault(row.createdAt), style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
            if (row.error != null) Text(row.error, style = MaterialTheme.typography.bodySmall, color = MaterialTheme.colorScheme.error)
            if (row.localAudioDeleted) Text("Аудио на сервере · локальная копия удалена", style = MaterialTheme.typography.labelSmall)
            when (row.status) {
                "recording" -> Button(onClick = pause, shape = MaterialTheme.shapes.medium, modifier = Modifier.heightIn(min = 48.dp).testTag("pause-${row.id}")) { Icon(TrackerIcons.Pause, contentDescription = null, modifier = Modifier.size(18.dp)); Spacer(Modifier.width(6.dp)); Text("Пауза") }
                "paused" -> {
                    OutlinedButton(onClick = resume, enabled = !busy, modifier = Modifier.heightIn(min = 48.dp).testTag("open-draft-${row.id}")) { Text("Открыть черновик") }
                }
                "failed" -> {
                    if (!row.serverAck && row.errorCode == "PROJECT_UNAVAILABLE") TextButton(onClick = reselect, enabled = !busy, modifier = Modifier.heightIn(min = 48.dp)) { Text("Выбрать другой проект") }
                    else OutlinedButton(onClick = retry, enabled = !busy, shape = MaterialTheme.shapes.medium, modifier = Modifier.heightIn(min = 48.dp).testTag("retry-${row.id}")) { Text("Повторить") }
                }
            }
        }
    }
}

@Composable
private fun SettingsPanel(
    activity: ComponentActivity,
    connection: ConnectionSettings?,
    busy: Boolean,
    clearSent: () -> Unit,
    connect: (String, String, String, String, (String?) -> Unit) -> Unit
) {
    var address by remember { mutableStateOf("") }
    var port by remember { mutableStateOf("") }
    var token by remember { mutableStateOf("") }
    var ca by remember { mutableStateOf("") }
    var problem by remember { mutableStateOf<String?>(null) }
    var verified by remember { mutableStateOf(false) }
    fun clearResult() { problem = null; verified = false }
    val scope = rememberCoroutineScope()
    LaunchedEffect(connection) {
        connection?.let { val uri = URI(it.endpoint); address = "${uri.scheme}://${uri.host}"; port = if (uri.port > 0) uri.port.toString() else ""; ca = it.caPem }
    }
    val certificatePicker = rememberLauncherForActivityResult(ActivityResultContracts.OpenDocument()) { uri ->
        if (uri != null) scope.launch {
            clearResult()
            try { ca = withContext(Dispatchers.IO) { activity.contentResolver.openInputStream(uri)?.use { input -> val output = java.io.ByteArrayOutputStream(); val buffer = ByteArray(4096); while (true) { val count = input.read(buffer); if (count < 0) break; require(output.size() + count <= 65536) { "Сертификат слишком большой" }; output.write(buffer, 0, count) }; output.toString("UTF-8") } ?: throw IllegalArgumentException("Не удалось прочитать сертификат") } }
            catch (error: kotlinx.coroutines.CancellationException) { throw error }
            catch (_: Exception) { problem = "Не удалось прочитать сертификат. Выберите доступный файл CA в формате PEM." }
        }
    }
    Column(verticalArrangement = Arrangement.spacedBy(12.dp), modifier = Modifier.fillMaxWidth()) {
        Text("Подключение", style = MaterialTheme.typography.headlineMedium, fontWeight = FontWeight.SemiBold)
        Text("Ваш сервер хранит записи и синхронизирует их с компьютером.", color = MaterialTheme.colorScheme.onSurfaceVariant)
        OutlinedTextField(address, { address = it; clearResult() }, enabled = !busy, label = { Text("Адрес сервера") }, placeholder = { Text("https://my-server.example") }, singleLine = true, modifier = Modifier.fillMaxWidth().testTag("server-address"))
        OutlinedTextField(port, { port = it.filter(Char::isDigit).take(5); clearResult() }, enabled = !busy, label = { Text("Порт") }, placeholder = { Text("443") }, singleLine = true, modifier = Modifier.fillMaxWidth().testTag("server-port"))
        OutlinedTextField(token, { token = it.take(4096); clearResult() }, enabled = !busy, label = { Text("Ключ устройства") }, placeholder = { Text(if (connection != null) "Сохранён; введите новый для замены" else "Ключ роли mobile") }, visualTransformation = PasswordVisualTransformation(), singleLine = true, modifier = Modifier.fillMaxWidth().testTag("server-token"))
        Row(verticalAlignment = Alignment.CenterVertically) { Text(if (ca.isBlank()) "Системные сертификаты" else "Добавлен доверенный CA", modifier = Modifier.weight(1f), style = MaterialTheme.typography.bodySmall); TextButton(onClick = { certificatePicker.launch(arrayOf("*/*")) }, enabled = !busy) { Text("Выбрать сертификат CA") } }
        if (ca.isNotBlank()) TextButton(onClick = { ca = ""; clearResult() }, enabled = !busy) { Text("Убрать дополнительный CA") }
        Button(onClick = {
            clearResult()
            connect(address, port, token, ca) { error ->
                problem = error
                verified = error == null
                if (verified) token = ""
            }
        }, enabled = !busy, shape = MaterialTheme.shapes.medium,
            modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("connect")) {
            Text(if (busy) "Проверяем…" else "Сохранить и проверить")
        }
        problem?.let {
            Text(it, color = MaterialTheme.colorScheme.error,
                modifier = Modifier.testTag("connection-error").semantics { liveRegion = LiveRegionMode.Polite })
        }
        if (connection != null) Text(
            if (verified) "Подключение проверено · ${connection.endpoint}" else "Сохранённое подключение · ${connection.endpoint}",
            style = MaterialTheme.typography.bodySmall, modifier = Modifier.testTag("connected")
        )
        HorizontalDivider(Modifier.padding(vertical = 8.dp))
        Text("Место на устройстве", style = MaterialTheme.typography.titleLarge)
        Text("Можно удалить локальное аудио, которое сервер уже надёжно сохранил. Черновики и неотправленные записи останутся.", style = MaterialTheme.typography.bodyMedium)
        OutlinedButton(onClick = clearSent, enabled = !busy, shape = MaterialTheme.shapes.medium, modifier = Modifier.fillMaxWidth().heightIn(min = 48.dp).testTag("clear-sent")) { Text("Удалить отправленные записи") }
        Text("Personal Tracking System · ${BuildConfig.VERSION_NAME}", style = MaterialTheme.typography.labelSmall, color = MaterialTheme.colorScheme.onSurfaceVariant)
    }
}
