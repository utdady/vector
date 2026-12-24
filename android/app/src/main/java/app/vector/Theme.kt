package app.vector

import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.text.font.Font
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight

val Canvas = Color(0xFF141816)
val Elevated = Color(0xFF1D201E)
val Hairline = Color(0xFF2A2F2C)
val TextPrimary = Color(0xFFF3F4F6)
val TextSecondary = Color(0xFFA7ADA8)
val Muted = Color(0xFF8B928C)
val Accent = Color(0xFFC8F04B)
val OnAccent = Color(0xFF0E1110)
val Danger = Color(0xFFFF7A66)
val Amber = Color(0xFFE8B04A)
val Teal = Color(0xFF4FC3B5)

val SpaceGrotesk = FontFamily(Font(R.font.space_grotesk, FontWeight.Medium))
val Inter = FontFamily(
    Font(R.font.inter_regular, FontWeight.Normal),
    Font(R.font.inter_medium, FontWeight.Medium),
)

private val scheme = darkColorScheme(
    primary = Accent,
    onPrimary = OnAccent,
    background = Canvas,
    onBackground = TextPrimary,
    surface = Canvas,
    onSurface = TextPrimary,
    surfaceVariant = Elevated,
    onSurfaceVariant = TextSecondary,
    outline = Hairline,
    error = Danger,
)

@Composable
fun VectorTheme(content: @Composable () -> Unit) {
    MaterialTheme(colorScheme = scheme, content = content)
}
