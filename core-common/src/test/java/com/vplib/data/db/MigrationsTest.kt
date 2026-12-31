package com.vplib.data.db

import android.content.Context
import android.database.sqlite.SQLiteDatabase
import androidx.room.Room
import androidx.test.core.app.ApplicationProvider
import org.json.JSONObject
import org.junit.Assert.assertEquals
import org.junit.Assert.assertNotNull
import org.junit.Assert.assertTrue
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import java.io.File

/**
 * T34 release gate for lossless Room schema upgrades (AGENTS.md §1.1).
 *
 * Every schema step from v1 to CURRENT_VERSION must be covered by an explicit
 * Migration in [Migrations.ALL_MIGRATIONS], and the exported schema JSON for
 * CURRENT_VERSION must exist and describe the expected user-data tables.
 */
@RunWith(RobolectricTestRunner::class)
@Config(sdk = [34])
class MigrationsTest {
    @Test
    fun migrationsCoverEveryVersionWithoutDuplicates() {
        val byStart = Migrations.ALL_MIGRATIONS.groupBy { it.startVersion }
        assertTrue(
            "Each startVersion must have exactly one explicit migration",
            byStart.values.all { it.size == 1 },
        )

        var version = 1
        while (version < Migrations.CURRENT_VERSION) {
            val step = byStart[version]?.single()
            assertNotNull("Missing explicit lossless migration from v$version", step)
            assertEquals(version + 1, step!!.endVersion)
            version = step.endVersion
        }

        assertTrue(Migrations.CURRENT_VERSION >= 1)
        assertTrue(
            "Migrations must move forward one version at a time",
            Migrations.ALL_MIGRATIONS.all { it.startVersion >= 1 && it.endVersion == it.startVersion + 1 },
        )
        assertTrue(
            "No migration may start beyond CURRENT_VERSION",
            byStart.keys.none { it > Migrations.CURRENT_VERSION },
        )
    }

    @Test
    fun exportedSchemaMatchesCurrentDatabaseVersion() {
        val relative = "schemas/com.vplib.data.db.AppDatabase/${Migrations.CURRENT_VERSION}.json"
        val schemaFile = listOf(File(relative), File("app/$relative")).firstOrNull { it.isFile }
        assertNotNull("Missing exported Room schema for v${Migrations.CURRENT_VERSION}: $relative", schemaFile)

        val database = JSONObject(schemaFile!!.readText()).getJSONObject("database")
        assertEquals(Migrations.CURRENT_VERSION, database.getInt("version"))

        val entities = database.getJSONArray("entities")
        val tables = (0 until entities.length())
            .map { entities.getJSONObject(it).getString("tableName") }
            .toSet()
        assertTrue(tables.containsAll(setOf("books", "bookmarks", "notes", "devices", "sync_log")))
    }

    /**
     * T-FV-14: schema contract for the lossless migration. The exported v1
     * schema must keep the cross-device isomorphic column names and types used
     * by the rusqlite desktop database, including soft-delete tombstones and
     * char-offset anchors, so migrations never drop user data columns.
     */
    @Test
    fun exportedSchemaKeepsCrossDeviceContractColumns() {
        val relative = "schemas/com.vplib.data.db.AppDatabase/${Migrations.CURRENT_VERSION}.json"
        val schemaFile = listOf(File(relative), File("app/$relative")).firstOrNull { it.isFile }
        assertNotNull(schemaFile)
        val entities = JSONObject(schemaFile!!.readText()).getJSONObject("database").getJSONArray("entities")
        fun columnsOf(table: String): Map<String, String> {
            for (i in 0 until entities.length()) {
                val entity = entities.getJSONObject(i)
                if (entity.getString("tableName") != table) continue
                val fields = entity.getJSONArray("fields")
                val result = mutableMapOf<String, String>()
                for (i in 0 until fields.length()) {
                    val field = fields.getJSONObject(i)
                    result[field.getString("columnName")] = field.getString("affinity")
                }
                return result
            }
            error("missing entity $table")
        }
        val books = columnsOf("books")
        assertTrue(books.keys.containsAll(setOf("book_id", "progress", "chapter_index", "char_offset", "content_hash", "updated_at", "is_deleted", "deleted_at", "sync_version", "shelf_slot")))
        assertEquals("INTEGER", books["shelf_slot"])
        val notes = columnsOf("notes")
        assertTrue(notes.keys.containsAll(setOf("note_id", "book_id", "chapter_index", "start_char_offset", "end_char_offset", "updated_at", "is_deleted", "deleted_at", "sync_version")))
        val bookmarks = columnsOf("bookmarks")
        assertTrue(bookmarks.keys.containsAll(setOf("bookmark_id", "book_id", "chapter_index", "char_offset", "updated_at", "is_deleted", "deleted_at", "sync_version")))
    }

    /**
     * T34: opening a real v1 database file through Room with MIGRATION_1_2
     * must keep existing books intact and expose a nullable shelf_slot column.
     */
    @Test
    fun v1ToV2MigrationPreservesBooksAndAddsNullableShelfSlot() {
        val context = ApplicationProvider.getApplicationContext<Context>()
        val name = "migration-v1-to-v2-test.db"
        context.deleteDatabase(name)
        val dbFile = context.getDatabasePath(name)
        dbFile.parentFile?.mkdirs()

        val v1Relative = "schemas/com.vplib.data.db.AppDatabase/1.json"
        val v1SchemaFile = listOf(File(v1Relative), File("app/$v1Relative")).firstOrNull { it.isFile }
        assertNotNull("Missing exported Room schema for v1", v1SchemaFile)
        val v1Entities = JSONObject(v1SchemaFile!!.readText())
            .getJSONObject("database")
            .getJSONArray("entities")

        val raw = SQLiteDatabase.openOrCreateDatabase(dbFile, null)
        try {
            for (i in 0 until v1Entities.length()) {
                val entity = v1Entities.getJSONObject(i)
                val tableName = entity.getString("tableName")
                raw.execSQL(entity.getString("createSql").replace("\${TABLE_NAME}", tableName))
            }
            raw.execSQL(
                """
                INSERT INTO books (
                    book_id, title, author, category_id, zone, category_color_hex,
                    spine_width_mm, spine_height_mm, progress, chapter_index, char_offset,
                    status, is_pinned, cover_path, content_hash, source_device,
                    imported_at, updated_at, is_deleted, deleted_at, sync_version
                ) VALUES (
                    7, '旧书', '作者', 1, 'A', '#D97706',
                    28, 210, 42.0, 3, 1024,
                    'READING', 1, NULL, 'hash-7', 'old-device',
                    100, 100, 0, NULL, 1
                )
                """.trimIndent(),
            )
            raw.version = 1
        } finally {
            raw.close()
        }

        val db = Room.databaseBuilder(context, AppDatabase::class.java, name)
            .addMigrations(*Migrations.ALL_MIGRATIONS)
            .allowMainThreadQueries()
            .build()
        try {
            val migrated = db.bookDao().getById(7L)
            assertNotNull(migrated)
            assertEquals("旧书", migrated!!.title)
            assertEquals(1024, migrated.charOffset)
            assertEquals(1L, migrated.syncVersion)
            assertEquals(null, migrated.shelfSlot)
            assertEquals(2, db.openHelper.readableDatabase.version)

            // The migrated database can immediately persist a new slot.
            db.bookDao().update(migrated.copy(shelfSlot = 5), "test-device", 2_000L)
            assertEquals(5, db.bookDao().getById(7L)!!.shelfSlot)
        } finally {
            db.close()
            context.deleteDatabase(name)
        }
    }
}
