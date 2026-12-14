package dev.pts.mobile

import androidx.compose.ui.graphics.Color
import androidx.compose.ui.graphics.SolidColor
import androidx.compose.ui.graphics.StrokeCap
import androidx.compose.ui.graphics.StrokeJoin
import androidx.compose.ui.graphics.vector.ImageVector
import androidx.compose.ui.graphics.vector.PathBuilder
import androidx.compose.ui.graphics.vector.path
import androidx.compose.ui.unit.dp

/** Small outline vectors keep navigation and recording controls legible at any scale. */
internal object TrackerIcons {
    private fun outline(name: String, draw: PathBuilder.() -> Unit) = ImageVector.Builder(name, 24.dp, 24.dp, 24f, 24f).apply {
        path(fill = null, stroke = SolidColor(Color.Black), strokeLineWidth = 1.8f, strokeLineCap = StrokeCap.Round, strokeLineJoin = StrokeJoin.Round, pathBuilder = draw)
    }.build()

    val Tasks = outline("Tasks") {
        moveTo(9f, 5f); lineTo(21f, 5f); moveTo(9f, 12f); lineTo(21f, 12f); moveTo(9f, 19f); lineTo(21f, 19f)
        moveTo(2f, 5f); lineTo(4f, 7f); lineTo(7f, 3f); moveTo(3f, 12f); lineTo(5f, 12f); moveTo(3f, 19f); lineTo(5f, 19f)
    }
    val Diary = outline("Diary") {
        moveTo(4f, 3f); lineTo(17f, 3f); lineTo(17f, 21f); lineTo(4f, 21f); close()
        moveTo(8f, 3f); lineTo(8f, 21f); moveTo(11f, 8f); lineTo(14f, 8f); moveTo(11f, 12f); lineTo(14f, 12f)
        moveTo(20f, 5f); lineTo(20f, 17f)
    }
    val Settings = outline("Settings") {
        moveTo(4f, 6f); lineTo(10f, 6f); moveTo(15f, 6f); lineTo(20f, 6f)
        moveTo(4f, 12f); lineTo(6f, 12f); moveTo(11f, 12f); lineTo(20f, 12f)
        moveTo(4f, 18f); lineTo(13f, 18f); moveTo(18f, 18f); lineTo(20f, 18f)
        moveTo(10f, 3f); lineTo(10f, 9f); lineTo(15f, 9f); lineTo(15f, 3f); close()
        moveTo(6f, 9f); lineTo(6f, 15f); lineTo(11f, 15f); lineTo(11f, 9f); close()
        moveTo(13f, 15f); lineTo(13f, 21f); lineTo(18f, 21f); lineTo(18f, 15f); close()
    }
    val Microphone = outline("Microphone") {
        moveTo(9f, 5f); curveTo(9f, 1f, 15f, 1f, 15f, 5f); lineTo(15f, 12f)
        curveTo(15f, 16f, 9f, 16f, 9f, 12f); close()
        moveTo(5f, 10f); lineTo(5f, 12f); curveTo(5f, 21f, 19f, 21f, 19f, 12f); lineTo(19f, 10f)
        moveTo(12f, 19f); lineTo(12f, 22f); moveTo(8f, 22f); lineTo(16f, 22f)
    }
    val Chevron = outline("Chevron") { moveTo(6f, 9f); lineTo(12f, 15f); lineTo(18f, 9f) }
    val Refresh = outline("Refresh") {
        moveTo(20f, 5f); lineTo(20f, 11f); lineTo(14f, 11f)
        moveTo(20f, 11f); curveTo(19f, 3f, 8f, 1f, 4f, 8f); curveTo(0f, 17f, 12f, 25f, 19f, 17f)
    }
    val Pause = outline("Pause") { moveTo(8f, 5f); lineTo(8f, 19f); moveTo(16f, 5f); lineTo(16f, 19f) }
}
