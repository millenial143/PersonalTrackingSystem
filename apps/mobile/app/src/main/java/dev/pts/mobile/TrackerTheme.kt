package dev.pts.mobile

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp

// Matches the desktop's default palettes in apps/desktop/src/tokens.css.
internal val TrackerLightColors = lightColorScheme(
    primary = Color(0xFF236447), onPrimary = Color.White,
    primaryContainer = Color(0xFFEDF5EF), onPrimaryContainer = Color(0xFF236447),
    secondary = Color(0xFF236447), onSecondary = Color.White,
    background = Color(0xFFF5F6F3), onBackground = Color(0xFF202D2A),
    surface = Color.White, onSurface = Color(0xFF202D2A),
    surfaceTint = Color(0xFF236447), surfaceDim = Color(0xFFF5F6F3), surfaceBright = Color.White,
    surfaceContainerLowest = Color.White, surfaceContainerLow = Color.White, surfaceContainer = Color.White,
    surfaceContainerHigh = Color(0xFFEDF5EF), surfaceContainerHighest = Color(0xFFEDF5EF),
    surfaceVariant = Color(0xFFEDF5EF), onSurfaceVariant = Color(0xFF60716A),
    secondaryContainer = Color(0xFFEDF5EF), onSecondaryContainer = Color(0xFF236447),
    outline = Color(0xFF60716A), outlineVariant = Color(0xFFDCE3DE),
    error = Color(0xFF8D332D), errorContainer = Color(0xFFFFF0ED), onErrorContainer = Color(0xFF8D332D)
)

internal val TrackerDarkColors = darkColorScheme(
    primary = Color(0xFF9BD7AE), onPrimary = Color(0xFF102719),
    primaryContainer = Color(0xFF243B2D), onPrimaryContainer = Color(0xFF9BD7AE),
    secondary = Color(0xFF9BD7AE), onSecondary = Color(0xFF102719),
    background = Color(0xFF151C19), onBackground = Color(0xFFEDF4EF),
    surface = Color(0xFF1E2823), onSurface = Color(0xFFEDF4EF),
    surfaceTint = Color(0xFF9BD7AE), surfaceDim = Color(0xFF151C19), surfaceBright = Color(0xFF1E2823),
    surfaceContainerLowest = Color(0xFF151C19), surfaceContainerLow = Color(0xFF1E2823), surfaceContainer = Color(0xFF1E2823),
    surfaceContainerHigh = Color(0xFF243B2D), surfaceContainerHighest = Color(0xFF243B2D),
    surfaceVariant = Color(0xFF243B2D), onSurfaceVariant = Color(0xFFA5B7AB),
    secondaryContainer = Color(0xFF243B2D), onSecondaryContainer = Color(0xFF9BD7AE),
    outline = Color(0xFFA5B7AB), outlineVariant = Color(0xFF35473C),
    error = Color(0xFFFFC5BD), errorContainer = Color(0xFF3C2422), onErrorContainer = Color(0xFFFFC5BD)
)

@Composable
internal fun TrackerTheme(darkTheme: Boolean = isSystemInDarkTheme(), content: @Composable () -> Unit) {
    MaterialTheme(
        colorScheme = if (darkTheme) TrackerDarkColors else TrackerLightColors,
        shapes = Shapes(
            extraSmall = RoundedCornerShape(4.dp), small = RoundedCornerShape(6.dp),
            medium = RoundedCornerShape(8.dp), large = RoundedCornerShape(8.dp), extraLarge = RoundedCornerShape(12.dp)
        ),
        typography = Typography(
            headlineMedium = TextStyle(fontWeight = FontWeight.SemiBold, fontSize = 24.sp, lineHeight = 30.sp),
            titleLarge = TextStyle(fontWeight = FontWeight.SemiBold, fontSize = 20.sp, lineHeight = 26.sp),
            titleMedium = TextStyle(fontWeight = FontWeight.Medium, fontSize = 16.sp, lineHeight = 22.sp),
            bodyLarge = TextStyle(fontSize = 16.sp, lineHeight = 24.sp),
            bodyMedium = TextStyle(fontSize = 14.sp, lineHeight = 20.sp),
            bodySmall = TextStyle(fontSize = 12.sp, lineHeight = 18.sp),
            labelLarge = TextStyle(fontWeight = FontWeight.Medium, fontSize = 14.sp, lineHeight = 20.sp),
            labelMedium = TextStyle(fontWeight = FontWeight.Medium, fontSize = 12.sp, lineHeight = 16.sp),
            labelSmall = TextStyle(fontSize = 11.sp, lineHeight = 16.sp)
        ),
        content = content
    )
}
