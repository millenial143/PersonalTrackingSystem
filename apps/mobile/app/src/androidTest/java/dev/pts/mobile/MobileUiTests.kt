package dev.pts.mobile

import android.content.res.Configuration
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Text
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.semantics.SemanticsProperties
import androidx.compose.ui.test.*
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.unit.dp
import androidx.test.ext.junit.runners.AndroidJUnit4
import org.junit.Assert.assertEquals
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith

@RunWith(AndroidJUnit4::class)
class MobileUiTests {
    @get:Rule val compose = createComposeRule()

    @Test fun diaryTypePickerUsesServerChoicesAndDisablesBusyControls() {
        var choice = "diary"
        var busy by mutableStateOf(false)
        compose.setContent {
            TrackerTheme {
                var selected by remember { mutableStateOf("diary") }
                DiaryTypePicker(listOf(DiaryType("diary", "Дневник"), DiaryType("custom", "Своя запись")), selected, busy,
                    select = { selected = it; choice = it }, refresh = {})
            }
        }
        compose.onNodeWithTag("diary-type-custom").assertHeightIsAtLeast(48.dp).performClick().assertIsSelected()
        compose.runOnIdle { assertEquals("custom", choice); busy = true }
        compose.onNodeWithTag("diary-type-diary").assertIsNotEnabled()
        compose.onNodeWithTag("refresh-diary-types").assertIsNotEnabled()
    }

    @Test fun categoryAndProjectSelectorsExposeChoiceAndKeepTouchTargets() {
        var choice = TaskCategory.ACTIVE
        compose.setContent {
            TrackerTheme {
                var category by remember { mutableStateOf(TaskCategory.ACTIVE) }
                var project by remember { mutableStateOf<String?>(null) }
                TaskDestinationPicker(listOf(ProjectRow("test-project", "Мой проект", "")), project, category, false,
                    selectProject = { project = it }, selectCategory = { category = it; choice = it }, refresh = {})
            }
        }
        compose.onNodeWithTag("project-selector").assertHeightIsAtLeast(48.dp).performClick()
        compose.onNodeWithTag("project-test-project").assertHeightIsAtLeast(48.dp).performClick()
        compose.onNodeWithTag("project-selector").assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, "Мой проект"))
        for (category in listOf(TaskCategory.INACTIVE, TaskCategory.IDEA, TaskCategory.ACTIVE)) {
            compose.onNodeWithTag("category-selector").assertHeightIsAtLeast(48.dp).performClick()
            compose.onNodeWithTag("category-$category").assertHeightIsAtLeast(48.dp).performClick()
            compose.onNodeWithTag("category-selector").assert(SemanticsMatcher.expectValue(SemanticsProperties.StateDescription, TaskCategory.label(category)))
            compose.runOnIdle { assertEquals(category, choice) }
        }
    }

    @Test fun busyDestinationControlsCannotChangeNewRecordingDestination() {
        compose.setContent {
            TrackerTheme {
                TaskDestinationPicker(listOf(ProjectRow("project", "Мой проект", "")), "project", TaskCategory.ACTIVE, true,
                    selectProject = { error("busy") }, selectCategory = { error("busy") }, refresh = { error("busy") })
            }
        }
        compose.onNodeWithTag("project-selector").assertIsNotEnabled()
        compose.onNodeWithTag("category-selector").assertIsNotEnabled()
        compose.onNodeWithTag("refresh-projects").assertIsNotEnabled()
    }

    @Test fun themeFollowsSystemNightModeAndUsesDesktopPalette() {
        var night by mutableStateOf(false)
        compose.setContent {
            val configuration = Configuration(LocalConfiguration.current).apply {
                uiMode = (uiMode and Configuration.UI_MODE_NIGHT_MASK.inv()) or
                    if (night) Configuration.UI_MODE_NIGHT_YES else Configuration.UI_MODE_NIGHT_NO
            }
            CompositionLocalProvider(LocalConfiguration provides configuration) {
                TrackerTheme {
                    Text("${MaterialTheme.colorScheme.background.value}:${MaterialTheme.colorScheme.primary.value}:${MaterialTheme.colorScheme.onSurface.value}")
                }
            }
        }
        compose.onNodeWithText("${TrackerLightColors.background.value}:${TrackerLightColors.primary.value}:${TrackerLightColors.onSurface.value}").assertExists()
        compose.runOnIdle { night = true }
        compose.onNodeWithText("${TrackerDarkColors.background.value}:${TrackerDarkColors.primary.value}:${TrackerDarkColors.onSurface.value}").assertExists()
    }

    @Test fun emptyTaskResultStillShowsTitleAndPersistedCategory() {
        val row = RecordingRow("row", "task", "project", "", "2026-12-13T00:00:00Z", "", "", "", resultText = "  ", category = TaskCategory.IDEA)
        compose.setContent {
            TrackerTheme(darkTheme = true) {
                RecordingCard(row, false, resume = {}, pause = {}, retry = {}, reselect = {})
            }
        }
        compose.onNodeWithTag("recording-title-row").assertTextEquals("Голосовая задача")
        compose.onNodeWithTag("recording-category-row").assertTextEquals("Идея")
        compose.onNodeWithTag("open-draft-row").assertHeightIsAtLeast(48.dp)
    }

    @Test fun pendingStopDisablesBothRecordingCommands() {
        val row = RecordingRow("current", "task", "project", "Тест", "2026-12-13T00:00:00Z", "", "", "", status = "recording", pcmBytes = 32000)
        compose.setContent {
            TrackerTheme {
                CurrentRecordingPanel(row, null, busy = false, capturing = true, stopping = true,
                    pause = {}, resume = {}, finish = {}, newRecording = {}, delete = {})
            }
        }
        compose.onNodeWithTag("pause-current").assertIsNotEnabled()
        compose.onNodeWithTag("finish-current").assertIsNotEnabled()
    }

    @Test fun diaryRemainsSeparateFromTaskCategory() {
        val row = RecordingRow("diary", "diary", null, "", "2026-12-13T00:00:00Z", "", "", "")
        compose.setContent {
            TrackerTheme {
                RecordingCard(row, false, resume = {}, pause = {}, retry = {}, reselect = {})
            }
        }
        compose.onNodeWithTag("recording-title-diary").assertTextEquals("Дневниковая запись")
        compose.onNodeWithTag("recording-category-diary").assertDoesNotExist()
    }
}
