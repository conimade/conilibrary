package com.vplib.ui.appearance

import android.content.Context
import android.content.Intent
import androidx.compose.foundation.Canvas
import androidx.compose.foundation.background
import androidx.compose.foundation.border
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.verticalScroll
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Slider
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.geometry.Offset
import androidx.compose.ui.geometry.Size
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.unit.IntOffset
import androidx.compose.ui.unit.IntSize
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.Dp
import androidx.compose.ui.unit.dp
import androidx.compose.ui.unit.sp
import com.vplib.reader.ReaderAppearanceBridge
import com.vplib.ui.reader.paperTextureBitmap
import java.util.Locale
import kotlin.math.abs
import kotlin.math.cos
import kotlin.math.max
import kotlin.math.min
import kotlin.math.pow
import kotlin.math.roundToInt
import kotlin.math.sin
import org.json.JSONArray
import org.json.JSONObject
import uniffi.vplib.AppearanceContrastReportDto
import uniffi.vplib.ReaderAppearanceDto

/** Segmented tabs of the appearance sheet. */
enum class AppearanceTab(val label: String) {
    PaperColor("纸张颜色"),
    TextColor("文字颜色"),
    PaperTexture("纸张纹路"),
}

private data class ColorPreset(val id: String, val label: String, val hex: String)
private data class QuickPreset(
    val id: String,
    val label: String,
    val paperPreset: String,
    val paperHex: String,
    val textPreset: String,
    val textHex: String,
    val textureId: String,
    val intensity: Double,
    val scale: Double,
)
private data class TextureOption(val id: String, val label: String)

private val PAPER_PRESETS = listOf(
    ColorPreset("white", "纯白", "#FFFFFF"),
    ColorPreset("ivory", "象牙白", "#FBF9F5"),
    ColorPreset("parchment", "羊皮黄", "#F3E9D2"),
    ColorPreset("bean_green", "豆沙绿", "#E4EFE7"),
    ColorPreset("warm_brown", "暖茶棕", "#E6D7C3"),
    ColorPreset("cool_gray", "冷灰雾", "#EAECEF"),
    ColorPreset("charcoal", "深炭灰", "#1E2022"),
    ColorPreset("oled_black", "OLED 纯黑", "#000000"),
)

private val TEXT_PRESETS = listOf(
    ColorPreset("ink_black", "浓墨黑", "#181818"),
    ColorPreset("soft_charcoal", "柔炭黑", "#2C2C2C"),
    ColorPreset("ancient_brown", "古籍褐", "#3B2E22"),
    ColorPreset("pine_ash", "松烟灰", "#4A4F55"),
    ColorPreset("moonlight_silver", "月光银", "#C8CCD0"),
    ColorPreset("warm_cream", "暖米白", "#E5DEC9"),
    ColorPreset("amber", "护眼琥珀", "#D4A359"),
)

private val QUICK_PRESETS = listOf(
    QuickPreset("default_ivory", "默认象牙", "ivory", "#FBF9F5", "ink_black", "#181818", "cotton", 0.35, 1.0),
    QuickPreset("ancient_parchment", "古籍羊皮", "parchment", "#F3E9D2", "ancient_brown", "#3B2E22", "xuan", 0.45, 1.0),
    QuickPreset("eye_care_green", "护眼豆绿", "bean_green", "#E4EFE7", "soft_charcoal", "#2C2C2C", "cotton", 0.30, 1.0),
    QuickPreset("night_ink", "夜间墨黑", "charcoal", "#1E2022", "moonlight_silver", "#C8CCD0", "cotton", 0.25, 1.0),
)

private val TEXTURES = buildList {
    add(TextureOption("none", "无纹路"))
    add(TextureOption("cotton", "细棉纸"))
    add(TextureOption("xuan", "宣纸"))
    add(TextureOption("laid", "复古罗纹"))
    add(TextureOption("linen", "亚麻布纹"))
    add(TextureOption("kraft", "粗牛皮"))
    for (n in 1..4) add(TextureOption("canvas_%02d".format(n), "帆布纸 %02d".format(n)))
    for (n in 1..7) add(TextureOption("watercolor_%02d".format(n), "冷压水彩纸 %02d".format(n)))
    for (n in 1..6) add(TextureOption("kraft_%02d".format(n), "牛皮纸 %02d".format(n)))
    for (n in 1..3) add(TextureOption("laid_%02d".format(n), "罗纹纸 %02d".format(n)))
    for (n in 1..3) add(TextureOption("mulberry_%02d".format(n), "桑皮纸 %02d".format(n)))
    for (n in 1..3) add(TextureOption("newsprint_%02d".format(n), "新闻纸 %02d".format(n)))
}

