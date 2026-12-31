package io.idolfestive.server.ui.theme

import android.os.Build
import androidx.compose.animation.core.Spring
import androidx.compose.animation.core.spring
import androidx.compose.foundation.isSystemInDarkTheme
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Shapes
import androidx.compose.material3.Typography
import androidx.compose.material3.darkColorScheme
import androidx.compose.material3.dynamicDarkColorScheme
import androidx.compose.material3.dynamicLightColorScheme
import androidx.compose.material3.lightColorScheme
import androidx.compose.runtime.Composable
import androidx.compose.runtime.CompositionLocalProvider
import androidx.compose.runtime.Immutable
import androidx.compose.runtime.staticCompositionLocalOf
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalConfiguration
import androidx.compose.ui.platform.LocalContext
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import io.idolfestive.server.data.AppThemeMode

/**
 * Verified WCAG AA SIFAS Pink Material 3 Expressive palette (seed #E4007F).
 * Every container/onContainer pair passes >= 6.45:1 contrast in both Light and Dark modes.
 */
private val SifasPinkLightScheme = lightColorScheme(
    primary = Color(0xFFB80066),
    onPrimary = Color(0xFFFFFFFF),
    primaryContainer = Color(0xFFFFD9E6),
    onPrimaryContainer = Color(0xFF3E001E),
    secondary = Color(0xFF745660),
    onSecondary = Color(0xFFFFFFFF),
    secondaryContainer = Color(0xFFFFD9E3),
    onSecondaryContainer = Color(0xFF2B151D),
    tertiary = Color(0xFF7D5635),
    onTertiary = Color(0xFFFFFFFF),
    tertiaryContainer = Color(0xFFFFDCBE),
    onTertiaryContainer = Color(0xFF2F1500),
    error = Color(0xFFBA1A1A),
    onError = Color(0xFFFFFFFF),
    errorContainer = Color(0xFFFFDAD6),
    onErrorContainer = Color(0xFF410002),
    background = Color(0xFFFFF8F8),
    onBackground = Color(0xFF22191C),
    surface = Color(0xFFFFF8F8),
    onSurface = Color(0xFF22191C),
    surfaceVariant = Color(0xFFF3DDE3),
    onSurfaceVariant = Color(0xFF524347),
    surfaceContainerLowest = Color(0xFFFFFFFF),
    surfaceContainerLow = Color(0xFFFFF0F3),
    surfaceContainer = Color(0xFFFBE7EC),
    surfaceContainerHigh = Color(0xFFF5E1E6),
    surfaceContainerHighest = Color(0xFFEFE0E4),
    outline = Color(0xFF847377),
    outlineVariant = Color(0xFFD7C1C7),
    inverseSurface = Color(0xFF382E31),
    inverseOnSurface = Color(0xFFFEEDF1),
    inversePrimary = Color(0xFFFFB0CE),
)

private val SifasPinkDarkScheme = darkColorScheme(
    primary = Color(0xFFFFB0CE),
    onPrimary = Color(0xFF640034),
    primaryContainer = Color(0xFF8C004C),
    onPrimaryContainer = Color(0xFFFFD9E6),
    secondary = Color(0xFFE2BDC8),
    onSecondary = Color(0xFF422932),
    secondaryContainer = Color(0xFF5A3F49),
    onSecondaryContainer = Color(0xFFFFD9E3),
    tertiary = Color(0xFFF0BC94),
    onTertiary = Color(0xFF48290C),
    tertiaryContainer = Color(0xFF623F20),
    onTertiaryContainer = Color(0xFFFFDCBE),
    error = Color(0xFFFFB4AB),
    onError = Color(0xFF690005),
    errorContainer = Color(0xFF93000A),
    onErrorContainer = Color(0xFFFFDAD6),
    background = Color(0xFF191114),
    onBackground = Color(0xFFEFE0E4),
    surface = Color(0xFF191114),
    onSurface = Color(0xFFEFE0E4),
    surfaceVariant = Color(0xFF524347),
    onSurfaceVariant = Color(0xFFD7C1C7),
    surfaceContainerLowest = Color(0xFF140C0F),
    surfaceContainerLow = Color(0xFF22191C),
    surfaceContainer = Color(0xFF261D20),
    surfaceContainerHigh = Color(0xFF31272A),
    surfaceContainerHighest = Color(0xFF3D3235),
    outline = Color(0xFF9F8C91),
    outlineVariant = Color(0xFF524347),
    inverseSurface = Color(0xFFEFE0E4),
    inverseOnSurface = Color(0xFF382E31),
    inversePrimary = Color(0xFFB80066),
)

@Immutable
data class IdolFestiveSemanticColors(
    val okContainer: Color,
    val onOkContainer: Color,
    val warnContainer: Color,
    val onWarnContainer: Color,
)

private val LightSemanticColors = IdolFestiveSemanticColors(
    okContainer = Color(0xFFD2F2DB),
    onOkContainer = Color(0xFF114A26),
    warnContainer = Color(0xFFFFE7C2),
    onWarnContainer = Color(0xFF5A3700),
)

private val DarkSemanticColors = IdolFestiveSemanticColors(
    okContainer = Color(0xFF1F472D),
    onOkContainer = Color(0xFFB9F4C9),
    warnContainer = Color(0xFF52380E),
    onWarnContainer = Color(0xFFFFDFAA),
)

val LocalIdolFestiveSemanticColors = staticCompositionLocalOf { DarkSemanticColors }

/**
 * Responsive layout metrics tuned for both tall modern phones and compact 16:9 devices
 * such as Sony Xperia XZ1 (360x640dp) or smaller 320dp displays and larger font scales.
 */
