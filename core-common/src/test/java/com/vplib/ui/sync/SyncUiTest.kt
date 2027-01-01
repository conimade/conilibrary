package com.vplib.ui.sync

import android.content.Context
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.material3.MaterialTheme
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.setValue
import androidx.compose.ui.Modifier
import androidx.compose.ui.semantics.SemanticsActions
import androidx.compose.ui.test.assertCountEquals
import androidx.compose.ui.test.assertIsDisplayed
import androidx.compose.ui.test.assertIsEnabled
import androidx.compose.ui.test.assertIsNotEnabled
import androidx.compose.ui.test.assertIsOff
import androidx.compose.ui.test.assertIsOn
import androidx.compose.ui.test.assertTextContains
import androidx.compose.ui.test.junit4.createComposeRule
import androidx.compose.ui.test.onAllNodesWithTag
import androidx.compose.ui.test.onNodeWithTag
import androidx.compose.ui.test.performClick
import androidx.compose.ui.test.performTextInput
import androidx.compose.ui.test.performTextClearance
import androidx.compose.ui.test.performScrollTo
import androidx.compose.ui.test.performSemanticsAction
import androidx.compose.ui.test.SemanticsNodeInteraction
import androidx.test.core.app.ApplicationProvider
import com.vplib.data.db.AppDatabase
import com.vplib.data.db.BookEntity
import com.vplib.data.db.NoteEntity
import com.vplib.data.parser.CategoryClassifier
import com.vplib.ui.library3d.LibraryEventBus
import com.vplib.ui.library3d.LibraryViewModel
import com.vplib.ui.library3d.LibraryViewModelHost
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Dispatchers
import kotlinx.coroutines.SupervisorJob
import kotlinx.coroutines.runBlocking
import org.junit.After
import org.junit.Assert.assertEquals
import org.junit.Assert.assertFalse
import org.junit.Assert.assertTrue
import org.junit.Rule
import org.junit.Test
import org.junit.runner.RunWith
import org.robolectric.RobolectricTestRunner
import org.robolectric.annotation.Config
import uniffi.vplib.LibraryEventCallback
import uniffi.vplib.LibrarySnapshotDto
import uniffi.vplib.ReaderBookDto
import uniffi.vplib.ReaderThemeDto
import uniffi.vplib.SyncConflictDto
import uniffi.vplib.SyncPolicy
import uniffi.vplib.VplibRuntimeInterface

private fun SemanticsNodeInteraction.semanticsClick(): SemanticsNodeInteraction =
    performSemanticsAction(SemanticsActions.OnClick)

@RunWith(RobolectricTestRunner::class)
@Config(sdk = [35], qualifiers = "w411dp-h891dp")
class SyncUiTest {
    @get:Rule
    val composeRule = createComposeRule()

    private val dbs = ArrayList<AppDatabase>()

    @After
    fun tearDown() {
        dbs.forEach { runCatching { it.close() } }
        dbs.clear()
    }

    private fun openDb(): AppDatabase {
        val db = AppDatabase.buildInMemory(ApplicationProvider.getApplicationContext<Context>())
        dbs.add(db)
        return db
    }

    private class FakeRuntime : VplibRuntimeInterface {
        val incrementalCalls = ArrayList<List<ULong>>()

        override fun apiVersion(): String = "1.1.0"

        override fun applyIncrementalSync(bookIds: List<ULong>) {
            incrementalCalls.add(bookIds.toList())
        }

        override fun currentReaderTheme(): ReaderThemeDto = error("unused")

        override fun loadReaderBook(
            filePath: String,
            viewportWidth: Double,
            viewportHeight: Double,
            fontSize: Double,
            lineHeight: Double,
            codeBlockWrap: Boolean,
            showCodeLineNumbers: Boolean,
        ): ReaderBookDto = error("unused")

        override fun loadReaderBookCached(
            filePath: String,
            cacheDir: String,
            viewportWidth: Double,
            viewportHeight: Double,
            fontSize: Double,
            lineHeight: Double,
            codeBlockWrap: Boolean,
            showCodeLineNumbers: Boolean,
        ): ReaderBookDto = error("unused")

        override fun navigateToShelf(shelfId: ULong, bookId: ULong?) = Unit

        override fun openBookInReader(bookId: ULong) = Unit

        override fun registerEventCallback(callback: LibraryEventCallback): ULong = 1UL

        override fun setReaderTheme(theme: ReaderThemeDto) = Unit

        override fun testSnapshot(): LibrarySnapshotDto = error("unused")

        override fun unregisterEventCallback(handle: ULong) = Unit