/**
 * V2.2 Android appearance drawer: a bottom half-height sheet that keeps at
 * least 55% of the screen for the live reading preview above it.
 *
 * The sheet has a quick preset capsule bar, three tabs (paper color / text
 * color / paper texture), preset swatches, a custom HSV + HEX dialog with a
 * 4-slot recent history, a 2×3 texture preview grid and intensity/scale
 * sliders. Changes are emitted through [onConfigChange] for persistence.
 */
@Composable
fun AppearanceBottomSheet(
    config: ReaderAppearanceDto,
    onConfigChange: (ReaderAppearanceDto) -> Unit,
    onDismissRequest: () -> Unit,
    modifier: Modifier = Modifier,
    previewContent: @Composable () -> Unit = {},
) {
    var tab by remember { mutableStateOf(AppearanceTab.PaperColor) }
    var customPickerOpen by remember { mutableStateOf(false) }
    var customHex by remember { mutableStateOf("") }
    var customH by remember { mutableStateOf(40f) }
    var customS by remember { mutableStateOf(0.1f) }
    var customV by remember { mutableStateOf(0.98f) }

    val paper = parseHex(config.paperColorHex) ?: Color(0xFFFBF9F5)
    val textColor = parseHex(config.textColorHex) ?: Color(0xFF181818)

    Column(modifier.fillMaxSize().background(Color(0xFFF3E7D3))) {
        // Compact live preview: the appearance controls below need the
        // remaining ~74% of the panel so all presets/textures/sliders fit.
        Box(
            modifier = Modifier.fillMaxWidth().weight(0.26f).testTag("appearance_preview"),
            contentAlignment = Alignment.Center,
        ) {
            previewContent()
        }
        Surface(
            modifier = Modifier.fillMaxWidth().weight(0.74f).testTag("appearance_controls"),
            color = Color(0xFFFBF3E4),
            shape = RoundedCornerShape(topStart = 18.dp, topEnd = 18.dp),
        ) {
            Column(modifier = Modifier.fillMaxSize().padding(horizontal = 14.dp, vertical = 8.dp)) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Text(
                        text = "外观设置（Aa）",
                        color = Color(0xFF2B2118),
                        fontWeight = FontWeight.SemiBold,
                        fontSize = 16.sp,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(onClick = onDismissRequest) {
                        Text("完成", color = Color(0xFF7A5230))
                    }
                }
                // Quick combination capsules.
                Row(
                    modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    QUICK_PRESETS.forEach { preset ->
                        val selected = config.paperColorPreset == preset.paperPreset &&
                            config.textColorPreset == preset.textPreset &&
                            config.paperTextureId == preset.textureId
                        PillButton(
                            label = preset.label,
                            selected = selected,
                            onClick = {
                                onConfigChange(
                                    config.copy(
                                        paperColorPreset = preset.paperPreset,
                                        paperColorHex = preset.paperHex,
                                        textColorPreset = preset.textPreset,
                                        textColorHex = preset.textHex,
                                        paperTextureId = preset.textureId,
                                        textureIntensity = preset.intensity,
                                        textureScale = preset.scale,
                                    ),
                                )
                            },
                        )
                    }
                }
                Spacer(Modifier.height(6.dp))
                // Three-segment tab control (fixed sheet height, no jumping).
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                ) {
                    AppearanceTab.values().forEach { item ->
                        PillButton(
                            label = item.label,
                            selected = tab == item,
                            modifier = Modifier.weight(1f),
                            onClick = { tab = item },
                        )
                    }
                }
                Spacer(Modifier.height(6.dp))
                Column(
                    modifier = Modifier.fillMaxSize().verticalScroll(rememberScrollState()),
                    verticalArrangement = Arrangement.spacedBy(4.dp),
                ) {
                    when (tab) {
                        AppearanceTab.PaperColor -> {
                            SwatchRow(
                                presets = PAPER_PRESETS,
                                selectedHex = config.paperColorHex,
                                onPick = { hex ->
                                    onConfigChange(
                                        config.copy(
                                            paperColorHex = hex.uppercase(Locale.US),
                                            paperColorPreset = PAPER_PRESETS.firstOrNull {
                                                it.hex.equals(hex, ignoreCase = true)
                                            }?.id,
                                        ),
                                    )
                                },
                            )
                            CustomColorRow(
                                history = config.customPaperHistory,
                                selectedHex = config.paperColorHex,
                                onOpenPicker = {
                                    val hsv = rgbToHsv(parseHex(config.paperColorHex) ?: paper)
                                    customH = hsv[0]
                                    customS = hsv[1]
                                    customV = hsv[2]
                                    customHex = config.paperColorHex
                                    customPickerOpen = true
                                },
                                onPickHistory = { hex ->
                                    onConfigChange(
                                        config.copy(paperColorHex = hex, paperColorPreset = null),
                                    )
                                },
                            )
                        }
                        AppearanceTab.TextColor -> {
                            // `A` glyph preview drawn in the current text color on the paper color.
                            Row(
                                verticalAlignment = Alignment.CenterVertically,
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                            ) {
                                Box(
                                    modifier = Modifier
                                        .size(width = 44.dp, height = 34.dp)
                                        .clip(RoundedCornerShape(6.dp))
                                        .background(paper)
                                        .border(1.dp, Color(0xFF3C2818), RoundedCornerShape(6.dp)),
                                    contentAlignment = Alignment.Center,
                                ) {
                                    Text("A", color = textColor, fontSize = 20.sp)
                                }
                                Text(
                                    text = "在当前纸色上预览文字颜色",
                                    color = Color(0xFF7A5230),
                                    fontSize = 11.sp,
                                )
                            }
                            SwatchRow(
                                presets = TEXT_PRESETS,
                                selectedHex = config.textColorHex,
                                paper = paper,
                                showGlyph = true,
                                onPick = { hex ->
                                    onConfigChange(
                                        config.copy(
                                            textColorHex = hex.uppercase(Locale.US),
                                            textColorPreset = TEXT_PRESETS.firstOrNull {
                                                it.hex.equals(hex, ignoreCase = true)
                                            }?.id,
                                        ),
                                    )
                                },
                            )
                            CustomColorRow(
                                history = config.customTextHistory,
                                selectedHex = config.textColorHex,
                                onOpenPicker = {
                                    val hsv = rgbToHsv(parseHex(config.textColorHex) ?: textColor)
                                    customH = hsv[0]
                                    customS = hsv[1]
                                    customV = hsv[2]
                                    customHex = config.textColorHex
                                    customPickerOpen = true
                                },
                                onPickHistory = { hex ->
                                    onConfigChange(
                                        config.copy(textColorHex = hex, textColorPreset = null),
                                    )
                                },
                            )
                            ContrastBanner(
                                report = contrastReport(config.paperColorHex, config.textColorHex),
                                onOptimize = { optimized ->
                                    onConfigChange(
                                        config.copy(
                                            textColorHex = optimized,
                                            textColorPreset = null,
                                        ),
                                    )
                                },
                            )
                        }
                        AppearanceTab.PaperTexture -> {
                            TextureGrid(
                                selectedId = config.paperTextureId,
                                paper = paper,
                                onPick = { id ->
                                    onConfigChange(config.copy(paperTextureId = id))
                                },
                            )
                            LabeledSlider(
                                label = "纹路强度",
                                value = config.textureIntensity.toFloat().coerceIn(0f, 1f),
                                range = 0f..1f,
                                valueLabel = "${(config.textureIntensity * 100).roundToInt()}%",
                                onChange = { value ->
                                    onConfigChange(config.copy(textureIntensity = value.toDouble()))
                                },
                            )
                            LabeledSlider(
                                label = "纹路大小",
                                value = config.textureScale.toFloat().coerceIn(0.5f, 2f),
                                range = 0.5f..2f,
                                valueLabel = "${(config.textureScale * 100).roundToInt()}%",
                                onChange = { value ->
                                    onConfigChange(config.copy(textureScale = value.toDouble()))
                                },
                            )
                        }
                    }
                }
            }
        }
    }

    if (customPickerOpen) {
        val activeTab = tab
        val previewRgb = hsvToRgb(customH, customS, customV)
        val previewHex = rgbToHex(previewRgb)
        AlertDialog(
            onDismissRequest = { customPickerOpen = false },
            title = { Text(if (activeTab == AppearanceTab.PaperColor) "自定义纸张颜色" else "自定义文字颜色") },
            text = {
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    Box(
                        modifier = Modifier
                            .fillMaxWidth()
                            .height(36.dp)
                            .clip(RoundedCornerShape(6.dp))
                            .background(
                                Color(
                                    previewRgb[0] / 255f,
                                    previewRgb[1] / 255f,
                                    previewRgb[2] / 255f,
                                    1f,
                                ),
                            ),
                    )
                    Text("色相 ${customH.roundToInt()}°", fontSize = 12.sp)
                    Slider(
                        value = customH,
                        onValueChange = {
                            customH = it
                            customHex = rgbToHex(hsvToRgb(customH, customS, customV))
                        },
                        valueRange = 0f..359f,
                    )
                    Text("饱和度 ${(customS * 100).roundToInt()}%", fontSize = 12.sp)
                    Slider(
                        value = customS,
                        onValueChange = {
                            customS = it
                            customHex = rgbToHex(hsvToRgb(customH, customS, customV))
                        },
                        valueRange = 0f..1f,
                    )
                    Text("明度 ${(customV * 100).roundToInt()}%", fontSize = 12.sp)
                    Slider(
                        value = customV,
                        onValueChange = {
                            customV = it
                            customHex = rgbToHex(hsvToRgb(customH, customS, customV))
                        },
                        valueRange = 0f..1f,
                    )
                    OutlinedTextField(
                        value = customHex,
                        onValueChange = { raw ->
                            customHex = raw
                            parseHex(raw)?.let { color ->
                                val hsv = rgbToHsv(color)
                                customH = hsv[0]
                                customS = hsv[1]
                                customV = hsv[2]
                            }
                        },
                        label = { Text("HEX (#RRGGBB)") },
                        singleLine = true,
                    )
                }
            },
            confirmButton = {
                TextButton(
                    onClick = {
                        val normalized = previewHex.uppercase(Locale.US)
                        if (activeTab == AppearanceTab.PaperColor) {
                            onConfigChange(
                                config.copy(
                                    paperColorHex = normalized,
                                    paperColorPreset = null,
                                    customPaperHistory = pushHistory(
                                        config.customPaperHistory,
                                        normalized,
                                    ),
                                ),
                            )
                        } else {
                            onConfigChange(
                                config.copy(
                                    textColorHex = normalized,
                                    textColorPreset = null,
                                    customTextHistory = pushHistory(
                                        config.customTextHistory,
                                        normalized,
                                    ),
                                ),
                            )
                        }
                        customPickerOpen = false
                    },
                ) { Text("确认") }
            },
            dismissButton = {
                TextButton(onClick = { customPickerOpen = false }) { Text("取消") }
            },
        )
    }
}

