package com.chorus.mobile.ui.screens

import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.imePadding
import androidx.compose.foundation.layout.navigationBarsPadding
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.KeyboardActions
import androidx.compose.foundation.text.KeyboardOptions
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Computer
import androidx.compose.material.icons.outlined.ContentPaste
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.Info
import androidx.compose.material.icons.outlined.QrCodeScanner
import androidx.compose.material3.AlertDialog
import androidx.compose.material3.Button
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.input.ImeAction
import androidx.compose.ui.text.input.KeyboardType
import androidx.compose.ui.unit.dp
import com.chorus.mobile.state.KnockUiState
import com.chorus.mobile.state.PairUiState
import com.chorus.mobile.ui.components.QrScannerScreen

@Composable
fun PairScreen(
    state: PairUiState,
    onLinkChanged: (String) -> Unit,
    onDeviceNameChanged: (String) -> Unit,
    onSubmit: (String?) -> Unit,
    onMac: (String) -> Unit,
    onSame: () -> Unit,
    onCancel: () -> Unit,
) {
    var showScanner by rememberSaveable { mutableStateOf(false) }
    val clipboard = LocalClipboardManager.current

    if (showScanner) {
        QrScannerScreen(
            onScannedLink = { scanned ->
                showScanner = false
                onSubmit(scanned)
            },
            onClose = { showScanner = false },
        )
        return
    }

    state.knock?.let { KnockDialog(it, onSame, onCancel) }

    Scaffold { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding)
                .imePadding()
                .navigationBarsPadding()
                .verticalScroll(rememberScrollState())
                .padding(horizontal = 24.dp, vertical = 28.dp),
            verticalArrangement = Arrangement.spacedBy(20.dp),
        ) {
            Column(verticalArrangement = Arrangement.spacedBy(8.dp)) {
                Text(
                    text = "Chorus",
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.primary,
                    fontWeight = FontWeight.SemiBold,
                )
                Text(
                    text = "เชื่อมกับ Mac",
                    style = MaterialTheme.typography.headlineMedium,
                    fontWeight = FontWeight.Bold,
                    modifier = Modifier.semantics { heading() },
                )
                Text(
                    text = "เปิด Chorus บน Mac ที่ต่อ Wi-Fi เดียวกัน แล้วเปิดสวิตช์ที่ ตั้งค่า › มือถือ",
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            if (state.noticeMessage != null) {
                Surface(
                    color = MaterialTheme.colorScheme.secondaryContainer,
                    contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { liveRegion = LiveRegionMode.Polite },
                ) {
                    Row(
                        modifier = Modifier.padding(14.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.Top,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Info,
                            contentDescription = null,
                        )
                        Text(
                            text = state.noticeMessage,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }
            }

            if (state.macs.isEmpty()) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(12.dp),
                ) {
                    CircularProgressIndicator(modifier = Modifier.size(20.dp), strokeWidth = 2.dp)
                    Text("กำลังหา Mac ในเครือข่ายนี้", style = MaterialTheme.typography.bodyMedium)
                }
            }
            for (mac in state.macs) {
                Button(
                    onClick = { onMac(mac) },
                    enabled = !state.isSubmitting,
                    modifier = Modifier.fillMaxWidth().heightIn(min = 56.dp),
                    shape = RoundedCornerShape(16.dp),
                ) {
                    Icon(imageVector = Icons.Outlined.Computer, contentDescription = null)
                    Spacer(modifier = Modifier.width(10.dp))
                    Text(text = mac, style = MaterialTheme.typography.titleMedium, modifier = Modifier.weight(1f))
                }
            }

            Text(
                text = "หา Mac ไม่เจอ",
                style = MaterialTheme.typography.labelLarge,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
            OutlinedButton(
                onClick = { showScanner = true },
                enabled = !state.isSubmitting,
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 56.dp),
                shape = RoundedCornerShape(16.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.QrCodeScanner,
                    contentDescription = null,
                )
                Spacer(modifier = Modifier.width(10.dp))
                Text(
                    text = "สแกน QR บน Mac",
                    style = MaterialTheme.typography.titleMedium,
                )
            }

            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(12.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                HorizontalDivider(modifier = Modifier.weight(1f))
                Text(
                    text = "หรือวางลิงก์",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                HorizontalDivider(modifier = Modifier.weight(1f))
            }

            OutlinedTextField(
                value = state.linkInput,
                onValueChange = onLinkChanged,
                enabled = !state.isSubmitting,
                label = { Text("ลิงก์เชื่อมต่อ (chorus://pair?...)") },
                placeholder = { Text("chorus://pair?token=...&endpoint=http://...") },
                singleLine = false,
                maxLines = 4,
                trailingIcon = {
                    IconButton(
                        onClick = {
                            clipboard.getText()?.text?.let { pasted ->
                                onLinkChanged(pasted.trim())
                            }
                        },
                        enabled = !state.isSubmitting,
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics { contentDescription = "วางลิงก์จากคลิปบอร์ด" },
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ContentPaste,
                            contentDescription = null,
                        )
                    }
                },
                keyboardOptions = KeyboardOptions(
                    keyboardType = KeyboardType.Uri,
                    imeAction = ImeAction.Done,
                ),
                keyboardActions = KeyboardActions(
                    onDone = { onSubmit(null) },
                ),
                modifier = Modifier.fillMaxWidth(),
            )

            OutlinedTextField(
                value = state.deviceName,
                onValueChange = onDeviceNameChanged,
                enabled = !state.isSubmitting,
                label = { Text("ชื่ออุปกรณ์นี้") },
                singleLine = true,
                modifier = Modifier.fillMaxWidth(),
            )

            if (state.errorMessage != null) {
                Surface(
                    color = MaterialTheme.colorScheme.errorContainer,
                    contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .semantics { liveRegion = LiveRegionMode.Assertive },
                ) {
                    Row(
                        modifier = Modifier.padding(14.dp),
                        horizontalArrangement = Arrangement.spacedBy(12.dp),
                        verticalAlignment = Alignment.Top,
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ErrorOutline,
                            contentDescription = null,
                        )
                        Text(
                            text = state.errorMessage,
                            style = MaterialTheme.typography.bodyMedium,
                        )
                    }
                }
            }

            Button(
                onClick = { onSubmit(null) },
                enabled = !state.isSubmitting && state.linkInput.isNotBlank(),
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 52.dp),
                shape = RoundedCornerShape(14.dp),
            ) {
                if (state.isSubmitting) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(20.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onPrimary,
                    )
                    Spacer(modifier = Modifier.width(10.dp))
                    Text("กำลังเชื่อมต่อ...")
                } else {
                    Text("เชื่อมต่อกับ Mac")
                }
            }

            Spacer(modifier = Modifier.height(8.dp))
        }
    }
}