        override fun classifyBooksBatch(
            inputs: List<uniffi.vplib.BookClassificationInputDto>,
            modelDir: String?,
        ): List<uniffi.vplib.BookClassificationResultDto> = emptyList()

        override fun applyRemoteReaderAppearance(
            remote: uniffi.vplib.ReaderAppearanceDto,
        ): uniffi.vplib.ReaderAppearanceDto = error("unused in test")

        override fun applyAppearanceSyncPayload(
            deviceId: String,
            payload: ByteArray,
        ): uniffi.vplib.ReaderAppearanceDto = error("unused in test")

        override fun attachDatabase(dbPath: String): Boolean = false

        override fun exportAppearanceSyncPayload(deviceId: String): ByteArray = ByteArray(0)

        override fun checkAppearanceContrast(
            paperHex: String,
            textHex: String,
        ): uniffi.vplib.AppearanceContrastReportDto = error("unused in test")

        override fun getReaderAppearance(): uniffi.vplib.ReaderAppearanceDto = error("unused in test")

        override fun optimizeTextContrast(paperHex: String, textHex: String): String = paperHex

        override fun paperColorPresets(): List<uniffi.vplib.PaperColorPresetDto> = emptyList()

        override fun quickAppearancePresets(): List<uniffi.vplib.QuickAppearancePresetDto> = emptyList()

        override fun registerAppearanceCallback(
            callback: uniffi.vplib.AppearanceChangedCallback,
        ): ULong = 1UL

        override fun textColorPresets(): List<uniffi.vplib.TextColorPresetDto> = emptyList()

        override fun unregisterAppearanceCallback(handle: ULong) = Unit

        override fun updateReaderAppearance(
            config: uniffi.vplib.ReaderAppearanceDto,
        ): uniffi.vplib.ReaderAppearanceDto = config
    }

    private fun sampleConflict(
        bookId: ULong,
        title: String,
        local: String,
        remote: String,
    ): SyncConflictDto = SyncConflictDto(
        bookId = bookId,
        bookTitle = title,
        fieldName = "progress",
        localValue = local,
        remoteValue = remote,
        localDevice = "phone",
        remoteDevice = "tablet",
        localUpdatedAt = 1_000L,
        remoteUpdatedAt = 2_000L,
    )

    // ------------------------------------------------------------------
    // QR / pairing parser
    // ------------------------------------------------------------------

    @Test
    fun pairingQrParserMatchesRustContractAndValidatesInput() {
        val canonical = parsePairingQr(
            "vplib://pair?ip=192.168.1.20&port=47890&certFp=fp-abc&pairCode=123456",
        ).getOrThrow()
        assertEquals("192.168.1.20", canonical.ipAddress)
        assertEquals(47890, canonical.port)
        assertEquals("fp-abc", canonical.certFp)
        assertEquals("123456", canonical.pairCode)
        assertEquals(
            "vplib://pair?ip=192.168.1.20&port=47890&certFp=fp-abc&pairCode=123456",
            canonical.toQrString(),
        )

        val authority = parsePairingQr(
            "VPLIB://192.168.1.21:47891?cert_fp=fp-2&code=654321",
        ).getOrThrow()
        assertEquals("192.168.1.21", authority.ipAddress)
        assertEquals(47891, authority.port)
        assertEquals("fp-2", authority.certFp)
        assertEquals("654321", authority.pairCode)

        val delimited = parsePairingQr("10.0.0.8:47890|fp-pipe|111222").getOrThrow()
        assertEquals("10.0.0.8", delimited.ipAddress)
        assertEquals("fp-pipe", delimited.certFp)
        assertEquals("111222", delimited.pairCode)

        val separated = parsePairingQr("10.0.0.9:47890;fp-semi;333444").getOrThrow()
        assertEquals("10.0.0.9", separated.ipAddress)
        assertEquals("333444", separated.pairCode)

        assertTrue(parsePairingQr("").isFailure)
        assertTrue(parsePairingQr("vplib://pair?ip=999.1.1.1&port=47890&certFp=fp&pairCode=1").isFailure)
        assertTrue(parsePairingQr("vplib://pair?ip=10.0.0.1&port=0&certFp=fp&pairCode=1").isFailure)
        assertTrue(parsePairingQr("vplib://pair?ip=10.0.0.1&port=47890&pairCode=1").isFailure)
        assertTrue(parsePairingQr("random-garbage").isFailure)

        assertTrue(isValidPairingCode("123456"))
        assertFalse(isValidPairingCode("12345"))
        assertFalse(isValidPairingCode("12345a"))
        assertFalse(isValidPairingCode("1234567"))
    }