@Composable
private fun PillButton(
    label: String,
    selected: Boolean,
    onClick: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val fill = if (selected) Color(0xFFEAD9BC) else Color(0xFFEFE2CC)
    Box(
        modifier = modifier
            .clip(RoundedCornerShape(50))
            .background(fill)
            .border(
                width = 1.dp,
                color = if (selected) Color(0xFF7A5230) else Color(0xFFC8B79E),
                shape = RoundedCornerShape(50),
            )
            .clickable(onClick = onClick)
            .padding(horizontal = 10.dp, vertical = 6.dp),
        contentAlignment = Alignment.Center,
    ) {
        Text(text = label, color = Color(0xFF2B2118), fontSize = 12.sp)
    }
}

@Composable
private fun SwatchRow(
    presets: List<ColorPreset>,
    selectedHex: String,
    onPick: (String) -> Unit,
    paper: Color = Color(0xFFFBF9F5),
    showGlyph: Boolean = false,
) {
    Row(
        modifier = Modifier.fillMaxWidth().horizontalScroll(rememberScrollState()),
        horizontalArrangement = Arrangement.spacedBy(8.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        presets.forEach { preset ->
            val color = parseHex(preset.hex) ?: Color.Gray
            val selected = preset.hex.equals(selectedHex, ignoreCase = true)
            Box(
                modifier = Modifier
                    .size(if (showGlyph) 32.dp else 28.dp)
                    .clip(if (showGlyph) RoundedCornerShape(6.dp) else CircleShape)
                    .background(if (showGlyph) paper else color)
                    .border(
                        width = if (selected) 2.dp else 1.dp,
                        color = if (selected) Color(0xFF7A5230) else Color(0xFF3C2818),
                        shape = if (showGlyph) RoundedCornerShape(6.dp) else CircleShape,
                    )
                    .clickable { onPick(preset.hex) },
                contentAlignment = Alignment.Center,
            ) {
                if (showGlyph) {
                    Text("A", color = color, fontSize = 16.sp)
                } else if (selected) {
                    Text("✓", color = Color(0xFF281C12), fontSize = 12.sp)
                }
            }
        }
    }
}

@Composable
private fun CustomColorRow(
    history: List<String>,
    selectedHex: String,
    onOpenPicker: () -> Unit,
    onPickHistory: (String) -> Unit,
) {
    Row(
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.spacedBy(6.dp),
    ) {
        PillButton(label = "🎨 自定义", selected = false, onClick = onOpenPicker)
        // 4-slot LRU custom color history.
        history.take(4).forEach { hex ->
            val color = parseHex(hex) ?: Color.Gray
            val selected = hex.equals(selectedHex, ignoreCase = true)
            Box(
                modifier = Modifier
                    .size(24.dp)
                    .clip(CircleShape)
                    .background(color)
                    .border(
                        width = if (selected) 2.dp else 1.dp,
                        color = if (selected) Color(0xFF7A5230) else Color(0xFF3C2818),
                        shape = CircleShape,
                    )
                    .clickable { onPickHistory(hex) },
            )
        }
    }
}

@Composable
private fun ContrastBanner(
    report: AppearanceContrastReportDto,
    onOptimize: (String) -> Unit,
) {
    if (report.ratio >= 3.0) {
        Text(
            text = "当前对比度 ${"%.2f".format(Locale.US, report.ratio)}:1",
            color = Color(0xFF7A5230),
            fontSize = 11.sp,
        )
        return
    }
    Surface(
        color = Color(0xFFFFE7C2),
        shape = RoundedCornerShape(8.dp),
        modifier = Modifier.fillMaxWidth().padding(top = 4.dp),
    ) {
        Row(
            modifier = Modifier.padding(horizontal = 10.dp, vertical = 6.dp),
            verticalAlignment = Alignment.CenterVertically,
        ) {
            Text(
                text = "当前字色与纸色对比度较低（${"%.2f".format(Locale.US, report.ratio)}:1），可能影响阅读清晰度",
                color = Color(0xFF2B2118),
                fontSize = 11.sp,
                modifier = Modifier.weight(1f),
            )
            TextButton(onClick = { onOptimize(report.suggestedTextHex) }) {
                Text("一键优化", color = Color(0xFF7A5230))
            }
        }
    }
}

@Composable
private fun TextureGrid(
    selectedId: String,
    paper: Color,
    onPick: (String) -> Unit,
) {
    Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
        TEXTURES.chunked(3).forEach { row ->
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                row.forEach { option ->
                    val selected = option.id == selectedId
                    Column(
                        modifier = Modifier
                            .weight(1f)
                            .clip(RoundedCornerShape(8.dp))
                            .background(if (selected) Color(0xFFEAD9BC) else Color(0xFFEFE2CC))
                            .border(
                                width = if (selected) 2.dp else 1.dp,
                                color = if (selected) Color(0xFF7A5230) else Color(0xFFC8B79E),
                                shape = RoundedCornerShape(8.dp),
                            )
                            .clickable { onPick(option.id) }
                            .padding(4.dp),
                        horizontalAlignment = Alignment.CenterHorizontally,
                    ) {
                        TexturePreview(textureId = option.id, paper = paper, size = 36.dp)
                        Text(
                            text = option.label,
                            color = Color(0xFF2B2118),
                            fontSize = 10.sp,
                        )
                    }
                }
                repeat(3 - row.size) {
                    Spacer(Modifier.weight(1f))
                }
            }
        }
    }
}

