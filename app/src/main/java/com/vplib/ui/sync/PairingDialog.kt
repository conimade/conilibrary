package com.vplib.ui.sync

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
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
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.testTag
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.unit.dp

/**
 * Parsed pairing payload matching Rust `PairingQrPayload`
 * (T27 `udp_fallback.rs`): `IP:Port + certFp + pairCode`.
 */
data class PairingPayload(
    val ipAddress: String,
    val port: Int,
    val certFp: String,
    val pairCode: String,
) {
    /** Canonical QR URI: `vplib://pair?ip=..&port=..&certFp=..&pairCode=..`. */
    fun toQrString(): String =
        "vplib://pair?ip=${ipAddress.trim()}&port=$port&certFp=${certFp.trim()}&pairCode=${pairCode.trim()}"
}

/** Pairing submission from [PairingDialog]: either a scanned QR or a 6-digit code. */
sealed interface PairingRequest {
    data class Qr(val payload: PairingPayload) : PairingRequest
    data class Code(val device: SyncDevice, val code: String) : PairingRequest
}

/** True when [code] is exactly six ASCII digits (AGENTS pairing contract). */
fun isValidPairingCode(code: String): Boolean =
    code.length == 6 && code.all { it in '0'..'9' }

private fun isValidIpLiteral(raw: String): Boolean {
    val ip = raw.trim()
    if (ip.isEmpty()) return false
    if (ip.contains(':')) {
        // IPv6 literal: must contain at least two colons and only hex/colon/dot
        return ip.count { it == ':' } >= 2 &&
            ip.all { it.isDigit() || it in 'a'..'f' || it in 'A'..'F' || it == ':' || it == '.' }
    }
    val parts = ip.split('.')
    if (parts.size != 4) return false
    return parts.all { part ->
        part.isNotEmpty() && part.length <= 3 && part.all { it.isDigit() } &&
            part.toIntOrNull()?.let { it in 0..255 } == true
    }
}

private fun decodeQueryValue(raw: String): String = raw.trim()

/**
 * Parses a scanned QR pairing string, mirroring Rust `parse_pairing_qr`.
 *
 * Accepted formats:
 * - `vplib://pair?ip=192.168.1.20&port=47890&certFp=abc&pairCode=123456`
 * - `vplib://192.168.1.20:47890?certFp=abc&pairCode=123456`
 * - `192.168.1.20:47890|certFp|pairCode` (also `;` or whitespace separated)
 *
 * Query keys are matched case-insensitively; `certFp`/`cert_fp`/`fp` and
 * `pairCode`/`pair_code`/`code` are accepted aliases.
 */
fun parsePairingQr(input: String): Result<PairingPayload> {
    val trimmed = input.trim()
    if (trimmed.isEmpty()) {
        return Result.failure(IllegalArgumentException("配对信息不能为空"))
    }

    val lower = trimmed.lowercase()
    if (lower.startsWith("vplib://")) {
        return parseUriPairing(trimmed.substring("vplib://".length))
    }

    // Delimited `IP:Port|certFp|pairCode` form.
    val parts = trimmed.split('|', ';').map { it.trim() }.filter { it.isNotEmpty() }
    val split = if (parts.size >= 3) {
        parts
    } else {
        trimmed.split(Regex("\\s+")).filter { it.isNotEmpty() }
    }
    if (split.size >= 3) {
        val endpoint = parseHostPort(split[0])
            ?: return Result.failure(IllegalArgumentException("无法解析配对地址: ${split[0]}"))
        return validatePayload(endpoint.first, endpoint.second, split[1], split[2])
    }
    return Result.failure(IllegalArgumentException("不支持的配对信息格式"))
}

private fun parseUriPairing(rest: String): Result<PairingPayload> {
    val queryIndex = rest.indexOf('?')
    if (queryIndex < 0) {
        return Result.failure(IllegalArgumentException("配对信息缺少参数"))
    }
    val authority = rest.substring(0, queryIndex).trim()
    val query = rest.substring(queryIndex + 1)
    val params = HashMap<String, String>()
    query.split('&').forEach { pair ->
        val eq = pair.indexOf('=')
        if (eq <= 0) return@forEach
        params[pair.substring(0, eq).trim().lowercase()] = decodeQueryValue(pair.substring(eq + 1))
    }
    fun pick(vararg keys: String): String? = keys.firstNotNullOfOrNull { key ->
        params[key]?.takeIf { it.isNotEmpty() }
    }

    val certFp = pick("certfp", "cert_fp", "fp")
    val pairCode = pick("paircode", "pair_code", "code")
    if (certFp == null || pairCode == null) {
        return Result.failure(IllegalArgumentException("配对信息缺少 certFp 或 pairCode"))
    }

    val hostFromQuery = pick("ip", "host")
    val portFromQuery = pick("port")?.toIntOrNull()
    if (hostFromQuery != null && portFromQuery != null) {
        return validatePayload(hostFromQuery, portFromQuery, certFp, pairCode)
    }

    val authorityLower = authority.lowercase()
    if (authorityLower != "pair" && authority.isNotEmpty()) {
        val endpoint = parseHostPort(authority)
            ?: return Result.failure(IllegalArgumentException("无法解析配对地址: $authority"))
        val port = portFromQuery ?: endpoint.second
        return validatePayload(endpoint.first, port, certFp, pairCode)
    }
    return Result.failure(IllegalArgumentException("配对信息缺少 IP 或端口"))
}