    // ------------------------------------------------------------------
    // PairingDialog
    // ------------------------------------------------------------------

    @Test
    fun pairingDialogSupportsQrScanAndSixDigitCodeFlow() {
        val qrPayloads = ArrayList<PairingPayload>()
        val codePairs = ArrayList<Pair<String, String>>()
        val tablet = SyncDevice(
            deviceId = "tablet-1",
            deviceName = "书房平板",
            ipAddress = "192.168.1.30",
            port = 47890,
            certFp = "fp-tablet",
        )
        composeRule.setContent {
            MaterialTheme {
                PairingDialog(
                    discoveredDevices = listOf(tablet),
                    localPairCode = "654321",
                    onScanQr = {
                        "vplib://pair?ip=192.168.1.30&port=47890&certFp=fp-tablet&pairCode=246810"
                    },
                    onPairQr = { payload -> qrPayloads.add(payload) },
                    onPairCode = { device, code -> codePairs.add(device.deviceId to code) },
                    onDismiss = {},
                )
            }
        }

        composeRule.onNodeWithTag("pairing_dialog").assertIsDisplayed()
        composeRule.onNodeWithTag("pairing_local_code").assertTextContains("654321")
        composeRule.onNodeWithTag("pairing_device_selected_tablet-1", useUnmergedTree = true)
            .assertExists()

        // Camera scan fills the input and submitting pairs with the parsed payload.
        composeRule.onNodeWithTag("pairing_scan_button").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("pairing_qr_input")
            .assertTextContains("192.168.1.30", substring = true)
        composeRule.onNodeWithTag("pairing_qr_submit").performScrollTo().semanticsClick()
        assertEquals(1, qrPayloads.size)
        assertEquals("192.168.1.30", qrPayloads.single().ipAddress)
        assertEquals("fp-tablet", qrPayloads.single().certFp)
        assertEquals("246810", qrPayloads.single().pairCode)

        // Invalid 6-digit code is rejected locally with a visible error.
        composeRule.onNodeWithTag("pairing_code_input").performScrollTo()
            .performTextInput("12345")
        composeRule.onNodeWithTag("pairing_code_confirm").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("pairing_code_error").assertExists()
        assertTrue(codePairs.isEmpty())

        // Valid 6-digit code submits against the selected discovered device.
        composeRule.onNodeWithTag("pairing_code_input").performScrollTo()
            .performTextClearance()
        composeRule.onNodeWithTag("pairing_code_input").performTextInput("123456")
        composeRule.onNodeWithTag("pairing_code_confirm").performScrollTo().semanticsClick()
        assertEquals(listOf("tablet-1" to "123456"), codePairs)
    }

    // ------------------------------------------------------------------
    // SyncPanelSheet rendering + callbacks
    // ------------------------------------------------------------------

