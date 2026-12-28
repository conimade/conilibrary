package com.vplib.ui.library3d

import android.content.Context
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import androidx.compose.ui.window.Dialog
import androidx.compose.ui.window.DialogProperties
import com.vplib.data.db.AppDatabase
import java.io.File

/** Read-only projection of the app-private directories that hold user data. */
data class StorageLocations(
    val dataRoot: String,
    val database: String,
    val booksDir: String,
    val coversDir: String,
    val fontsDir: String,
    val modelsDir: String,
) {
    companion object {
        fun fromContext(context: Context): StorageLocations {
            val app = context.applicationContext
            val filesDir = app.filesDir
            return StorageLocations(
                dataRoot = app.applicationInfo.dataDir,
                database = app.getDatabasePath(AppDatabase.DATABASE_NAME).absolutePath,
                booksDir = File(filesDir, "books").absolutePath,
                coversDir = File(filesDir, "covers").absolutePath,
                fontsDir = File(filesDir, "fonts").absolutePath,
                modelsDir = File(filesDir, "models").absolutePath,
            )
        }
    }
}

/**
 * Settings dialog showing exactly where imported books, covers, fonts, and the
 * Room database live. Paths are selectable so they can be copied for backup or
 * troubleshooting; nothing here modifies user data.
 */
@Composable
fun StorageSettingsDialog(
    locations: StorageLocations,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Dialog(
        onDismissRequest = onDismiss,
        properties = DialogProperties(usePlatformDefaultWidth = false),
    ) {
        Surface(
            modifier = modifier
                .fillMaxWidth(0.94f)
                .heightIn(max = 620.dp)
                .testTag("storage_settings_dialog"),
            shape = RoundedCornerShape(20.dp),
            tonalElevation = 8.dp,
            shadowElevation = 8.dp,
        ) {
            Column(modifier = Modifier.padding(18.dp)) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "设置 · 用户数据位置",
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = "导入的书籍会复制到应用私有目录，重复内容自动跳过。",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    TextButton(
                        onClick = onDismiss,
                        modifier = Modifier.testTag("storage_settings_close"),
                    ) {
                        Text("关闭")
                    }
                }
                Spacer(Modifier.height(10.dp))
                HorizontalDivider()
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .verticalScroll(rememberScrollState())
                        .padding(top = 10.dp),
                ) {
                    StorageLocationRow("数据根目录", locations.dataRoot, "storage_data_root")
                    StorageLocationRow("数据库（元数据/进度/笔记）", locations.database, "storage_database")
                    StorageLocationRow("导入的电子书文件", locations.booksDir, "storage_books")
                    StorageLocationRow("书籍封面缩略图", locations.coversDir, "storage_covers")
                    StorageLocationRow("阅读器导入字体", locations.fontsDir, "storage_fonts")
                    StorageLocationRow("离线分类模型", locations.modelsDir, "storage_models")
                }
                Spacer(Modifier.height(6.dp))
                Text(
                    text = "提示：导入时按 BLAKE3 内容哈希去重，同一本书重复导入会被自动跳过。",
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }
        }
    }
}

@Composable
private fun StorageLocationRow(
    label: String,
    path: String,
    testTag: String,
) {
    Column(modifier = Modifier.fillMaxWidth().padding(vertical = 7.dp)) {
        Text(
            text = label,
            style = MaterialTheme.typography.labelLarge,
            fontWeight = FontWeight.Medium,
        )
        Spacer(Modifier.height(2.dp))
        SelectionContainer {
            Text(
                text = path,
                style = MaterialTheme.typography.bodySmall,
                fontFamily = FontFamily.Monospace,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                modifier = Modifier.testTag(testTag),
            )
        }
    }
}