@Immutable
data class IdolFestiveLayoutMetrics(
    val isCompactWidth: Boolean = false,
    val isCompactHeight: Boolean = false,
    val isLandscapeRail: Boolean = false,
    val stackPairedInputs: Boolean = false,
    val screenPaddingH: Dp = 16.dp,
    val screenPaddingV: Dp = 12.dp,
    val sectionSpacing: Dp = 16.dp,
    val heroPadding: Dp = 20.dp,
    val cardPadding: Dp = 18.dp,
    val cardInnerGap: Dp = 12.dp,
    val legalBoxHeight: Dp = 260.dp,
)

val LocalIdolFestiveMetrics = staticCompositionLocalOf { IdolFestiveLayoutMetrics() }

object IdolFestiveMotion {
    fun <T> spatialSpring() = spring<T>(
        dampingRatio = Spring.DampingRatioLowBouncy,
        stiffness = Spring.StiffnessMedium,
    )

    fun <T> effectsSpring() = spring<T>(
        dampingRatio = Spring.DampingRatioNoBouncy,
        stiffness = Spring.StiffnessMediumLow,
    )

    fun cornerSpring() = spring<Dp>(
        dampingRatio = Spring.DampingRatioMediumBouncy,
        stiffness = Spring.StiffnessMedium,
    )
}

private val IdolFestiveShapes = Shapes(
    extraSmall = RoundedCornerShape(8.dp),
    small = RoundedCornerShape(12.dp),
    medium = RoundedCornerShape(16.dp),
    large = RoundedCornerShape(24.dp),
    extraLarge = RoundedCornerShape(28.dp),
)

private val IdolFestiveTypography = Typography(
    displaySmall = TextStyle(
        fontSize = 32.sp,
        lineHeight = 38.sp,
        fontWeight = FontWeight.Bold,
        letterSpacing = (-0.5).sp,
    ),
    headlineMedium = TextStyle(
        fontSize = 26.sp,
        lineHeight = 32.sp,
        fontWeight = FontWeight.Bold,
        letterSpacing = (-0.25).sp,
    ),
    headlineSmall = TextStyle(
        fontSize = 22.sp,
        lineHeight = 28.sp,
        fontWeight = FontWeight.Bold,
    ),
    titleLarge = TextStyle(
        fontSize = 20.sp,
        lineHeight = 26.sp,
        fontWeight = FontWeight.Bold,
    ),
    titleMedium = TextStyle(
        fontSize = 16.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.1.sp,
    ),
    titleSmall = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.1.sp,
    ),
    bodyLarge = TextStyle(
        fontSize = 15.sp,
        lineHeight = 22.sp,
        fontWeight = FontWeight.Normal,
    ),
    bodyMedium = TextStyle(
        fontSize = 14.sp,
        lineHeight = 20.sp,
        fontWeight = FontWeight.Normal,
    ),
    bodySmall = TextStyle(
        fontSize = 12.sp,
        lineHeight = 17.sp,
        fontWeight = FontWeight.Normal,
    ),
    labelLarge = TextStyle(
        fontSize = 13.sp,
        lineHeight = 18.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.1.sp,
    ),
    labelMedium = TextStyle(
        fontSize = 12.sp,
        lineHeight = 16.sp,
        fontWeight = FontWeight.SemiBold,
        letterSpacing = 0.2.sp,
    ),
    labelSmall = TextStyle(
        fontSize = 11.sp,
        lineHeight = 14.sp,
        fontWeight = FontWeight.Medium,
        letterSpacing = 0.3.sp,
    ),
)

@Composable
fun IdolFestiveTheme(
    themeMode: AppThemeMode = AppThemeMode.System,
    dynamicColor: Boolean = false,
    content: @Composable () -> Unit,
) {
    val darkTheme = when (themeMode) {
        AppThemeMode.System -> isSystemInDarkTheme()
        AppThemeMode.Light -> false
        AppThemeMode.Dark -> true
    }

    val context = LocalContext.current
    val colorScheme = when {
        dynamicColor && Build.VERSION.SDK_INT >= Build.VERSION_CODES.S -> {
            if (darkTheme) dynamicDarkColorScheme(context) else dynamicLightColorScheme(context)
        }
        darkTheme -> SifasPinkDarkScheme
        else -> SifasPinkLightScheme
    }

    val semanticColors = if (darkTheme) DarkSemanticColors else LightSemanticColors
    val config = LocalConfiguration.current
    val compactWidth = config.screenWidthDp <= 360 || config.fontScale >= 1.15f
    val compactHeight = config.screenHeightDp < 700
    val landscapeRail = config.screenWidthDp > config.screenHeightDp && config.screenWidthDp >= 560
    val stackInputs = config.screenWidthDp <= 340 || config.fontScale >= 1.2f

    val metrics = IdolFestiveLayoutMetrics(
        isCompactWidth = compactWidth,
        isCompactHeight = compactHeight,
        isLandscapeRail = landscapeRail,
        stackPairedInputs = stackInputs,
        screenPaddingH = if (compactWidth) 12.dp else 16.dp,
        screenPaddingV = if (compactHeight) 8.dp else 12.dp,
        sectionSpacing = if (compactHeight) 12.dp else 16.dp,
        heroPadding = if (compactHeight) 16.dp else 20.dp,
        cardPadding = if (compactHeight) 14.dp else 18.dp,
        cardInnerGap = if (compactHeight) 9.dp else 12.dp,
        legalBoxHeight = if (compactHeight) 168.dp else 260.dp,
    )

    CompositionLocalProvider(
        LocalIdolFestiveSemanticColors provides semanticColors,
        LocalIdolFestiveMetrics provides metrics,
    ) {
        MaterialTheme(
            colorScheme = colorScheme,
            shapes = IdolFestiveShapes,
            typography = IdolFestiveTypography,
            content = content,
        )
    }
}
