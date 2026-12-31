package com.vplib.data.db

import androidx.room.migration.Migration

/**
 * Lossless Room migration registry (AGENTS.md §1.1).
 *
 * Database version 1 is the initial schema. Never use
 * fallbackToDestructiveMigration* or DROP/DELETE ALL in future upgrades:
 * append an explicit Migration(n, n + 1) that preserves existing rows and
 * supplies safe defaults for new columns, then add it to ALL_MIGRATIONS.
 */
object Migrations {
    const val CURRENT_VERSION: Int = 2

    /**
     * v1 -> v2: adds nullable `books.shelf_slot` so manual shelf drag
     * positions persist across restarts and sync losslessly. Existing rows
     * keep NULL (automatic slot placement).
     */
    val MIGRATION_1_2: Migration = object : Migration(1, 2) {
        override fun migrate(db: androidx.sqlite.db.SupportSQLiteDatabase) {
            db.execSQL("ALTER TABLE `books` ADD COLUMN `shelf_slot` INTEGER")
        }
    }

    val ALL_MIGRATIONS: Array<Migration> = arrayOf(MIGRATION_1_2)
}
