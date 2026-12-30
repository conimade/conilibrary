package com.vplib.data.db

import android.content.Context
import androidx.room.Database
import androidx.room.Room
import androidx.room.RoomDatabase

/**
 * Local library database (schema v1).
 *
 * The builder always installs explicit migrations and never calls a
 * destructive fallback, so user databases survive every future schema upgrade.
 */
@Database(
    entities = [
        BookEntity::class,
        BookmarkEntity::class,
        NoteEntity::class,
        DeviceEntity::class,
        SyncLogEntity::class,
    ],
    version = Migrations.CURRENT_VERSION,
    exportSchema = true,
)
abstract class AppDatabase : RoomDatabase() {
    abstract fun bookDao(): BookDao
    abstract fun bookmarkDao(): BookmarkDao
    abstract fun noteDao(): NoteDao
    abstract fun deviceDao(): DeviceDao
    abstract fun syncLogDao(): SyncLogDao

    companion object {
        const val DATABASE_NAME: String = "vplib_library.db"

        fun build(context: Context, databaseName: String = DATABASE_NAME): AppDatabase =
            Room.databaseBuilder(
                context.applicationContext,
                AppDatabase::class.java,
                databaseName,
            )
                .addMigrations(*Migrations.ALL_MIGRATIONS)
                .build()

        /** In-memory database for unit tests; never touches on-device storage. */
        fun buildInMemory(context: Context): AppDatabase =
            Room.inMemoryDatabaseBuilder(
                context.applicationContext,
                AppDatabase::class.java,
            )
                .addMigrations(*Migrations.ALL_MIGRATIONS)
                .allowMainThreadQueries()
                .build()
    }
}