    @Test
    fun syncPanelShowsDevicesModesManualSelectionProgressAndErrors() {
        var state by mutableStateOf(
            SyncPanelState(
                pairedDevices = listOf(
                    SyncDevice("phone", "我的手机", ipAddress = "192.168.1.10", trusted = true, online = true),
                    SyncDevice("tablet", "书房平板", ipAddress = "192.168.1.30", trusted = true, online = false),
                ),
                discoveredDevices = listOf(
                    SyncDevice("laptop", "阅读笔记本", ipAddress = "192.168.1.40"),
                ),
                selectedDeviceId = "tablet",
                policy = SyncPolicy.MANUAL_SELECTION,
                manualSelection = setOf(101uL),
                availableBooks = listOf(
                    SyncBookOption(101uL, "三体"),
                    SyncBookOption(102uL, "活着"),
                ),
                isSyncing = true,
                syncState = "SYNCING",
                progress = 0.5,
                conflicts = listOf(sampleConflict(101uL, "三体", "42%", "68.5%")),
                errorMessage = "模拟错误",
                lastMessage = "正在接收分块 30/60",
            ),
        )
        val events = ArrayList<String>()
        composeRule.setContent {
            MaterialTheme {
                SyncPanelSheet(
                    state = state,
                    onDismiss = { events.add("dismiss") },
                    onSelectDevice = { events.add("select:$it") },
                    onDiscover = { events.add("discover") },
                    onOpenPairing = { events.add("pairing") },
                    onPolicySelected = { events.add("policy:${it.name}") },
                    onToggleManualBook = { events.add("book:$it") },
                    onStartSync = { events.add("start") },
                    onCancelSync = { events.add("cancel") },
                    onOpenConflicts = { events.add("conflicts") },
                )
            }
        }

        composeRule.onNodeWithTag("sync_panel_sheet").assertIsDisplayed()
        composeRule.onNodeWithTag("sync_paired_device_tablet").assertIsDisplayed()
        composeRule.onNodeWithTag("sync_device_selected_tablet", useUnmergedTree = true)
            .assertIsDisplayed()
        composeRule.onNodeWithTag("sync_discovered_device_laptop").assertExists()
        composeRule.onNodeWithTag("sync_selected_device")
            .assertTextContains("当前同步对象：书房平板")
        composeRule.onNodeWithTag("sync_mode_selected_MANUAL_SELECTION", useUnmergedTree = true)
            .assertExists()
        composeRule.onNodeWithTag("sync_manual_check_101", useUnmergedTree = true).assertIsOn()
        composeRule.onNodeWithTag("sync_manual_check_102", useUnmergedTree = true).assertIsOff()
        composeRule.onNodeWithTag("sync_progress_text").assertTextContains("50%")
        composeRule.onNodeWithTag("sync_status_text").assertTextContains("正在同步")
        composeRule.onNodeWithTag("sync_last_result")
            .assertTextContains("30/60", substring = true)
        composeRule.onNodeWithTag("sync_error_text").assertTextContains("模拟错误")
        composeRule.onNodeWithTag("sync_conflicts_button")
            .assertTextContains("1 个", substring = true)
        composeRule.onNodeWithTag("sync_cancel_button").assertExists()
        composeRule.onNodeWithTag("sync_start_button").assertIsNotEnabled()

        composeRule.onNodeWithTag("sync_paired_device_phone").semanticsClick()
        composeRule.onNodeWithTag("sync_discover_button").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("sync_pair_button").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("sync_mode_full").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("sync_manual_book_102").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("sync_cancel_button").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("sync_conflicts_button").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("sync_panel_close").performScrollTo().semanticsClick()
        assertEquals(
            listOf(
                "select:phone",
                "discover",
                "pairing",
                "policy:FULL_SYNC",
                "book:102",
                "cancel",
                "conflicts",
                "dismiss",
            ),
            events,
        )

        // After sync finishes the start button is enabled and progress shows 100%.
        composeRule.runOnIdle {
            state = state.copy(
                isSyncing = false,
                syncState = "COMPLETED",
                progress = 1.0,
                errorMessage = null,
                conflicts = emptyList(),
            )
        }
        composeRule.waitForIdle()
        composeRule.onNodeWithTag("sync_start_button").performScrollTo().assertIsEnabled()
        composeRule.onNodeWithTag("sync_progress_text").assertTextContains("100%")
        composeRule.onNodeWithTag("sync_status_text").assertTextContains("同步完成")
        composeRule.onNodeWithTag("sync_cancel_button").assertDoesNotExist()
        composeRule.onNodeWithTag("sync_conflicts_button").assertDoesNotExist()
    }

    // ------------------------------------------------------------------
    // ConflictResolveDialog
    // ------------------------------------------------------------------

    @Test
    fun conflictDialogAppliesPerBookLocalOrRemoteChoices() {
        val conflicts = listOf(
            sampleConflict(7uL, "三体", "progress=42%", "progress=68.5%"),
            sampleConflict(8uL, "活着", "progress=10%", "progress=25%"),
        )
        val applied = ArrayList<List<ConflictDecision>>()
        var laterCalls = 0
        composeRule.setContent {
            MaterialTheme {
                ConflictResolveDialog(
                    conflicts = conflicts,
                    onApply = { applied.add(it) },
                    onLater = { laterCalls += 1 },
                )
            }
        }

        composeRule.onNodeWithTag("conflict_resolve_dialog").assertIsDisplayed()
        composeRule.onNodeWithTag("conflict_title_0", useUnmergedTree = true)
            .assertTextContains("三体 · progress")
        composeRule.onNodeWithTag("conflict_local_value_0", useUnmergedTree = true)
            .assertTextContains("42%", substring = true)
        composeRule.onNodeWithTag("conflict_remote_value_0", useUnmergedTree = true)
            .assertTextContains("68.5%", substring = true)
        composeRule.onNodeWithTag("conflict_apply_button").performScrollTo()
            .assertIsNotEnabled()

        composeRule.onNodeWithTag("conflict_local_0").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("conflict_local_selected_0", useUnmergedTree = true)
            .assertExists()
        composeRule.onNodeWithTag("conflict_apply_button").performScrollTo()
            .assertIsNotEnabled()

        composeRule.onNodeWithTag("conflict_remote_1").performScrollTo().semanticsClick()
        composeRule.onNodeWithTag("conflict_remote_selected_1", useUnmergedTree = true)
            .assertExists()
        composeRule.onNodeWithTag("conflict_apply_button").performScrollTo()
            .assertIsEnabled()
        composeRule.onNodeWithTag("conflict_apply_button").semanticsClick()

        assertEquals(1, applied.size)
        val decisions = applied.single()
        assertEquals(2, decisions.size)
        assertEquals(ConflictChoice.LOCAL, decisions[0].choice)
        assertEquals(ConflictChoice.REMOTE, decisions[1].choice)
        assertEquals(7uL, decisions[0].conflict.bookId)
        assertEquals(8uL, decisions[1].conflict.bookId)

        composeRule.onNodeWithTag("conflict_later_button").semanticsClick()
        assertEquals(1, laterCalls)
    }

