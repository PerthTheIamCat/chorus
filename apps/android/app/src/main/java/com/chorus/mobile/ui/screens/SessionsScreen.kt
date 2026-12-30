package com.chorus.mobile.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.PaddingValues
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.Spacer
import androidx.compose.foundation.layout.fillMaxSize
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.height
import androidx.compose.foundation.layout.heightIn
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.size
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.CircleShape
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.Close
import androidx.compose.material.icons.outlined.Inbox
import androidx.compose.material.icons.outlined.Search
import androidx.compose.material.icons.outlined.Settings
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.heading
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.chorus.mobile.core.SessionListOrganizer
import com.chorus.mobile.core.SessionSummary
import com.chorus.mobile.state.ConnectionStatus
import com.chorus.mobile.state.SessionsUiState
import com.chorus.mobile.ui.components.OfflineBanner
import com.chorus.mobile.ui.theme.LocalChorusColors

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun SessionsScreen(
    state: SessionsUiState,
    connectionStatus: ConnectionStatus,
    onSearchQueryChanged: (String) -> Unit,
    onRefresh: () -> Unit,
    onRetry: () -> Unit,
    onSessionClick: (String) -> Unit,
    onOpenSettings: () -> Unit,
) {
    var searchVisible by rememberSaveable { mutableStateOf(state.searchQuery.isNotBlank()) }
    val groups = remember(state.sessions, state.searchQuery) {
        SessionListOrganizer.organize(state.sessions, state.searchQuery)
    }
    val semanticColors = LocalChorusColors.current
    val nowMs = remember(state.sessions) { System.currentTimeMillis() }

    Scaffold(
        topBar = {
            TopAppBar(
                title = {
                    Column {
                        Text(
                            text = "Chorus",
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                        )
                        Row(
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(6.dp),
                        ) {
                            val dotColor = when (connectionStatus) {
                                ConnectionStatus.CONNECTED -> semanticColors.connectedDot
                                ConnectionStatus.CONNECTING,
                                ConnectionStatus.RECONNECTING -> semanticColors.runningDot
                                ConnectionStatus.OFFLINE -> MaterialTheme.colorScheme.error
                            }
                            Box(
                                modifier = Modifier
                                    .size(8.dp)
                                    .clip(CircleShape)
                                    .background(dotColor),
                            )
                            val subtitle = buildString {
                                if (state.machineName.isNotBlank()) {
                                    append(state.machineName)
                                } else {
                                    append("Mac")
                                }
                                append(" · ")
                                append(
                                    when (connectionStatus) {
                                        ConnectionStatus.CONNECTED -> "เชื่อมต่ออยู่"
                                        ConnectionStatus.CONNECTING -> "กำลังเชื่อมต่อ"
                                        ConnectionStatus.RECONNECTING -> "กำลังเชื่อมต่อใหม่"
                                        ConnectionStatus.OFFLINE -> "ติดต่อ Mac ไม่ได้"
                                    }
                                )
                            }
                            Text(
                                text = subtitle,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                maxLines = 1,
                                overflow = TextOverflow.Ellipsis,
                            )
                        }
                    }
                },
                actions = {
                    IconButton(
                        onClick = {
                            if (searchVisible) {
                                onSearchQueryChanged("")
                            }
                            searchVisible = !searchVisible
                        },
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics {
                                contentDescription = if (searchVisible) "ปิดการค้นหา" else "ค้นหาเซสชัน"
                            },
                    ) {
                        Icon(
                            imageVector = if (searchVisible) Icons.Outlined.Close else Icons.Outlined.Search,
                            contentDescription = null,
                        )
                    }
                    IconButton(
                        onClick = onOpenSettings,
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics { contentDescription = "การตั้งค่า" },
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Settings,
                            contentDescription = null,
                        )
                    }
                },
            )
        },
    ) { innerPadding ->
        Column(
            modifier = Modifier
                .fillMaxSize()
                .padding(innerPadding),
        ) {
            if (state.errorBanner != null) {
                OfflineBanner(
                    message = state.errorBanner,
                    onRetry = onRetry,
                )
            }

            if (searchVisible) {
                OutlinedTextField(
                    value = state.searchQuery,
                    onValueChange = onSearchQueryChanged,
                    placeholder = { Text("ค้นหาเซสชัน โปรเจกต์ หรือเอเจนต์") },
                    singleLine = true,
                    leadingIcon = {
                        Icon(imageVector = Icons.Outlined.Search, contentDescription = null)
                    },
                    trailingIcon = {
                        if (state.searchQuery.isNotEmpty()) {
                            IconButton(
                                onClick = { onSearchQueryChanged("") },
                                modifier = Modifier
                                    .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                                    .semantics { contentDescription = "ล้างคำค้นหา" },
                            ) {
                                Icon(imageVector = Icons.Outlined.Close, contentDescription = null)
                            }
                        }
                    },
                    shape = RoundedCornerShape(14.dp),
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(horizontal = 16.dp, vertical = 8.dp),
                )
            }

            PullToRefreshBox(
                isRefreshing = state.isRefreshing,
                onRefresh = onRefresh,
                modifier = Modifier.fillMaxSize(),
            ) {
                when {
                    state.isLoading && state.sessions.isEmpty() -> {
                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.semantics { contentDescription = "กำลังโหลดเซสชัน" },
                            )
                        }
                    }
                    groups.isEmpty() -> {
                        EmptySessionsState(
                            hasSearchQuery = state.searchQuery.isNotBlank(),
                        )
                    }
                    else -> {
                        LazyColumn(
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(
                                start = 16.dp,
                                end = 16.dp,
                                top = 8.dp,
                                bottom = 24.dp,
                            ),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            for (group in groups) {
                                item(key = "header-${group.project}") {
                                    ProjectGroupHeader(
                                        project = group.project,
                                        waitingCount = group.sessions.count { it.isWaiting },
                                    )
                                }
                                items(
                                    items = group.sessions,
                                    key = { it.id },
                                ) { session ->
                                    SessionRowCard(
                                        session = session,
                                        relativeTime = SessionListOrganizer.formatRelativeTimeThai(
                                            session.updatedAt,
                                            nowMs,
                                        ),
                                        onClick = { onSessionClick(session.id) },
                                    )
                                }
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun ProjectGroupHeader(
    project: String,
    waitingCount: Int,
) {
    Row(
        modifier = Modifier
            .fillMaxWidth()
            .padding(top = 8.dp, bottom = 2.dp)
            .semantics { heading() },
        verticalAlignment = Alignment.CenterVertically,
        horizontalArrangement = Arrangement.SpaceBetween,
    ) {
        Text(
            text = project,
            style = MaterialTheme.typography.titleSmall,
            color = MaterialTheme.colorScheme.primary,
            fontWeight = FontWeight.SemiBold,
        )
        if (waitingCount > 0) {
            Text(
                text = "รอคำตอบ $waitingCount",
                style = MaterialTheme.typography.labelMedium,
                color = LocalChorusColors.current.onWaitingContainer,
            )
        }
    }
}

@Composable
private fun SessionRowCard(
    session: SessionSummary,
    relativeTime: String,
    onClick: () -> Unit,
) {
    val semanticColors = LocalChorusColors.current
    val statusText = SessionListOrganizer.statusLabelThai(session.status)
    val rowDescription = buildString {
        append(session.title.ifBlank { session.id })
        append(", เอเจนต์ ")
        append(session.agent.ifBlank { "ไม่ระบุ" })
        append(", สถานะ ")
        append(statusText)
        if (relativeTime.isNotBlank()) {
            append(", ")
            append(relativeTime)
        }
        if (session.preview.isNotBlank()) {
            append(", ")
            append(session.preview)
        }
    }

    Surface(
        shape = RoundedCornerShape(16.dp),
        tonalElevation = if (session.isWaiting) 4.dp else 1.dp,
        color = if (session.isWaiting) {
            MaterialTheme.colorScheme.surfaceContainerHigh
        } else {
            MaterialTheme.colorScheme.surfaceContainerLow
        },
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 64.dp)
            .clip(RoundedCornerShape(16.dp))
            .clickable(onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = rowDescription
            },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(6.dp),
        ) {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.SpaceBetween,
                verticalAlignment = Alignment.Top,
            ) {
                Text(
                    text = session.title.ifBlank { session.id },
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                    modifier = Modifier.weight(1f),
                )
                if (session.isWaiting) {
                    Spacer(modifier = Modifier.size(8.dp))
                    Surface(
                        color = semanticColors.waitingContainer,
                        contentColor = semanticColors.onWaitingContainer,
                        shape = RoundedCornerShape(999.dp),
                    ) {
                        Text(
                            text = statusText,
                            style = MaterialTheme.typography.labelMedium,
                            fontWeight = FontWeight.SemiBold,
                            modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                        )
                    }
                }
            }

            if (session.preview.isNotBlank()) {
                Text(
                    text = session.preview,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
            }

            Row(
                modifier = Modifier.fillMaxWidth(),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Row(
                    verticalAlignment = Alignment.CenterVertically,
                    horizontalArrangement = Arrangement.spacedBy(6.dp),
                    modifier = Modifier.weight(1f),
                ) {
                    val dotColor = when {
                        session.isWaiting -> semanticColors.onWaitingContainer
                        session.isRunning -> semanticColors.runningDot
                        else -> semanticColors.idleDot
                    }
                    Box(
                        modifier = Modifier
                            .size(8.dp)
                            .clip(CircleShape)
                            .background(dotColor),
                    )
                    val meta = buildString {
                        append(session.agent.ifBlank { "agent" })
                        if (session.model.isNotBlank()) {
                            append(" · ")
                            append(session.model)
                        }
                        if (!session.isWaiting) {
                            append(" · ")
                            append(statusText)
                        }
                    }
                    Text(
                        text = meta,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
                }

                if (relativeTime.isNotBlank()) {
                    Text(
                        text = relativeTime,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
        }
    }
}

@Composable
private fun EmptySessionsState(hasSearchQuery: Boolean) {
    Column(
        modifier = Modifier
            .fillMaxSize()
            .verticalScroll(rememberScrollState())
            .padding(32.dp),
        verticalArrangement = Arrangement.Center,
        horizontalAlignment = Alignment.CenterHorizontally,
    ) {
        Icon(
            imageVector = Icons.Outlined.Inbox,
            contentDescription = null,
            tint = MaterialTheme.colorScheme.onSurfaceVariant,
            modifier = Modifier.size(48.dp),
        )
        Spacer(modifier = Modifier.height(12.dp))
        Text(
            text = if (hasSearchQuery) "ไม่พบเซสชันที่ตรงกับคำค้นหา" else "ยังไม่มีเซสชันบน Mac",
            style = MaterialTheme.typography.titleMedium,
            fontWeight = FontWeight.SemiBold,
        )
        Spacer(modifier = Modifier.height(6.dp))
        Text(
            text = if (hasSearchQuery) {
                "ลองเปลี่ยนคำค้นหา หรือล้างช่องค้นหาเพื่อดูทั้งหมด"
            } else {
                "เริ่มเซสชันใหม่บน Chorus บน Mac แล้วปัดลงเพื่อรีเฟรช"
            },
            style = MaterialTheme.typography.bodyMedium,
            color = MaterialTheme.colorScheme.onSurfaceVariant,
        )
    }
}