private fun parseHostPort(raw: String): Pair<String, Int>? {
    val value = raw.trim()
    if (value.isEmpty()) return null
    val colon = value.lastIndexOf(':')
    if (colon <= 0) return null
    val host = value.substring(0, colon).trim().removePrefix("[").removeSuffix("]")
    val port = value.substring(colon + 1).trim().toIntOrNull() ?: return null
    return host to port
}

private fun validatePayload(
    ip: String,
    port: Int,
    certFp: String,
    pairCode: String,
): Result<PairingPayload> {
    val cleanIp = ip.trim()
    val cleanFp = certFp.trim()
    val cleanCode = pairCode.trim()
    if (!isValidIpLiteral(cleanIp)) {
        return Result.failure(IllegalArgumentException("无效的 IP 地址: $ip"))
    }
    if (port !in 1..65535) {
        return Result.failure(IllegalArgumentException("端口必须在 1..65535 之间"))
    }
    if (cleanFp.isEmpty()) {
        return Result.failure(IllegalArgumentException("certFp 不能为空"))
    }
    if (cleanCode.isEmpty()) {
        return Result.failure(IllegalArgumentException("pairCode 不能为空"))
    }
    return Result.success(PairingPayload(cleanIp, port, cleanFp, cleanCode))
}

/**
 * Pairing dialog: establishes mutual trust either by scanning/pasting the peer
 * QR URI or by selecting a discovered device and entering its dynamic 6-digit
 * pairing code. `onScanQr` is a hook for the camera scanner; when omitted the
 * user can paste the QR payload into the text field directly.
 */