/** Preview of a paper texture (baked tile for procedural and sample papers). */
@Composable
private fun TexturePreview(textureId: String, paper: Color, size: Dp) {
    Canvas(
        modifier = Modifier
            .size(size)
            .clip(RoundedCornerShape(4.dp))
            .background(paper),
    ) {
        val w = this.size.width
        val h = this.size.height
        val baked = if (textureId == "none") null else paperTextureBitmap(textureId)
        if (baked != null) {
            drawImage(
                image = baked,
                srcOffset = IntOffset.Zero,
                srcSize = IntSize(baked.width, baked.height),
                dstOffset = IntOffset.Zero,
                dstSize = IntSize(w.roundToInt().coerceAtLeast(1), h.roundToInt().coerceAtLeast(1)),
            )
            return@Canvas
        }
        val ink = Color(0f, 0f, 0f, 0.12f)
        when (textureId) {
            "none" -> Unit
            "cotton" -> {
                for (i in 0 until 36) {
                    val x = ((i * 37) % 100) / 100f * w
                    val y = ((i * 53) % 100) / 100f * h
                    drawCircle(ink, radius = 0.8f, center = Offset(x, y))
                }
            }
            "xuan" -> {
                for (i in 0 until 14) {
                    val y = (i + 0.5f) / 14f * h
                    val bend = sin(i * 1.7f) * h * 0.05f
                    drawLine(
                        ink,
                        start = Offset(0f, y),
                        end = Offset(w, y + bend),
                        strokeWidth = 1.0f,
                    )
                }
            }
            "laid" -> {
                for (i in 0 until 16) {
                    val y = (i + 0.5f) / 16f * h
                    drawLine(ink, Offset(0f, y), Offset(w, y), strokeWidth = 0.8f)
                }
                val x = w * 0.5f
                drawLine(ink, Offset(x, 0f), Offset(x, h), strokeWidth = 1.2f)
            }
            "linen" -> {
                for (i in 0 until 6) {
                    val p = (i + 0.5f) / 6f
                    drawLine(ink, Offset(p * w, 0f), Offset(p * w, h), strokeWidth = 0.8f)
                    drawLine(ink, Offset(0f, p * h), Offset(w, p * h), strokeWidth = 0.8f)
                }
            }
            "kraft" -> {
                for (i in 0 until 48) {
                    val x = ((i * 29) % 100) / 100f * w
                    val y = ((i * 71) % 100) / 100f * h
                    val r = 1.2f + (i % 3)
                    drawCircle(Color(0f, 0f, 0f, 0.18f), radius = r, center = Offset(x, y))
                }
            }
        }
    }
}

