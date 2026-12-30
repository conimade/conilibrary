package com.vplib.ui.sync

import androidx.compose.foundation.BorderStroke
import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.Checkbox
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.LinearProgressIndicator
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.collectAsState
import androidx.compose.runtime.getValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp
import kotlinx.coroutines.CancellationException
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.Job
import kotlinx.coroutines.flow.MutableStateFlow
import kotlinx.coroutines.flow.StateFlow
import kotlinx.coroutines.flow.asStateFlow
import kotlinx.coroutines.flow.update
import kotlinx.coroutines.launch
import uniffi.vplib.DiscoveredDeviceDto
import uniffi.vplib.SyncConflictDto
import uniffi.vplib.SyncPolicy
import uniffi.vplib.VplibRuntimeInterface
import kotlin.math.roundToInt
import java.security.SecureRandom

/** Generates this device's dynamic six-digit pairing code. */
fun generateLocalPairingCode(): String =
    (100000 + SecureRandom().nextInt(900000)).toString()

/**
 * Device shown in the sync panel. Mirrors [DiscoveredDeviceDto] while adding
 * online / last-sync presentation state that is not part of the FFI contract.
 */
data class SyncDevice(
    val deviceId: String,
    val deviceName: String,
    val deviceType: String = "ANDROID",
    val ipAddress: String = "",
    val port: Int = 47890,
    val certFp: String = "",
    val trusted: Boolean = false,
    val online: Boolean = false,
) {
    val displayName: String
        get() = deviceName.ifBlank { deviceId }
}

/** Converts the UniFFI discovered-device DTO into a sync-panel device row. */
fun DiscoveredDeviceDto.toSyncDevice(online: Boolean = true): SyncDevice = SyncDevice(
    deviceId = deviceId,
    deviceName = deviceName,
    deviceType = deviceType,
    ipAddress = ipAddress,
    port = port.toInt(),
    certFp = certFp,
    trusted = trusted,
    online = online,
)

/** Human-readable label for one of the three contract sync policies. */
fun SyncPolicy.displayLabel(): String = when (this) {
    SyncPolicy.FULL_SYNC -> "全量同步"
    SyncPolicy.METADATA_ONLY -> "元数据+进度"
    SyncPolicy.MANUAL_SELECTION -> "手动勾选"
}

/** One selectable book in manual-selection sync mode. */
data class SyncBookOption(
    val bookId: ULong,
    val title: String,
)

/** Result returned by a [SyncTransport.sync] session. */
data class SyncSessionResult(
    val affectedBookIds: List<ULong>,
    val conflicts: List<SyncConflictDto> = emptyList(),
    val notesChanged: Int = 0,
    val summary: String = "",
)

/**
 * Transport abstraction implemented by the Rust sync bridge (or an in-memory
 * fake in unit tests). Keeping the panel behind this interface lets the Compose
 * layer stay pure while still driving `apply_incremental_sync` on completion.
 */
interface SyncTransport {
    suspend fun discover(): List<SyncDevice>
    suspend fun pair(request: PairingRequest): SyncDevice
    suspend fun sync(
        device: SyncDevice,
        policy: SyncPolicy,
        selectedBookIds: List<ULong>,
    ): SyncSessionResult
    suspend fun resolveConflicts(
        device: SyncDevice,
        decisions: List<ConflictDecision>,
    ): List<ULong> = emptyList()
}

/** Production placeholder until the UniFFI sync bridge is wired. */
object UnavailableSyncTransport : SyncTransport {
    override suspend fun discover(): List<SyncDevice> = emptyList()

    override suspend fun pair(request: PairingRequest): SyncDevice =
        throw IllegalStateException("配对通道尚未就绪")

    override suspend fun sync(
        device: SyncDevice,
        policy: SyncPolicy,
        selectedBookIds: List<ULong>,
    ): SyncSessionResult = throw IllegalStateException("同步通道尚未就绪")
}