    // ------------------------------------------------------------------
    // Controller: incremental sync hook, errors, conflict resolution
    // ------------------------------------------------------------------

    private class ScriptedTransport(
        private val discovered: List<SyncDevice>,
        private val synced: SyncSessionResult,
    ) : SyncTransport {
        var syncCalls = 0
        var lastPolicy: SyncPolicy? = null
        var lastSelected: List<ULong> = emptyList()
        var pairRequest: PairingRequest? = null
        var resolved: List<ConflictDecision> = emptyList()
        override suspend fun discover(): List<SyncDevice> = discovered
        override suspend fun pair(request: PairingRequest): SyncDevice {
            pairRequest = request
            return discovered.first().copy(trusted = true, online = true)
        }

        override suspend fun sync(
            device: SyncDevice,
            policy: SyncPolicy,
            selectedBookIds: List<ULong>,
        ): SyncSessionResult {
            syncCalls += 1
            lastPolicy = policy
            lastSelected = selectedBookIds
            return synced
        }

        override suspend fun resolveConflicts(
            device: SyncDevice,
            decisions: List<ConflictDecision>,
        ): List<ULong> {
            resolved = decisions
            return listOf(102uL)
        }
    }

    @Test
    fun controllerPairsSyncsAppliesIncrementalRefreshAndResolvesConflicts() {
        val tablet = SyncDevice("tablet", "书房平板", ipAddress = "192.168.1.30")
        val conflict = sampleConflict(7uL, "三体", "42%", "68.5%")
        val transport = ScriptedTransport(
            discovered = listOf(tablet),
            synced = SyncSessionResult(
                affectedBookIds = listOf(101uL, 102uL),
                conflicts = listOf(conflict),
                notesChanged = 3,
                summary = "",
            ),
        )
        val runtime = FakeRuntime()
        val appliedByCallback = ArrayList<List<ULong>>()
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val controller = SyncPanelController(
            transport = transport,
            runtime = runtime,
            scope = scope,
            onSyncApplied = { appliedByCallback.add(it) },
        )

        controller.updateAvailableBooks(
            listOf(SyncBookOption(101uL, "三体"), SyncBookOption(102uL, "活着")),
        )
        controller.discover()
        assertEquals(listOf("tablet"), controller.state.value.discoveredDevices.map { it.deviceId })

        controller.pair(
            PairingRequest.Qr(PairingPayload("192.168.1.30", 47890, "fp", "123456")),
        )
        // Pair dialog closes, device becomes trusted + selected.
        val pairedState = controller.state.value
        assertFalse(pairedState.showPairing)
        assertEquals("tablet", pairedState.selectedDeviceId)
        assertTrue(pairedState.pairedDevices.single().trusted)
        assertTrue(pairedState.discoveredDevices.isEmpty())
        assertTrue(transport.pairRequest is PairingRequest.Qr)

        // Manual mode with nothing picked is rejected before any network call.
        controller.selectPolicy(SyncPolicy.MANUAL_SELECTION)
        controller.startSync()
        assertTrue(controller.state.value.errorMessage!!.contains("至少选择"))
        assertEquals(0, transport.syncCalls)

        controller.toggleManualBook(101uL)
        controller.startSync()
        assertEquals(1, transport.syncCalls)
        assertEquals(SyncPolicy.MANUAL_SELECTION, transport.lastPolicy)
        assertEquals(listOf(101uL), transport.lastSelected)

        val afterSync = controller.state.value
        assertFalse(afterSync.isSyncing)
        assertEquals("COMPLETED", afterSync.syncState)
        assertEquals(1.0, afterSync.progress, 0.0)
        assertEquals(listOf(101uL, 102uL), afterSync.lastSyncedBookIds)
        assertEquals(3, afterSync.lastNotesChanged)
        assertTrue(afterSync.lastMessage!!.contains("2 本书"))
        assertEquals(1, afterSync.conflicts.size)
        assertTrue(afterSync.showConflicts)

        // apply_incremental_sync is invoked for exactly the affected books.
        assertEquals(listOf(listOf(101uL, 102uL)), runtime.incrementalCalls)
        assertEquals(listOf(listOf(101uL, 102uL)), appliedByCallback)

        // Resolving conflicts merges and triggers another incremental refresh.
        controller.applyConflictDecisions(listOf(ConflictDecision(conflict, ConflictChoice.REMOTE)))
        assertEquals(listOf(7uL), transport.resolved.map { it.conflict.bookId })
        assertEquals(ConflictChoice.REMOTE, transport.resolved.single().choice)
        val resolvedState = controller.state.value
        assertTrue(resolvedState.conflicts.isEmpty())
        assertFalse(resolvedState.showConflicts)
        assertEquals(listOf(102uL), resolvedState.lastSyncedBookIds)
        assertEquals(
            listOf(listOf(101uL, 102uL), listOf(102uL)),
            runtime.incrementalCalls,
        )
        assertEquals("同步完成：2 本书，3 条笔记", afterSync.lastMessage)
    }