@Composable
private fun LabeledSlider(
    label: String,
    value: Float,
    range: ClosedFloatingPointRange<Float>,
    valueLabel: String,
    onChange: (Float) -> Unit,
) {
    Row(verticalAlignment = Alignment.CenterVertically) {
        Text(text = label, color = Color(0xFF2B2118), fontSize = 12.sp)
        Slider(
            value = value,
            onValueChange = onChange,
            valueRange = range,
            modifier = Modifier.weight(1f).padding(horizontal = 8.dp),
        )
        Text(text = valueLabel, color = Color(0xFF7A5230), fontSize = 11.sp)
    }
}

// ---------------------------------------------------------------------------
// Color math (mirrors vplib-common color_math; keeps the sheet UI-reactive)
// ---------------------------------------------------------------------------

internal fun parseHex(hex: String): Color? {
    val body = hex.trim().removePrefix("#")
    if (body.length != 6 || body.any { it.digitToIntOrNull(16) == null }) return null
    val r = body.substring(0, 2).toInt(16)
    val g = body.substring(2, 4).toInt(16)
    val b = body.substring(4, 6).toInt(16)
    return Color(r / 255f, g / 255f, b / 255f, 1f)
}

internal fun rgbToHex(rgb: IntArray): String =
    "#%02X%02X%02X".format(Locale.US, rgb[0].coerceIn(0, 255), rgb[1].coerceIn(0, 255), rgb[2].coerceIn(0, 255))