/** Observable state rendered by [SyncPanelSheet]. */
data class SyncPanelState(
    val localPairingCode: String = generateLocalPairingCode(),
    val pairedDevices: List<SyncDevice> = emptyList(),
    val discoveredDevices: List<SyncDevice> = emptyList(),
    val selectedDeviceId: String? = null,
    val policy: SyncPolicy = SyncPolicy.METADATA_ONLY,
    val manualSelection: Set<ULong> = emptySet(),
    val availableBooks: List<SyncBookOption> = emptyList(),
    val isDiscovering: Boolean = false,
    val isSyncing: Boolean = false,
    val syncState: String = "IDLE",
    val progress: Double = 0.0,
    val conflicts: List<SyncConflictDto> = emptyList(),
    val showPairing: Boolean = false,
    val showConflicts: Boolean = false,
    val pairingInProgress: Boolean = false,
    val pairingError: String? = null,
    val errorMessage: String? = null,
    val lastMessage: String? = null,
    val lastSyncedBookIds: List<ULong> = emptyList(),
    val lastNotesChanged: Int = 0,
) {
    val selectedDevice: SyncDevice?
        get() = pairedDevices.firstOrNull { it.deviceId == selectedDeviceId }

    val progressPercent: Int
        get() = (progress.coerceIn(0.0, 1.0) * 100.0).roundToInt()
}

/**
 * State holder for the sync panel, pairing flow, live progress and conflict
 * adjudication. On successful sync/resolution it invokes
 * `apply_incremental_sync(affectedBookIds)` so only the impacted 3D spines
 * refresh, then notifies [onSyncApplied] so the host can reload Room.
 */