    @Test
    fun controllerReportsTransportErrorsAndLiveProgress() {
        val tablet = SyncDevice("tablet", "书房平板")
        val failing = object : SyncTransport {
            override suspend fun discover(): List<SyncDevice> = listOf(tablet)
            override suspend fun pair(request: PairingRequest): SyncDevice = tablet
            override suspend fun sync(
                device: SyncDevice,
                policy: SyncPolicy,
                selectedBookIds: List<ULong>,
            ): SyncSessionResult = throw IllegalStateException("网络已断开")
        }
        val scope = CoroutineScope(SupervisorJob() + Dispatchers.Unconfined)
        val controller = SyncPanelController(transport = failing, scope = scope)
        controller.discover()
        controller.pair(PairingRequest.Qr(PairingPayload("10.0.0.2", 47890, "fp", "123456")))
        controller.onSyncStateChanged("SYNCING", 0.42)
        assertEquals("SYNCING", controller.state.value.syncState)
        assertEquals(0.42, controller.state.value.progress, 1e-9)
        assertEquals(42, controller.state.value.progressPercent)
        controller.onSyncStateChanged("COMPLETED", 1.0)
        assertEquals("COMPLETED", controller.state.value.syncState)
        assertEquals(1.0, controller.state.value.progress, 0.0)

        controller.startSync()
        assertFalse(controller.state.value.isSyncing)
        assertEquals("ERROR", controller.state.value.syncState)
        assertEquals("网络已断开", controller.state.value.errorMessage)

        // Unpaired device cannot start.
        val unpaired = SyncPanelController(transport = failing, scope = scope)
        unpaired.startSync()
        assertTrue(unpaired.state.value.errorMessage!!.contains("请先配对"))
    }

    // ------------------------------------------------------------------
    // End-to-end DoD: two devices sync progress + highlight notes and both
    // UI shelf/note snapshots refresh via apply_incremental_sync.
    // ------------------------------------------------------------------

    private class TwoDeviceTransport(
        private val localDevice: String,
        private val localDb: AppDatabase,
        private val peerDb: AppDatabase,
        private val peer: SyncDevice,
    ) : SyncTransport {
        var notesChanged = 0

        override suspend fun discover(): List<SyncDevice> = listOf(peer)

        override suspend fun pair(request: PairingRequest): SyncDevice =
            peer.copy(trusted = true, online = true)

        override suspend fun sync(
            device: SyncDevice,
            policy: SyncPolicy,
            selectedBookIds: List<ULong>,
        ): SyncSessionResult {
            val affected = LinkedHashSet<ULong>()
            val now = 50_000L
            for (remoteBook in peerDb.bookDao().getActiveBooks()) {
                val localBook = localDb.bookDao().getById(remoteBook.bookId)
                if (localBook == null) {
                    localDb.bookDao().insert(remoteBook, localDevice, now)
                    affected.add(remoteBook.bookId.toULong())
                    continue
                }
                val remoteAhead = remoteBook.progress > localBook.progress ||
                    (remoteBook.progress == localBook.progress &&
                        remoteBook.updatedAt > localBook.updatedAt)
                val merged = localBook.copy(
                    progress = if (remoteAhead) remoteBook.progress else localBook.progress,
                    chapterIndex = if (remoteAhead) remoteBook.chapterIndex else localBook.chapterIndex,
                    charOffset = if (remoteAhead) remoteBook.charOffset else localBook.charOffset,
                    status = if (remoteAhead) remoteBook.status else localBook.status,
                    isPinned = localBook.isPinned || remoteBook.isPinned,
                )
                if (merged != localBook) {
                    localDb.bookDao().update(merged, localDevice, now)
                    affected.add(localBook.bookId.toULong())
                }
            }
            for (remoteNote in peerDb.noteDao().getAllIncludingDeleted()) {
                val localNote = localDb.noteDao().getById(remoteNote.noteId)
                if (localNote == null) {
                    localDb.noteDao().insert(remoteNote, localDevice, now)
                    notesChanged += 1
                    affected.add(remoteNote.bookId.toULong())
                } else if (remoteNote.updatedAt > localNote.updatedAt && !localNote.isDeleted) {
                    localDb.noteDao().update(remoteNote, localDevice, now)
                    notesChanged += 1
                    affected.add(remoteNote.bookId.toULong())
                }
            }
            return SyncSessionResult(
                affectedBookIds = affected.toList(),
                notesChanged = notesChanged,
            )
        }
    }