internal fun hsvToRgb(h: Float, s: Float, v: Float): IntArray {
    val hh = ((h % 360f) + 360f) % 360f / 60f
    val ss = s.coerceIn(0f, 1f)
    val vv = v.coerceIn(0f, 1f)
    val c = vv * ss
    val x = c * (1f - abs((hh % 2f) - 1f))
    val m = vv - c
    val (r, g, b) = when (hh.toInt()) {
        0 -> Triple(c, x, 0f)
        1 -> Triple(x, c, 0f)
        2 -> Triple(0f, c, x)
        3 -> Triple(0f, x, c)
        4 -> Triple(x, 0f, c)
        else -> Triple(c, 0f, x)
    }
    return intArrayOf(
        ((r + m) * 255f).roundToInt().coerceIn(0, 255),
        ((g + m) * 255f).roundToInt().coerceIn(0, 255),
        ((b + m) * 255f).roundToInt().coerceIn(0, 255),
    )
}

internal fun rgbToHsv(color: Color): FloatArray {
    val r = color.red
    val g = color.green
    val b = color.blue
    val maxC = max(r, max(g, b))
    val minC = min(r, min(g, b))
    val delta = maxC - minC
    val h = when {
        delta <= 1e-6f -> 0f
        maxC == r -> (((g - b) / delta) % 6f + 6f) % 6f * 60f
        maxC == g -> ((b - r) / delta + 2f) * 60f
        else -> ((r - g) / delta + 4f) * 60f
    }
    val s = if (maxC <= 1e-6f) 0f else delta / maxC
    return floatArrayOf(h, s, maxC)
}

private fun srgbToLinear(channel: Int): Double {
    val s = channel / 255.0
    return if (s <= 0.04045) s / 12.92 else ((s + 0.055) / 1.055).pow(2.4)
}

private fun linearToSrgb(channel: Double): Int {
    val clamped = channel.coerceIn(0.0, 1.0)
    val s = if (clamped <= 0.0031308) clamped * 12.92 else 1.055 * clamped.pow(1.0 / 2.4) - 0.055
    return (s * 255.0).roundToInt().coerceIn(0, 255)
}