@Composable
fun PairingDialog(
    discoveredDevices: List<SyncDevice> = emptyList(),
    localPairCode: String? = null,
    pairingInProgress: Boolean = false,
    errorMessage: String? = null,
    onScanQr: (() -> String?)? = null,
    onPairQr: (PairingPayload) -> Unit,
    onPairCode: (SyncDevice, String) -> Unit,
    onDismiss: () -> Unit,
    modifier: Modifier = Modifier,
) {
    var qrText by remember { mutableStateOf("") }
    var qrError by remember { mutableStateOf<String?>(null) }
    var codeText by remember { mutableStateOf("") }
    var codeError by remember { mutableStateOf<String?>(null) }
    var selectedDeviceId by remember(discoveredDevices) {
        mutableStateOf(discoveredDevices.firstOrNull()?.deviceId)
    }

    Box(modifier = modifier.fillMaxSize()) {
        Box(
            modifier = Modifier
                .matchParentSize()
                .background(Color.Black.copy(alpha = 0.4f))
                .clickable(onClick = onDismiss)
                .testTag("pairing_dialog_scrim"),
        )
        Surface(
            modifier = Modifier
                .align(Alignment.Center)
                .padding(16.dp)
                .widthIn(max = 440.dp)
                .fillMaxWidth()
                .testTag("pairing_dialog"),
            shape = RoundedCornerShape(20.dp),
            tonalElevation = 8.dp,
            shadowElevation = 12.dp,
        ) {
            Column(
                modifier = Modifier
                    .verticalScroll(rememberScrollState())
                    .padding(16.dp),
                verticalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Row(verticalAlignment = Alignment.CenterVertically) {
                    Text(
                        text = "配对设备",
                        style = MaterialTheme.typography.titleLarge,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.weight(1f),
                    )
                    TextButton(
                        onClick = onDismiss,
                        modifier = Modifier.testTag("pairing_close_button"),
                    ) {
                        Text("关闭")
                    }
                }

                localPairCode?.let { code ->
                    Surface(
                        shape = RoundedCornerShape(12.dp),
                        color = MaterialTheme.colorScheme.secondaryContainer,
                    ) {
                        Column(modifier = Modifier.padding(12.dp)) {
                            Text(
                                text = "本机配对码",
                                style = MaterialTheme.typography.labelMedium,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                            )
                            Text(
                                text = code,
                                style = MaterialTheme.typography.headlineSmall,
                                fontWeight = FontWeight.Bold,
                                modifier = Modifier.testTag("pairing_local_code"),
                            )
                            Text(
                                text = "对方设备输入此 6 位动态码即可完成双向信任",
                                style = MaterialTheme.typography.labelSmall,
                                color = MaterialTheme.colorScheme.onSecondaryContainer,
                            )
                        }
                    }
                }

                Text(
                    text = "方式一：扫码 / 粘贴配对信息",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                OutlinedTextField(
                    value = qrText,
                    onValueChange = {
                        qrText = it
                        qrError = null
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("pairing_qr_input"),
                    singleLine = true,
                    label = { Text("vplib://pair?ip=...&port=...&certFp=...&pairCode=...") },
                )
                Row(
                    horizontalArrangement = Arrangement.spacedBy(8.dp),
                    verticalAlignment = Alignment.CenterVertically,
                ) {
                    OutlinedButton(
                        onClick = {
                            val scanned = onScanQr?.invoke()
                            if (!scanned.isNullOrBlank()) {
                                qrText = scanned
                                qrError = null
                            } else if (onScanQr == null) {
                                qrError = "当前设备未接入扫码器，请粘贴配对信息"
                            }
                        },
                        modifier = Modifier.testTag("pairing_scan_button"),
                    ) {
                        Text("扫码")
                    }
                    Button(
                        onClick = {
                            val parsed = parsePairingQr(qrText)
                            parsed.fold(
                                onSuccess = { payload ->
                                    qrError = null
                                    onPairQr(payload)
                                },
                                onFailure = { err ->
                                    qrError = err.message ?: "配对信息格式错误"
                                },
                            )
                        },
                        enabled = !pairingInProgress,
                        modifier = Modifier.testTag("pairing_qr_submit"),
                    ) {
                        if (pairingInProgress) {
                            CircularProgressIndicator(
                                modifier = Modifier.widthIn(max = 18.dp),
                                strokeWidth = 2.dp,
                            )
                        } else {
                            Text("扫码配对")
                        }
                    }
                }
                (qrError ?: "").takeIf { it.isNotEmpty() }?.let { err ->
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.testTag("pairing_qr_error"),
                    )
                }

                HorizontalDivider()

                Text(
                    text = "方式二：输入 6 位配对码",
                    style = MaterialTheme.typography.titleSmall,
                    fontWeight = FontWeight.SemiBold,
                )
                if (discoveredDevices.isEmpty()) {
                    Text(
                        text = "未发现附近设备，请先在同步面板点击“发现附近设备”",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.testTag("pairing_discovered_empty"),
                    )
                } else {
                    Column(
                        modifier = Modifier.testTag("pairing_discovered_devices"),
                        verticalArrangement = Arrangement.spacedBy(6.dp),
                    ) {
                        discoveredDevices.forEach { device ->
                            val selected = device.deviceId == selectedDeviceId
                            Surface(
                                modifier = Modifier
                                    .fillMaxWidth()
                                    .clickable { selectedDeviceId = device.deviceId }
                                    .testTag("pairing_discovered_device_${device.deviceId}"),
                                shape = RoundedCornerShape(10.dp),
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
                                        )
                                        Text(
                                            text = "${device.ipAddress}:${device.port}",
                                            style = MaterialTheme.typography.labelSmall,
                                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                                        )
                                    }
                                    if (selected) {
                                        Text(
                                            text = "已选",
                                            style = MaterialTheme.typography.labelMedium,
                                            color = MaterialTheme.colorScheme.primary,
                                            modifier = Modifier.testTag(
                                                "pairing_device_selected_${device.deviceId}",
                                            ),
                                        )
                                    }
                                }
                            }
                        }
                    }
                }
                OutlinedTextField(
                    value = codeText,
                    onValueChange = { raw ->
                        codeText = raw.filter { it.isDigit() }.take(6)
                        codeError = null
                    },
                    modifier = Modifier
                        .fillMaxWidth()
                        .testTag("pairing_code_input"),
                    singleLine = true,
                    label = { Text("6 位动态配对码") },
                )
                Button(
                    onClick = {
                        val device = discoveredDevices.firstOrNull { it.deviceId == selectedDeviceId }
                        when {
                            device == null -> codeError = "请先选择要配对的附近设备"
                            !isValidPairingCode(codeText) -> codeError = "请输入 6 位数字配对码"
                            else -> {
                                codeError = null
                                onPairCode(device, codeText)
                            }
                        }
                    },
                    enabled = !pairingInProgress,
                    modifier = Modifier.testTag("pairing_code_confirm"),
                ) {
                    Text("确认配对")
                }
                (codeError ?: "").takeIf { it.isNotEmpty() }?.let { err ->
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.testTag("pairing_code_error"),
                    )
                }
                errorMessage?.takeIf { it.isNotBlank() }?.let { err ->
                    Text(
                        text = err,
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.error,
                        modifier = Modifier.testTag("pairing_error"),
                    )
                }
            }
        }
    }
}
