package com.vplib.data.db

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
        assertTrue(books.keys.containsAll(setOf("book_id", "progress", "chapter_index", "char_offset", "content_hash", "updated_at", "is_deleted", "deleted_at", "sync_version")))
        val notes = columnsOf("notes")
        assertTrue(notes.keys.containsAll(setOf("note_id", "book_id", "chapter_index", "start_char_offset", "end_char_offset", "updated_at", "is_deleted", "deleted_at", "sync_version")))
        val bookmarks = columnsOf("bookmarks")
        assertTrue(bookmarks.keys.containsAll(setOf("bookmark_id", "book_id", "chapter_index", "char_offset", "updated_at", "is_deleted", "deleted_at", "sync_version")))
    }
}