    private fun baseBook(bookId: Long, title: String): BookEntity = BookEntity(
        bookId = bookId,
        title = title,
        author = "刘慈欣",
        categoryId = 13,
        zone = "D",
        categoryColorHex = "#7C3AED",
        progress = 0.0,
        chapterIndex = 0,
        charOffset = 0,
        status = "UNREAD",
        isPinned = false,
        contentHash = "hash-$bookId",
        sourceDevice = "phone",
        importedAt = 100L,
        updatedAt = 100L,
    )

    private fun highlight(
        noteId: String,
        bookId: Long,
        text: String,
        updatedAt: Long,
    ): NoteEntity = NoteEntity(
        noteId = noteId,
        bookId = bookId,
        chapterIndex = 2,
        startCharOffset = 10,
        endCharOffset = 20,
        styleType = "HIGHLIGHT",
        selectedText = text,
        noteText = "",
        createdAt = updatedAt,
        updatedAt = updatedAt,
    )

    @Test
    fun twoDevicesSyncProgressAndHighlightNotesAndBothShelvesRefresh() {
        val dbPhone = openDb()
        val dbTablet = openDb()
        runBlocking {
            dbPhone.bookDao().insert(baseBook(1L, "三体"), "phone", 100L)
            dbTablet.bookDao().insert(baseBook(1L, "三体"), "tablet", 100L)

            // Phone reads chapter 3 to 42% and creates a highlight offline.
            val phoneBook = dbPhone.bookDao().getById(1L)!!
            dbPhone.bookDao().update(
                phoneBook.copy(
                    progress = 42.0,
                    chapterIndex = 3,
                    charOffset = 256,
                    status = "READING",
                    isPinned = true,
                ),
                "phone",
                1_000L,
            )
            dbPhone.noteDao().insert(
                highlight("uuid-phone-note", 1L, "黑暗森林法则", 1_000L),
                "phone",
                1_000L,
            )
            // Tablet creates its own highlight while offline.
            dbTablet.noteDao().insert(
                highlight("uuid-tablet-note", 1L, "面壁计划", 2_000L),
                "tablet",
                2_000L,
            )
        }

        val runtimePhone = FakeRuntime()
        val runtimeTablet = FakeRuntime()
        val busPhone = LibraryEventBus()
        val busTablet = LibraryEventBus()
        val tabletPeer = SyncDevice("tablet", "书房平板", ipAddress = "192.168.1.30", certFp = "fp-tablet")
        val phonePeer = SyncDevice("phone", "我的手机", ipAddress = "192.168.1.10", certFp = "fp-phone")
        val phoneTransport = TwoDeviceTransport("phone", dbPhone, dbTablet, tabletPeer)
        val tabletTransport = TwoDeviceTransport("tablet", dbTablet, dbPhone, phonePeer)

        val viewModelPhone = LibraryViewModel(
            database = dbPhone,
            runtime = runtimePhone,
            eventBus = busPhone,
            deviceId = "phone",
            ioDispatcher = Dispatchers.IO,
        )
        val viewModelTablet = LibraryViewModel(
            database = dbTablet,
            runtime = runtimeTablet,
            eventBus = busTablet,
            deviceId = "tablet",
            ioDispatcher = Dispatchers.IO,
        )
        val categories = CategoryClassifier
            .fromAssets(ApplicationProvider.getApplicationContext<Context>())
            .categories

        var activeDevice by mutableStateOf(0)
        composeRule.setContent {
            MaterialTheme {
                when (activeDevice) {
                    0 -> LibraryViewModelHost(
                        viewModel = viewModelPhone,
                        eventBus = busPhone,
                        categories = categories,
                        noteDao = dbPhone.noteDao(),
                        deviceId = "phone",
                        debounceMillis = 0L,
                        syncTransport = phoneTransport,
                        surfaceContent = { Box(it) },
                    )
                    else -> LibraryViewModelHost(
                        viewModel = viewModelTablet,
                        eventBus = busTablet,
                        categories = categories,
                        noteDao = dbTablet.noteDao(),
                        deviceId = "tablet",
                        debounceMillis = 0L,
                        syncTransport = tabletTransport,
                        surfaceContent = { Box(it) },
                    )
                }
            }
        }

        // ---- Phone syncs with tablet: receives tablet's highlight + refreshes spine ----
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("pinned_ribbon_1", useUnmergedTree = true)
                .fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onAllNodesWithTag("pinned_ribbon_1", useUnmergedTree = true)
            .assertCountEquals(1)
        composeRule.onNodeWithTag("pinned_ribbon_1", useUnmergedTree = true)
            .assertTextContains("红书签")
        composeRule.onNodeWithTag("sync_entry_button").semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("sync_panel_sheet").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("sync_pair_button").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("pairing_dialog").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("pairing_qr_input").performScrollTo().performTextInput(
            "vplib://pair?ip=192.168.1.30&port=47890&certFp=fp-tablet&pairCode=123456",
        )
        composeRule.onNodeWithTag("pairing_qr_submit").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("pairing_dialog").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("sync_start_button").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("sync_last_result").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("sync_panel_close").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            viewModelPhone.state.value.notes.size == 2
        }
        composeRule.waitForIdle()