/** The digits, until both screens said yes: allowed there, and the same here. */
@Composable
private fun KnockDialog(knock: KnockUiState, onSame: () -> Unit, onCancel: () -> Unit) {
    AlertDialog(
        // Only the buttons: a stray tap outside must not end it.
        onDismissRequest = {},
        title = { Text(knock.mac) },
        text = {
            Column(verticalArrangement = Arrangement.spacedBy(14.dp)) {
                val digits = knock.digits
                if (digits == null) {
                    Text("กำลังติดต่อ Mac")
                } else {
                    Text(
                        text = "${digits.take(3)} ${digits.drop(3)}",
                        style = MaterialTheme.typography.displaySmall,
                        fontWeight = FontWeight.SemiBold,
                        color = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.semantics { contentDescription = digits.toList().joinToString(" ") },
                    )
                    Text(
                        if (knock.same) "รอกดอนุญาตบน Mac"
                        else "ดูเลขบนจอ Mac ถ้าตรงกัน กดอนุญาตที่ Mac แล้วกดปุ่มด้านล่าง",
                    )
                }
            }
        },
        confirmButton = {
            Button(onClick = onSame, enabled = knock.digits != null && !knock.same) { Text("เลขตรงกัน") }
        },
        dismissButton = { TextButton(onClick = onCancel) { Text("ยกเลิก") } },
    )
}
