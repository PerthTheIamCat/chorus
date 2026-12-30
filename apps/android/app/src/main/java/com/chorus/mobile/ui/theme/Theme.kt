package com.chorus.mobile.ui.theme

import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color

val ChorusAccent = Color(0xFF6C5CE7)
val ChorusAccentDark = Color(0xFFA296F8)

private val LightColorScheme = lightColorScheme(
    primary = ChorusAccent,
    onPrimary = Color.White,
    primaryContainer = Color(0xFFE9E6FF),
    onPrimaryContainer = Color(0xFF211367),
    secondary = Color(0xFF5D5B72),
    onSecondary = Color.White,
    secondaryContainer = Color(0xFFE3E0F9),
    onSecondaryContainer = Color(0xFF1A182B),
    tertiary = Color(0xFF7B5268),
    onTertiary = Color.White,
    tertiaryContainer = Color(0xFFFFD8EB),
    onTertiaryContainer = Color(0xFF301123),
    error = Color(0xFFBA1A1A),
    onError = Color.White,
    errorContainer = Color(0xFFFFDAD6),
    onErrorContainer = Color(0xFF410002),
    background = Color(0xFFFCF8FF),
    onBackground = Color(0xFF1C1B20),
    surface = Color(0xFFFCF8FF),
    onSurface = Color(0xFF1C1B20),
    surfaceVariant = Color(0xFFE6E0EC),
    onSurfaceVariant = Color(0xFF48454F),
    outline = Color(0xFF797580),
    outlineVariant = Color(0xFFCAC4D0),
)

private val DarkColorScheme = darkColorScheme(
    primary = ChorusAccentDark,
    onPrimary = Color(0xFF251278),
    primaryContainer = Color(0xFF4838B8),
    onPrimaryContainer = Color(0xFFEAE6FF),
    secondary = Color(0xFFC7C4DD),
    onSecondary = Color(0xFF2F2D42),
    secondaryContainer = Color(0xFF464459),
    onSecondaryContainer = Color(0xFFE3E0F9),
    tertiary = Color(0xFFEBB8D2),
    onTertiary = Color(0xFF482539),
    tertiaryContainer = Color(0xFF613B50),
    onTertiaryContainer = Color(0xFFFFD8EB),
    error = Color(0xFFFFB4AB),
    onError = Color(0xFF690005),
    errorContainer = Color(0xFF93000A),
    onErrorContainer = Color(0xFFFFDAD6),
    background = Color(0xFF131318),
    onBackground = Color(0xFFE5E1E9),
    surface = Color(0xFF131318),
    onSurface = Color(0xFFE5E1E9),
    surfaceVariant = Color(0xFF48454F),
    onSurfaceVariant = Color(0xFFCAC4D0),
    outline = Color(0xFF938F9A),
    outlineVariant = Color(0xFF48454F),
)

@Immutable
data class ChorusSemanticColors(
    val waitingContainer: Color,
    val onWaitingContainer: Color,
    val runningDot: Color,
    val idleDot: Color,
    val connectedDot: Color,
    val diffAddedBg: Color,
    val diffAddedText: Color,
    val diffRemovedBg: Color,
    val diffRemovedText: Color,
    val diffHunkBg: Color,
    val diffHunkText: Color,
    val codeBlockBg: Color,
    val inlineCodeBg: Color,
)

private val LightSemanticColors = ChorusSemanticColors(
    waitingContainer = Color(0xFFFFECC9),
    onWaitingContainer = Color(0xFF5D3A00),
    runningDot = ChorusAccent,
    idleDot = Color(0xFF797580),
    connectedDot = Color(0xFF1B873F),
    diffAddedBg = Color(0xFFE6F6EA),
    diffAddedText = Color(0xFF116329),
    diffRemovedBg = Color(0xFFFFECEB),
    diffRemovedText = Color(0xFF9E1C23),
    diffHunkBg = Color(0xFFEEEBFA),
    diffHunkText = Color(0xFF4838B8),
    codeBlockBg = Color(0xFFF2EFF8),
    inlineCodeBg = Color(0xFFE9E5F4),
)

private val DarkSemanticColors = ChorusSemanticColors(
    waitingContainer = Color(0xFF543800),
    onWaitingContainer = Color(0xFFFFDDB0),
    runningDot = ChorusAccentDark,
    idleDot = Color(0xFF938F9A),
    connectedDot = Color(0xFF57D17E),
    diffAddedBg = Color(0xFF14351E),
    diffAddedText = Color(0xFF8BE5A5),
    diffRemovedBg = Color(0xFF3E171B),
    diffRemovedText = Color(0xFFFFA1A7),
    diffHunkBg = Color(0xFF28224A),
    diffHunkText = Color(0xFFC5BCFF),
    codeBlockBg = Color(0xFF1E1D26),
    inlineCodeBg = Color(0xFF2B2936),
)

val LocalChorusColors = staticCompositionLocalOf { LightSemanticColors }

@Composable
fun ChorusTheme(
    darkTheme: Boolean = isSystemInDarkTheme(),
    content: @Composable () -> Unit,
) {
    val colorScheme = if (darkTheme) DarkColorScheme else LightColorScheme
    val semanticColors = if (darkTheme) DarkSemanticColors else LightSemanticColors

    CompositionLocalProvider(LocalChorusColors provides semanticColors) {
        MaterialTheme(
            colorScheme = colorScheme,
            content = content,
        )
    }
}
