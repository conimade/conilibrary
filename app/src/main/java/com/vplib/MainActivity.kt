package com.vplib

import android.content.Context
import android.os.Bundle
import androidx.activity.ComponentActivity
import androidx.activity.compose.setContent
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.ui.Modifier
import androidx.lifecycle.ViewModel
import androidx.lifecycle.ViewModelProvider
import com.vplib.data.db.AppDatabase
import com.vplib.ui.library3d.LibraryEventBus
import com.vplib.ui.library3d.LibraryViewModel
import com.vplib.ui.library3d.LibraryViewModelHost

class MainActivity : ComponentActivity() {
    override fun onCreate(savedInstanceState: Bundle?) {
        super.onCreate(savedInstanceState)
        val database = sharedDatabase(applicationContext)
        val eventBus = sharedEventBus()
        val factory = object : ViewModelProvider.Factory {
            @Suppress("UNCHECKED_CAST")
            override fun <T : ViewModel> create(modelClass: Class<T>): T {
                require(modelClass.isAssignableFrom(LibraryViewModel::class.java)) {
                    "Unknown ViewModel class: ${modelClass.name}"
                }
                return LibraryViewModel(database = database, eventBus = eventBus) as T
            }
        }
        val viewModel = ViewModelProvider(this, factory)[LibraryViewModel::class.java]
        setContent {
            MaterialTheme {
                Surface(modifier = Modifier.fillMaxSize()) {
                    LibraryViewModelHost(
                        viewModel = viewModel,
                        eventBus = eventBus,
                        modifier = Modifier.fillMaxSize(),
                        noteDao = database.noteDao(),
                    )
                }
            }
        }
    }

    companion object {
        @Volatile
        private var databaseInstance: AppDatabase? = null

        @Volatile
        private var eventBusInstance: LibraryEventBus? = null

        private fun sharedDatabase(context: Context): AppDatabase =
            databaseInstance ?: synchronized(this) {
                databaseInstance ?: AppDatabase.build(context.applicationContext).also {
                    databaseInstance = it
                }
            }

        private fun sharedEventBus(): LibraryEventBus =
            eventBusInstance ?: synchronized(this) {
                eventBusInstance ?: LibraryEventBus().also { eventBusInstance = it }
            }
    }
}