private fun hexToRgbInts(hex: String): IntArray {
    val body = hex.trim().removePrefix("#")
    return if (body.length == 6) {
        intArrayOf(body.substring(0, 2).toInt(16), body.substring(2, 4).toInt(16), body.substring(4, 6).toInt(16))
    } else {
        intArrayOf(251, 249, 245)
    }
}

internal fun relativeLuminance(hex: String): Double {
    val rgb = hexToRgbInts(hex)
    return 0.2126 * srgbToLinear(rgb[0]) + 0.7152 * srgbToLinear(rgb[1]) + 0.0722 * srgbToLinear(rgb[2])
}

internal fun contrastRatio(paperHex: String, textHex: String): Double {
    val a = relativeLuminance(paperHex)
    val b = relativeLuminance(textHex)
    return (max(a, b) + 0.05) / (min(a, b) + 0.05)
}

/** Binary-search lightness in linear RGB keeping hue, targeting WCAG AA (4.5). */
internal fun suggestReadableTextHex(paperHex: String, textHex: String): String {
    if (contrastRatio(paperHex, textHex) >= 4.5) return textHex.uppercase(Locale.US)
    val paperLum = relativeLuminance(paperHex)
    val textRgb = hexToRgbInts(textHex)
    val lin = textRgb.map { srgbToLinear(it) }
    // Convert linear RGB to HSL.
    val maxC = lin.max()
    val minC = lin.min()
    val l0 = (maxC + minC) / 2.0
    val delta = maxC - minC
    var h = 0.0
    var s = 0.0
    if (delta > 1e-6) {
        s = if (l0 > 0.5) delta / (2.0 - maxC - minC) else delta / (maxC + minC)
        val r = lin[0]; val g = lin[1]; val b = lin[2]
        h = when (maxC) {
            r -> (((g - b) / delta) % 6.0 + 6.0) % 6.0
            g -> (b - r) / delta + 2.0
            else -> (r - g) / delta + 4.0
        } * 60.0
    }
    fun hslToLinear(hh: Double, ss: Double, ll: Double): DoubleArray {
        val hh6 = ((hh % 360.0) + 360.0) % 360.0 / 60.0
        val ssC = ss.coerceIn(0.0, 1.0)
        val llC = ll.coerceIn(0.0, 1.0)
        if (ssC <= 1e-6) return doubleArrayOf(llC, llC, llC)
        val c = (1.0 - abs(2.0 * llC - 1.0)) * ssC
        val x = c * (1.0 - abs(hh6 % 2.0 - 1.0))
        val m = llC - c / 2.0
        val (r, g, b) = when (hh6.toInt()) {
            0 -> Triple(c, x, 0.0)
            1 -> Triple(x, c, 0.0)
            2 -> Triple(0.0, c, x)
            3 -> Triple(0.0, x, c)
            4 -> Triple(x, 0.0, c)
            else -> Triple(c, 0.0, x)
        }
        return doubleArrayOf(r + m, g + m, b + m)
    }
    fun ratioAt(ll: Double): Double {
        val rgb = hslToLinear(h, s, ll)
        val lum = 0.2126 * rgb[0] + 0.7152 * rgb[1] + 0.0722 * rgb[2]
        return (max(paperLum, lum) + 0.05) / (min(paperLum, lum) + 0.05)
    }
    val goDark = paperLum > 0.18
    var low = if (goDark) 0.0 else l0
    var high = if (goDark) l0 else 1.0
    var best = if (goDark) 0.0 else 1.0
    repeat(16) {
        val mid = (low + high) / 2.0
        if (ratioAt(mid) >= 4.5) {
            best = mid
            if (goDark) low = mid else high = mid
        } else if (goDark) {
            high = mid
        } else {
            low = mid
        }
    }
    return rgbToHex(hslToLinear(h, s, best).map { linearToSrgb(it) }.toIntArray())
}

internal fun contrastReport(paperHex: String, textHex: String): AppearanceContrastReportDto {
    val ratio = contrastRatio(paperHex, textHex)
    return AppearanceContrastReportDto(
        paperHex = paperHex,
        textHex = textHex,
        ratio = ratio,
        isLowContrast = ratio < 3.0,
        meetsAa = ratio >= 4.5,
        suggestedTextHex = suggestReadableTextHex(paperHex, textHex),
    )
}

internal fun pushHistory(history: List<String>, hex: String): List<String> {
    val normalized = hex.uppercase(Locale.US)
    return (listOf(normalized) + history.filter { !it.equals(normalized, ignoreCase = true) }).take(4)
}

// ---------------------------------------------------------------------------
// Persistence + ConiLibrary launch argument glue
// ---------------------------------------------------------------------------