        assertEquals(listOf(listOf(1uL)), runtimePhone.incrementalCalls)
        val phoneState = viewModelPhone.state.value
        assertEquals(42.0, phoneState.books.single().progress, 0.0)
        assertEquals("READING", phoneState.books.single().status)
        assertTrue(phoneState.books.single().hasSpineRibbon)
        assertEquals(
            setOf("黑暗森林法则", "面壁计划"),
            phoneState.notes.map { it.selectedText }.toSet(),
        )
        composeRule.onNodeWithTag("pinned_ribbon_1", useUnmergedTree = true)
            .assertTextContains("红书签")
        composeRule.onNodeWithTag("pinned_book_1", useUnmergedTree = true).assertIsDisplayed()
        // Notes were merged without dropping either device's highlight.
        assertEquals(2, dbPhone.noteDao().getActiveForBook(1L).size)

        // ---- Switch to tablet UI and sync back from phone ----
        composeRule.runOnIdle { activeDevice = 1 }
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("sync_entry_button").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("sync_entry_button").semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("sync_panel_sheet").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("sync_pair_button").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("pairing_dialog").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("pairing_qr_input").performScrollTo().performTextInput(
            "vplib://pair?ip=192.168.1.10&port=47890&certFp=fp-phone&pairCode=654321",
        )
        composeRule.onNodeWithTag("pairing_qr_submit").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("pairing_dialog").fetchSemanticsNodes().isEmpty()
        }
        composeRule.onNodeWithTag("sync_start_button").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            composeRule.onAllNodesWithTag("sync_last_result").fetchSemanticsNodes().isNotEmpty()
        }
        composeRule.onNodeWithTag("sync_panel_close").performScrollTo().semanticsClick()
        composeRule.waitUntil(timeoutMillis = 5_000) {
            val value = viewModelTablet.state.value
            value.notes.size == 2 && value.books.single().isPinned
        }
        composeRule.waitForIdle()

        assertEquals(listOf(listOf(1uL)), runtimeTablet.incrementalCalls)
        val tabletState = viewModelTablet.state.value
        assertEquals(42.0, tabletState.books.single().progress, 0.0)
        assertEquals(3, tabletState.books.single().chapterIndex)
        assertEquals(256, tabletState.books.single().charOffset)
        assertEquals("READING", tabletState.books.single().status)
        assertTrue(tabletState.books.single().isPinned)
        assertEquals(
            setOf("黑暗森林法则", "面壁计划"),
            tabletState.notes.map { it.selectedText }.toSet(),
        )
        // Tablet shelf shows the pins/ribbon immediately after incremental sync.
        composeRule.onNodeWithTag("pinned_shelf_count", useUnmergedTree = true).assertTextContains("1 本")
        composeRule.onNodeWithTag("pinned_book_1", useUnmergedTree = true).assertIsDisplayed()
        composeRule.onNodeWithTag("pinned_ribbon_1", useUnmergedTree = true)
            .assertTextContains("红书签")
        assertEquals(2, dbTablet.noteDao().getActiveForBook(1L).size)
    }
}