class SyncPanelController(
    private val transport: SyncTransport = UnavailableSyncTransport,
    private val runtime: VplibRuntimeInterface? = null,
    private val scope: CoroutineScope,
    private val onSyncApplied: (List<ULong>) -> Unit = {},
) {
    private val _state = MutableStateFlow(SyncPanelState())
    val state: StateFlow<SyncPanelState> = _state.asStateFlow()
    private var syncJob: Job? = null

    /** Pushes the current Room book list so manual-selection mode can show it. */
    fun updateAvailableBooks(books: List<SyncBookOption>) {
        _state.update { current ->
            val validIds = books.map { it.bookId }.toSet()
            current.copy(
                availableBooks = books,
                manualSelection = current.manualSelection.filter { it in validIds }.toSet(),
            )
        }
    }

    /** Reflects Rust `on_sync_state_changed(state, progress)` callbacks live. */
    fun onSyncStateChanged(state: String, progress: Double) {
        _state.update { current ->
            val normalized = if (progress.isFinite()) progress.coerceIn(0.0, 1.0) else 0.0
            val done = state.equals("COMPLETED", ignoreCase = true) ||
                state.equals("DONE", ignoreCase = true)
            current.copy(
                syncState = state.ifBlank { current.syncState },
                progress = if (done) 1.0 else normalized,
            )
        }
    }

    fun openPairing() {
        _state.update { it.copy(showPairing = true, pairingError = null) }
    }

    fun dismissPairing() {
        _state.update { it.copy(showPairing = false, pairingError = null, pairingInProgress = false) }
    }

    fun dismissConflicts() {
        _state.update { it.copy(showConflicts = false) }
    }

    fun openConflicts() {
        if (_state.value.conflicts.isNotEmpty()) {
            _state.update { it.copy(showConflicts = true) }
        }
    }

    fun selectDevice(deviceId: String) {
        _state.update { current ->
            if (current.pairedDevices.none { it.deviceId == deviceId }) current
            else current.copy(selectedDeviceId = deviceId, errorMessage = null)
        }
    }

    fun selectPolicy(policy: SyncPolicy) {
        _state.update { it.copy(policy = policy, errorMessage = null) }
    }

    fun toggleManualBook(bookId: ULong) {
        _state.update { current ->
            val next = if (bookId in current.manualSelection) {
                current.manualSelection - bookId
            } else {
                current.manualSelection + bookId
            }
            current.copy(manualSelection = next, errorMessage = null)
        }
    }

    fun clearError() {
        _state.update { it.copy(errorMessage = null) }
    }

    /** Runs LAN device discovery through the transport. */
    fun discover() {
        if (_state.value.isDiscovering) return
        _state.update { it.copy(isDiscovering = true, errorMessage = null) }
        scope.launch {
            try {
                val found = transport.discover()
                _state.update { current ->
                    val pairedIds = current.pairedDevices.map { it.deviceId }.toSet()
                    current.copy(
                        isDiscovering = false,
                        discoveredDevices = found.filterNot { it.deviceId in pairedIds },
                    )
                }
            } catch (t: Throwable) {
                if (t is CancellationException) throw t
                _state.update {
                    it.copy(isDiscovering = false, errorMessage = t.message ?: "设备发现失败")
                }
            }
        }
    }

    /** Pairs via QR payload or a 6-digit code against a discovered device. */
    fun pair(request: PairingRequest) {
        if (_state.value.pairingInProgress) return
        if (request is PairingRequest.Code && !isValidPairingCode(request.code)) {
            _state.update { it.copy(pairingError = "请输入 6 位数字配对码") }
            return
        }
        _state.update { it.copy(pairingInProgress = true, pairingError = null) }
        scope.launch {
            try {
                val device = transport.pair(request).copy(trusted = true, online = true)
                _state.update { current ->
                    val paired = current.pairedDevices.filterNot { it.deviceId == device.deviceId } + device
                    current.copy(
                        pairedDevices = paired,
                        discoveredDevices = current.discoveredDevices.filterNot {
                            it.deviceId == device.deviceId
                        },
                        selectedDeviceId = current.selectedDeviceId ?: device.deviceId,
                        showPairing = false,
                        pairingInProgress = false,
                        pairingError = null,
                        errorMessage = null,
                    )
                }
            } catch (t: Throwable) {
                if (t is CancellationException) throw t
                _state.update {
                    it.copy(
                        pairingInProgress = false,
                        pairingError = t.message ?: "配对失败",
                    )
                }
            }
        }
    }

    /** Starts a sync with the selected device and current policy. */
    fun startSync() {
        val current = _state.value
        if (current.isSyncing) return
        val device = current.selectedDevice
        if (device == null) {
            _state.update { it.copy(errorMessage = "请先配对并选择一台设备") }
            return
        }
        if (current.policy == SyncPolicy.MANUAL_SELECTION && current.manualSelection.isEmpty()) {
            _state.update { it.copy(errorMessage = "手动勾选模式请至少选择一本书") }
            return
        }
        val selectedIds = if (current.policy == SyncPolicy.MANUAL_SELECTION) {
            current.manualSelection.toList()
        } else {
            emptyList()
        }
        syncJob?.cancel()
        _state.update {
            it.copy(
                isSyncing = true,
                syncState = "CONNECTING",
                progress = 0.0,
                errorMessage = null,
                lastMessage = null,
                conflicts = emptyList(),
                showConflicts = false,
            )
        }
        syncJob = scope.launch {
            try {
                val result = transport.sync(device, current.policy, selectedIds)
                _state.update {
                    it.copy(
                        isSyncing = false,
                        syncState = "COMPLETED",
                        progress = 1.0,
                        conflicts = result.conflicts,
                        showConflicts = result.conflicts.isNotEmpty(),
                        lastSyncedBookIds = result.affectedBookIds,
                        lastNotesChanged = result.notesChanged,
                        lastMessage = result.summary.ifBlank {
                            "同步完成：${result.affectedBookIds.size} 本书，${result.notesChanged} 条笔记"
                        },
                    )
                }
                applyIncremental(result.affectedBookIds)
            } catch (cancel: CancellationException) {
                _state.update {
                    it.copy(
                        isSyncing = false,
                        syncState = "CANCELLED",
                        lastMessage = "同步已暂停，已接收的分块进度已保留",
                    )
                }
                throw cancel
            } catch (t: Throwable) {
                _state.update {
                    it.copy(
                        isSyncing = false,
                        syncState = "ERROR",
                        errorMessage = t.message ?: "同步失败",
                    )
                }
            }
        }
    }

    /** Pauses the active sync without discarding resumable state. */
    fun cancelSync() {
        syncJob?.cancel()
    }

    /** Applies the user's per-conflict choices and refreshes impacted spines. */
    fun applyConflictDecisions(decisions: List<ConflictDecision>) {
        val current = _state.value
        val device = current.selectedDevice
        if (device == null || decisions.size != current.conflicts.size) {
            _state.update { it.copy(errorMessage = "请先为每个冲突选择保留版本") }
            return
        }
        _state.update { it.copy(isSyncing = true, syncState = "MERGING", errorMessage = null) }
        scope.launch {
            try {
                val affected = transport.resolveConflicts(device, decisions)
                _state.update {
                    it.copy(
                        isSyncing = false,
                        syncState = "COMPLETED",
                        progress = 1.0,
                        conflicts = emptyList(),
                        showConflicts = false,
                        lastSyncedBookIds = affected,
                        lastMessage = "冲突已裁决并完成合并",
                    )
                }
                applyIncremental(affected)
            } catch (t: Throwable) {
                if (t is CancellationException) throw t
                _state.update {
                    it.copy(
                        isSyncing = false,
                        syncState = "ERROR",
                        errorMessage = t.message ?: "冲突合并失败",
                    )
                }
            }
        }
    }

    private fun applyIncremental(bookIds: List<ULong>) {
        if (bookIds.isEmpty()) return
        runCatching { runtime?.applyIncrementalSync(bookIds) }
        onSyncApplied(bookIds)
    }
}