/**
 * Persists the appearance config. When a [ReaderAppearanceBridge] backed by
 * the Rust FFI runtime is available, SQLite (`reader_preferences`) is the
 * single source of truth and SharedPreferences is never dual-written; the
 * SharedPreferences JSON path remains only as an offline fallback when the
 * native runtime could not be loaded.
 */
class AppearanceStore(context: Context, private val bridge: ReaderAppearanceBridge? = null) {
    private val prefs = context.applicationContext
        .getSharedPreferences(PREFS_NAME, Context.MODE_PRIVATE)

    fun load(): ReaderAppearanceDto {
        bridge?.let { b -> runCatching { b.current() }.getOrNull() }?.let { return it }
        return loadFromPrefs()
    }

    fun save(config: ReaderAppearanceDto): ReaderAppearanceDto {
        bridge?.let { b -> runCatching { b.update(config) }.getOrNull() }?.let { return it }
        prefs.edit().putString(KEY_CONFIG, encode(config)).commit()
        return config
    }

    fun applyRemote(remote: ReaderAppearanceDto): ReaderAppearanceDto {
        bridge?.let { b -> runCatching { b.applyRemote(remote) }.getOrNull() }?.let { return it }
        prefs.edit().putString(KEY_CONFIG, encode(remote)).commit()
        return remote
    }

    private fun loadFromPrefs(): ReaderAppearanceDto {
        val raw = prefs.getString(KEY_CONFIG, null)
        if (raw != null) {
            runCatching { decode(JSONObject(raw)) }.getOrNull()?.let { return it }
        }
        val current = ReaderAppearanceBridge.default()
        prefs.edit().putString(KEY_CONFIG, encode(current)).commit()
        return current
    }

    companion object {
        const val PREFS_NAME = "conireader_appearance"
        private const val KEY_CONFIG = "reader_appearance_v1"
        /** ConiLibrary -> ConiReader launch extra carrying the appearance JSON. */
        const val EXTRA_APPEARANCE_JSON = "com.conimade.conireader.extra.APPEARANCE_JSON"

        fun putLaunchExtra(intent: Intent, config: ReaderAppearanceDto) {
            intent.putExtra(EXTRA_APPEARANCE_JSON, encode(config))
        }

        fun readLaunchExtra(intent: Intent?): ReaderAppearanceDto? {
            val raw = intent?.getStringExtra(EXTRA_APPEARANCE_JSON) ?: return null
            return runCatching { decode(JSONObject(raw)) }.getOrNull()
        }

        internal fun encode(config: ReaderAppearanceDto): String = JSONObject().apply {
            put("paperColorPreset", config.paperColorPreset ?: JSONObject.NULL)
            put("paperColorHex", config.paperColorHex)
            put(
                "customPaperHistory",
                JSONArray().apply { config.customPaperHistory.forEach { put(it) } },
            )
            put("textColorPreset", config.textColorPreset ?: JSONObject.NULL)
            put("textColorHex", config.textColorHex)
            put(
                "customTextHistory",
                JSONArray().apply { config.customTextHistory.forEach { put(it) } },
            )
            put("paperTextureId", config.paperTextureId)
            put("textureIntensity", config.textureIntensity)
            put("textureScale", config.textureScale)
            put("updatedAtMs", config.updatedAtMs)
        }.toString()

        internal fun decode(obj: JSONObject): ReaderAppearanceDto {
            fun strings(key: String): List<String> {
                val array = obj.optJSONArray(key) ?: return emptyList()
                return (0 until array.length()).mapNotNull { array.optString(it).takeIf { s -> s.isNotEmpty() } }
            }
            return ReaderAppearanceDto(
                paperColorPreset = obj.optStringOrNull("paperColorPreset"),
                paperColorHex = obj.optString("paperColorHex", "#FBF9F5"),
                customPaperHistory = strings("customPaperHistory").take(4),
                textColorPreset = obj.optStringOrNull("textColorPreset"),
                textColorHex = obj.optString("textColorHex", "#181818"),
                customTextHistory = strings("customTextHistory").take(4),
                paperTextureId = obj.optString("paperTextureId", "cotton"),
                textureIntensity = obj.optDouble("textureIntensity", 0.35),
                textureScale = obj.optDouble("textureScale", 1.0),
                updatedAtMs = obj.optLong("updatedAtMs", 0L),
            )
        }

        private fun JSONObject.optStringOrNull(key: String): String? {
            if (!has(key) || isNull(key)) return null
            return optString(key).takeIf { it.isNotEmpty() }
        }
    }
}
