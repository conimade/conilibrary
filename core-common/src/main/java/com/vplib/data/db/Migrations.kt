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
    const val CURRENT_VERSION: Int = 1

    val ALL_MIGRATIONS: Array<Migration> = emptyArray()
}