private fun syncStateLabel(state: String): String = when (state.uppercase()) {
    "IDLE" -> "待机"
    "CONNECTING" -> "连接中"
    "SYNCING", "TRANSFER" -> "正在同步"
    "MERGING" -> "合并冲突"
    "COMPLETED", "DONE" -> "同步完成"
    "CANCELLED" -> "已暂停"
    "ERROR" -> "同步失败"
    else -> state
}

/**
 * Full sync bottom sheet: paired devices, discovery / QR pairing entry,
 * three contract sync policies, manual book picking, live progress and
 * conflict adjudication entry. Stateless so hosts (and tests) can drive it
 * from a [SyncPanelController] or a fixed [SyncPanelState].
 */
@Composable
fun SyncPanelSheet(
    state: SyncPanelState,
    onDismiss: () -> Unit,
    onSelectDevice: (String) -> Unit,
    onDiscover: () -> Unit,
    onOpenPairing: () -> Unit,
    onPolicySelected: (SyncPolicy) -> Unit,
    onToggleManualBook: (ULong) -> Unit,
    onStartSync: () -> Unit,
    onCancelSync: () -> Unit,
    onOpenConflicts: () -> Unit,
    modifier: Modifier = Modifier,
) {
    Box(modifier = modifier.fillMaxSize()) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .background(Color.Black.copy(alpha = 0.35f))
                .clickable(onClick = onDismiss)
                .testTag("sync_panel_scrim"),
        )
        Surface(
            modifier = Modifier
                .align(Alignment.BottomCenter)
                .fillMaxWidth()
                .heightIn(max = 680.dp)
                .testTag("sync_panel_sheet"),
            shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
            tonalElevation = 6.dp,
            shadowElevation = 10.dp,
        ) {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .verticalScroll(rememberScrollState())
                    .padding(horizontal = 16.dp, vertical = 12.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(
                    modifier = Modifier.fillMaxWidth(),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    Column(modifier = Modifier.weight(1f)) {
                        Text(
                            text = "设备同步",
                            style = MaterialTheme.typography.titleLarge,
                            fontWeight = FontWeight.SemiBold,
                        )
                        Text(
                            text = "局域网 QUIC 加密直连 · 增量日志 + 断点续传",
                            style = MaterialTheme.typography.labelMedium,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    TextButton(
                        onClick = onOpenPairing,
                        modifier = Modifier.testTag("sync_pair_button"),
                    ) {
                        Text("配对设备")
                    }
                    TextButton(
                        onClick = onDismiss,
                        modifier = Modifier.testTag("sync_panel_close"),
                    ) {
                        Text("关闭")
                    }
                }

                if (state.localPairingCode.isNotBlank()) {
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer,
                    ) {
                        Row(
                            modifier = Modifier
                                .fillMaxWidth()
                                .padding(horizontal = 12.dp, vertical = 8.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = "本机配对码",
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                            )
                            Text(
                                text = state.localPairingCode,
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.Bold,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                                modifier = Modifier.testTag("sync_local_pairing_code"),
                            )
                        }
                    }
                }

                // ---- Paired devices ----
                Text(
                    text = "已配对设备",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                if (state.pairedDevices.isEmpty()) {
                    Text(
                        text = "暂无配对设备，点击“配对设备”扫码或输入 6 位配对码",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.testTag("sync_paired_empty"),
                    )
                } else {
                    Column(
                        modifier = Modifier.testTag("sync_paired_devices"),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        state.pairedDevices.forEach { device ->
                            val selected = device.deviceId == state.selectedDeviceId
                            Surface(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { onSelectDevice(device.deviceId) }
                                    .testTag("sync_paired_device_${device.deviceId}"),
                                shape = RoundedCornerShape(12.dp),
                                color = if (selected) {
                                    MaterialTheme.colorScheme.primaryContainer
                                } else {
                                    MaterialTheme.colorScheme.surfaceVariant
                                },
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = device.displayName,
                                            style = MaterialTheme.typography.bodyMedium,
                                            fontWeight = FontWeight.Medium,
                                        )
                                        Text(
                                            text = "${device.ipAddress}:${device.port} · " +
                                                if (device.online) "在线" else "离线",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    if (selected) {
                                        Text(
                                            text = "当前",
                                            style = MaterialTheme.typography.labelMedium,
                                            color = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier.testTag(
                                                "sync_device_selected_${device.deviceId}",
                                            ),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }

                // ---- Discovery / pairing ----
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedButton(
                        onClick = onDiscover,
                        enabled = !state.isDiscovering,
                        modifier = Modifier.testTag("sync_discover_button"),
                    ) {
                        Text(if (state.isDiscovering) "搜索中…" else "发现附近设备")
                    }
                    if (state.isDiscovering) {
                        CircularProgressIndicator(
                            modifier = Modifier
                                .height(20.dp)
                                .width(20.dp)
                                .testTag("sync_discovering"),
                            strokeWidth = 2.dp,
                        )
                    }
                }
                if (state.discoveredDevices.isNotEmpty()) {
                    Column(
                        modifier = Modifier.testTag("sync_discovered_devices"),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        state.discoveredDevices.forEach { device ->
                            Surface(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable(onClick = onOpenPairing)
                                    .testTag("sync_discovered_device_${device.deviceId}"),
                                shape = RoundedCornerShape(12.dp),
                                color = MaterialTheme.colorScheme.surfaceVariant,
                            ) {
                                Row(
                                    modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Column(modifier = Modifier.weight(1f)) {
                                        Text(
                                            text = device.displayName,
                                            style = MaterialTheme.typography.bodyMedium,
                                        )
                                        Text(
                                            text = "${device.ipAddress}:${device.port} · 未配对",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    Text(
                                        text = "输入配对码",
                                        style = MaterialTheme.typography.labelMedium,
                                        color = MaterialTheme.colorScheme.primary,
                                    )
                                }
                            }
                        }
                    }
                }

                Text(
                    text = "当前同步对象：" +
                        (state.selectedDevice?.displayName ?: "未选择"),
                    style = MaterialTheme.typography.bodySmall,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.testTag("sync_selected_device"),
                )

                // ---- Sync mode switches ----
                Text(
                    text = "同步模式",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                Column(verticalArrangement = Arrangement.spacedBy(6.dp)) {
                    SyncPolicy.entries.forEach { policy ->
                        val selected = state.policy == policy
                        val tag = when (policy) {
                            SyncPolicy.FULL_SYNC -> "sync_mode_full"
                            SyncPolicy.METADATA_ONLY -> "sync_mode_metadata"
                            SyncPolicy.MANUAL_SELECTION -> "sync_mode_manual"
                        }
                        val description = when (policy) {
                            SyncPolicy.FULL_SYNC -> "同步全部书籍元数据、阅读进度、笔记与文件分块"
                            SyncPolicy.METADATA_ONLY -> "仅同步进度、书签和划线笔记，不传电子书文件"
                            SyncPolicy.MANUAL_SELECTION -> "仅同步手动勾选的书籍"
                        }
                        Surface(
                            modifier = Modifier
                                .fillMaxWidth()
                                .clickable { onPolicySelected(policy) }
                                .testTag(tag),
                            shape = RoundedCornerShape(12.dp),
                            color = if (selected) {
                                MaterialTheme.colorScheme.secondaryContainer
                            } else {
                                MaterialTheme.colorScheme.surface
                            },
                            border = BorderStroke(
                                width = if (selected) 2.dp else 1.dp,
                                color = if (selected) {
                                    MaterialTheme.colorScheme.primary
                                } else {
                                    MaterialTheme.colorScheme.outlineVariant
                                },
                            ),
                        ) {
                            Row(
                                modifier = Modifier.padding(horizontal = 12.dp, vertical = 8.dp),
                                verticalAlignment = Alignment.CenterVertically,
                            ) {
                                Column(modifier = Modifier.weight(1f)) {
                                    Text(
                                        text = policy.displayLabel(),
                                        style = MaterialTheme.typography.bodyMedium,
                                        fontWeight = FontWeight.Medium,
                                    )
                                    Text(
                                        text = description,
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                                    )
                                }
                                if (selected) {
                                    Text(
                                        text = "已启用",
                                        style = MaterialTheme.typography.labelSmall,
                                        color = MaterialTheme.colorScheme.primary,
                                        modifier = Modifier.testTag("sync_mode_selected_${policy.name}"),
                                    )
                                }
                            }
                        }
                    }
                }

                if (state.policy == SyncPolicy.MANUAL_SELECTION) {
                    if (state.availableBooks.isEmpty()) {
                        Text(
                            text = "书库中暂无可同步的书",
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                            modifier = Modifier.testTag("sync_manual_empty"),
                        )
                    } else {
                        Column(
                            modifier = Modifier.testTag("sync_manual_books"),
                            verticalArrangement = Arrangement.spacedBy(4.dp),
                        ) {
                            state.availableBooks.forEach { option ->
                                val checked = option.bookId in state.manualSelection
                                Row(
                                    modifier = Modifier
                                        .fillMaxWidth()
                                        .clickable { onToggleManualBook(option.bookId) }
                                        .testTag("sync_manual_book_${option.bookId}"),
                                    verticalAlignment = Alignment.CenterVertically,
                                ) {
                                    Checkbox(
                                        checked = checked,
                                        onCheckedChange = { onToggleManualBook(option.bookId) },
                                        modifier = Modifier.testTag(
                                            "sync_manual_check_${option.bookId}",
                                        ),
                                    )
                                    Spacer(modifier = Modifier.width(6.dp))
                                    Text(
                                        text = option.title,
                                        style = MaterialTheme.typography.bodyMedium,
                                    )
                                }
                            }
                        }
                    }
                }

                // ---- Live progress ----
                if (state.isSyncing || state.progress > 0.0 || state.syncState != "IDLE") {
                    Column(
                        modifier = Modifier.testTag("sync_progress_section"),
                        verticalArrangement = Arrangement.spacedBy(4.dp),
                    ) {
                        LinearProgressIndicator(
                            progress = { state.progress.toFloat().coerceIn(0f, 1f) },
                            modifier = Modifier
                                .fillMaxWidth()
                                .testTag("sync_progress_bar"),
                        )
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            horizontalArrangement = Arrangement.SpaceBetween,
                        ) {
                            Text(
                                text = syncStateLabel(state.syncState),
                                style = MaterialTheme.typography.labelMedium,
                                modifier = Modifier.testTag("sync_status_text"),
                            )
                            Text(
                                text = "${state.progressPercent}%",
                                style = MaterialTheme.typography.labelMedium,
                                modifier = Modifier.testTag("sync_progress_text"),
                            )
                        }
                    }
                }

                state.lastMessage?.let { message ->
                    Text(
                        text = message,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.primary,
                        modifier = Modifier.testTag("sync_last_result"),
                    )
                }

                state.errorMessage?.let { message ->
                    Text(
                        text = message,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.testTag("sync_error_text"),
                    )
                }

                if (state.conflicts.isNotEmpty() && !state.showConflicts) {
                    OutlinedButton(
                        onClick = onOpenConflicts,
                        modifier = Modifier.testTag("sync_conflicts_button"),
                    ) {
                        Text("有 ${state.conflicts.size} 个进度冲突待裁决")
                    }
                }

                Row(
                    modifier = Modifier.fillMaxWidth(),
                    horizontalArrangement = Arrangement.spacedBy(10.dp),
                ) {
                    Button(
                        onClick = onStartSync,
                        enabled = !state.isSyncing && state.selectedDevice != null,
                        modifier = Modifier
                            .weight(1f)
                            .testTag("sync_start_button"),
                    ) {
                        Text(if (state.isSyncing) "同步中…" else "开始同步")
                    }
                    if (state.isSyncing) {
                        OutlinedButton(
                            onClick = onCancelSync,
                            modifier = Modifier.testTag("sync_cancel_button"),
                        ) {
                            Text("暂停同步")
                        }
                    }
                }
                Spacer(modifier = Modifier.height(4.dp))
            }
        }
    }
}

/**
 * Convenience host wiring a [SyncPanelController] to the panel, pairing dialog
 * and conflict dialog. Hosts (e.g. `LibraryViewModelHost`) mount this above the
 * 3D shelf surface and receive incremental refresh through the controller.
 */
@Composable
fun SyncPanelHost(
    controller: SyncPanelController,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    val state by controller.state.collectAsState()
    Box(modifier = modifier.fillMaxSize()) {
        SyncPanelSheet(
            state = state,
            onDismiss = onDismiss,
            onSelectDevice = controller::selectDevice,
            onDiscover = controller::discover,
            onOpenPairing = controller::openPairing,
            onPolicySelected = controller::selectPolicy,
            onToggleManualBook = controller::toggleManualBook,
            onStartSync = controller::startSync,
            onCancelSync = controller::cancelSync,
            onOpenConflicts = controller::openConflicts,
        )
        if (state.showPairing) {
            PairingDialog(
                discoveredDevices = state.discoveredDevices,
                localPairCode = state.localPairingCode,
                pairingInProgress = state.pairingInProgress,
                errorMessage = state.pairingError,
                onPairQr = { payload -> controller.pair(PairingRequest.Qr(payload)) },
                onPairCode = { device, code ->
                    controller.pair(PairingRequest.Code(device, code))
                },
                onDismiss = controller::dismissPairing,
            )
        }
        if (state.showConflicts && state.conflicts.isNotEmpty()) {
            ConflictResolveDialog(
                conflicts = state.conflicts,
                onApply = controller::applyConflictDecisions,
                onLater = controller::dismissConflicts,
            )
        }
    }
}

/** State helper used by tests to seed a demo paired device. */
internal fun SyncPanelState.withPairedDevice(device: SyncDevice): SyncPanelState = copy(
    pairedDevices = pairedDevices + device,
    selectedDeviceId = selectedDeviceId ?: device.deviceId,
)
