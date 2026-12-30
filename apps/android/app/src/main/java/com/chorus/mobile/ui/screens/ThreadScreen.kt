package com.chorus.mobile.ui.screens

import androidx.compose.animation.AnimatedVisibility
import androidx.compose.foundation.clickable
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.ExperimentalLayoutApi
import androidx.compose.foundation.layout.FlowRow
import androidx.compose.foundation.layout.PaddingValues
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
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.lazy.rememberLazyListState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.automirrored.outlined.Send
import androidx.compose.material.icons.outlined.ArrowDownward
import androidx.compose.material.icons.outlined.Build
import androidx.compose.material.icons.outlined.CheckCircle
import androidx.compose.material.icons.outlined.Difference
import androidx.compose.material.icons.outlined.ErrorOutline
import androidx.compose.material.icons.outlined.ExpandLess
import androidx.compose.material.icons.outlined.ExpandMore
import androidx.compose.material.icons.outlined.Lock
import androidx.compose.material.icons.outlined.Schedule
import androidx.compose.material.icons.outlined.Stop
import androidx.compose.material3.Button
import androidx.compose.material3.ButtonDefaults
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.FilledTonalButton
import androidx.compose.material3.HorizontalDivider
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.OutlinedButton
import androidx.compose.material3.OutlinedTextField
import androidx.compose.material3.Scaffold
import androidx.compose.material3.SmallFloatingActionButton
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TextButton
import androidx.compose.material3.TopAppBar
import androidx.compose.runtime.Composable
import androidx.compose.runtime.LaunchedEffect
import androidx.compose.runtime.derivedStateOf
import androidx.compose.runtime.getValue
import androidx.compose.runtime.mutableStateOf
import androidx.compose.runtime.remember
import androidx.compose.runtime.rememberCoroutineScope
import androidx.compose.runtime.saveable.rememberSaveable
import androidx.compose.runtime.setValue
import androidx.compose.runtime.snapshotFlow
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.semantics.LiveRegionMode
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.liveRegion
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.semantics.stateDescription
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextAlign
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.chorus.mobile.core.AskPrompt
import com.chorus.mobile.core.SessionListOrganizer
import com.chorus.mobile.core.ThreadDisplayItem
import com.chorus.mobile.core.ThreadMessage
import com.chorus.mobile.core.ThreadOrganizer
import com.chorus.mobile.state.ThreadUiState
import com.chorus.mobile.ui.components.MarkdownContent
import com.chorus.mobile.ui.components.OfflineBanner
import com.chorus.mobile.ui.theme.LocalChorusColors
import kotlinx.coroutines.launch

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ThreadScreen(
    state: ThreadUiState,
    onBack: () -> Unit,
    onOpenChanges: () -> Unit,
    onRetry: () -> Unit,
    onLoadOlder: () -> Unit,
    onComposerChanged: (String) -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
    onAnswerAsk: (String) -> Unit,
) {
    val displayItems = remember(state.messages) {
        ThreadOrganizer.groupMessages(state.messages)
    }
    val listState = rememberLazyListState()
    val coroutineScope = rememberCoroutineScope()

    // Item 0 is the newest, drawn at the bottom: the end of a growing reply
    // stays in view, and so does the end of the thread when the keyboard opens.
    val isAtBottom by remember {
        derivedStateOf { listState.firstVisibleItemIndex <= 1 }
    }
    val newest = displayItems.lastOrNull()
    val isEmpty = displayItems.isEmpty() && state.liveText == null

    // Where the person left the thread. Not `isAtBottom`: what arrives is put
    // below the item in view, so by then the end is already out of sight.
    var following by remember(state.sessionId) { mutableStateOf(true) }
    LaunchedEffect(state.sessionId) {
        snapshotFlow { listState.isScrollInProgress }.collect { moving -> if (!moving) following = isAtBottom }
    }
    LaunchedEffect(newest?.stableKey, state.liveText != null) {
        val mine = (newest as? ThreadDisplayItem.MessageItem)?.message?.kind == "user"
        if (following || mine) listState.scrollToItem(0)
    }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(
                        onClick = onBack,
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics { contentDescription = "กลับไปหน้ารายการเซสชัน" },
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                            contentDescription = null,
                        )
                    }
                },
                title = {
                    Column {
                        Text(
                            text = state.session?.title?.ifBlank { state.sessionId } ?: state.sessionId,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.titleMedium,
                        )
                        val session = state.session
                        if (session != null) {
                            val subtitle = buildString {
                                if (session.project.isNotBlank()) {
                                    append(session.project)
                                    append(" · ")
                                }
                                append(session.agent.ifBlank { "agent" })
                                append(" · ")
                                append(SessionListOrganizer.statusLabelThai(session.status))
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
                        onClick = onOpenChanges,
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics { contentDescription = "ดูไฟล์ที่เปลี่ยนแปลง" },
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.Difference,
                            contentDescription = null,
                        )
                    }
                },
            )
        },
        bottomBar = {
            Column(
                modifier = Modifier
                    .fillMaxWidth()
                    .imePadding()
                    .navigationBarsPadding(),
            ) {
                if (state.transientError != null) {
                    Surface(
                        color = MaterialTheme.colorScheme.errorContainer,
                        contentColor = MaterialTheme.colorScheme.onErrorContainer,
                        modifier = Modifier
                            .fillMaxWidth()
                            .semantics { liveRegion = LiveRegionMode.Assertive },
                    ) {
                        Text(
                            text = state.transientError,
                            style = MaterialTheme.typography.bodySmall,
                            modifier = Modifier.padding(horizontal = 16.dp, vertical = 8.dp),
                        )
                    }
                }

                if (state.ask != null) {
                    AskCard(
                        ask = state.ask,
                        isSubmitting = state.isAnsweringAsk,
                        onAnswer = onAnswerAsk,
                    )
                }

                if (state.isQueued) {
                    Text(
                        text = "เข้าคิวแล้ว จะส่งเมื่องานนี้จบ",
                        style = MaterialTheme.typography.bodySmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        modifier = Modifier.padding(horizontal = 16.dp, vertical = 6.dp),
                    )
                }

                ComposerBar(
                    text = state.composerText,
                    isRunning = state.session?.isRunning == true,
                    isSending = state.isSending,
                    isStopping = state.isStopping,
                    onTextChanged = onComposerChanged,
                    onSend = onSend,
                    onStop = onStop,
                )
            }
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

            Box(modifier = Modifier.fillMaxSize()) {
                when {
                    state.isLoading && state.messages.isEmpty() -> {
                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.semantics { contentDescription = "กำลังโหลดข้อความ" },
                            )
                        }
                    }
                    displayItems.isEmpty() && state.liveText == null -> {
                        Box(
                            modifier = Modifier
                                .fillMaxSize()
                                .padding(32.dp),
                            contentAlignment = Alignment.Center,
                        ) {
                            Text(
                                text = "ยังไม่มีข้อความในเซสชันนี้",
                                style = MaterialTheme.typography.bodyLarge,
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                            )
                        }
                    }
                    else -> {
                        LazyColumn(
                            state = listState,
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(
                                horizontal = 16.dp,
                                vertical = 12.dp,
                            ),
                            reverseLayout = true,
                            verticalArrangement = Arrangement.spacedBy(10.dp, Alignment.Top),
                        ) {
                            if (state.liveText != null) {
                                item(key = "live-reply") {
                                    LiveReplyBubble(
                                        agent = state.liveAgent.ifBlank { state.session?.agent.orEmpty() },
                                        text = state.liveText,
                                    )
                                }
                            }

                            items(
                                items = displayItems.asReversed(),
                                key = { it.stableKey },
                            ) { item ->
                                when (item) {
                                    is ThreadDisplayItem.ToolGroup -> {
                                        FoldedToolStepsRow(steps = item.steps)
                                    }
                                    is ThreadDisplayItem.MessageItem -> {
                                        MessageBubble(
                                            message = item.message,
                                            fallbackAgent = state.session?.agent.orEmpty(),
                                        )
                                    }
                                }
                            }

                            if (state.more) {
                                item(key = "load-older") {
                                    Box(
                                        modifier = Modifier.fillMaxWidth(),
                                        contentAlignment = Alignment.Center,
                                    ) {
                                        TextButton(
                                            onClick = onLoadOlder,
                                            enabled = !state.isLoadingOlder,
                                            modifier = Modifier.sizeIn(minWidth = 48.dp, minHeight = 48.dp),
                                        ) {
                                            if (state.isLoadingOlder) {
                                                CircularProgressIndicator(
                                                    modifier = Modifier.size(16.dp),
                                                    strokeWidth = 2.dp,
                                                )
                                                Spacer(modifier = Modifier.width(8.dp))
                                                Text("กำลังโหลดข้อความเก่า...")
                                            } else {
                                                Text("โหลดข้อความก่อนหน้า")
                                            }
                                        }
                                    }
                                }
                            }
                        }
                    }
                }

                // Jump to latest button when scrolled up
                if (!isAtBottom && !isEmpty) {
                    SmallFloatingActionButton(
                        onClick = {
                            coroutineScope.launch {
                                listState.animateScrollToItem(0)
                            }
                        },
                        modifier = Modifier
                            .align(Alignment.BottomEnd)
                            .padding(16.dp)
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics { contentDescription = "เลื่อนไปข้อความล่าสุด" },
                    ) {
                        Icon(
                            imageVector = Icons.Outlined.ArrowDownward,
                            contentDescription = null,
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun MessageBubble(
    message: ThreadMessage,
    fallbackAgent: String,
) {
    when (message.kind) {
        "user" -> {
            Row(
                modifier = Modifier.fillMaxWidth(),
                horizontalArrangement = Arrangement.End,
            ) {
                Surface(
                    color = MaterialTheme.colorScheme.primaryContainer,
                    contentColor = MaterialTheme.colorScheme.onPrimaryContainer,
                    shape = RoundedCornerShape(
                        topStart = 18.dp,
                        topEnd = 18.dp,
                        bottomStart = 18.dp,
                        bottomEnd = 4.dp,
                    ),
                    modifier = Modifier.widthIn(max = 320.dp),
                ) {
                    Text(
                        text = message.text,
                        style = MaterialTheme.typography.bodyLarge,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 10.dp),
                    )
                }
            }
        }
        "agent" -> {
            val agentName = message.agent?.ifBlank { fallbackAgent } ?: fallbackAgent.ifBlank { "เอเจนต์" }
            Column(
                modifier = Modifier.fillMaxWidth(),
                horizontalAlignment = Alignment.Start,
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = agentName,
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.primary,
                    fontWeight = FontWeight.SemiBold,
                    modifier = Modifier.padding(start = 4.dp),
                )
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerLow,
                    contentColor = MaterialTheme.colorScheme.onSurface,
                    shape = RoundedCornerShape(
                        topStart = 4.dp,
                        topEnd = 18.dp,
                        bottomStart = 18.dp,
                        bottomEnd = 18.dp,
                    ),
                    modifier = Modifier.fillMaxWidth(0.95f),
                ) {
                    MarkdownContent(
                        markdown = message.text,
                        textColor = MaterialTheme.colorScheme.onSurface,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                    )
                }
            }
        }
        "note" -> {
            Box(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(vertical = 4.dp),
                contentAlignment = Alignment.Center,
            ) {
                Surface(
                    color = MaterialTheme.colorScheme.surfaceContainerHigh,
                    shape = RoundedCornerShape(999.dp),
                ) {
                    Text(
                        text = message.text,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                        textAlign = TextAlign.Center,
                        modifier = Modifier.padding(horizontal = 14.dp, vertical = 6.dp),
                    )
                }
            }
        }
        else -> {
            // Unknown kind must be shown as plain text per docs/mobile/api.md
            Surface(
                color = MaterialTheme.colorScheme.surfaceContainerLow,
                shape = RoundedCornerShape(12.dp),
                modifier = Modifier.fillMaxWidth(),
            ) {
                Column(
                    modifier = Modifier.padding(12.dp),
                    verticalArrangement = Arrangement.spacedBy(2.dp),
                ) {
                    if (message.kind.isNotBlank()) {
                        Text(
                            text = message.kind,
                            style = MaterialTheme.typography.labelSmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                    Text(
                        text = message.text,
                        style = MaterialTheme.typography.bodyMedium,
                    )
                }
            }
        }
    }
}

@Composable
private fun FoldedToolStepsRow(
    steps: List<ThreadMessage>,
) {
    var expanded by rememberSaveable(steps.first().seq) { mutableStateOf(false) }
    val count = steps.size
    val summaryText = "ทำ $count ขั้นตอน"

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        shape = RoundedCornerShape(14.dp),
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .heightIn(min = 48.dp)
                    .clip(RoundedCornerShape(14.dp))
                    .clickable { expanded = !expanded }
                    .semantics {
                        contentDescription = summaryText
                        stateDescription = if (expanded) "ขยายดูรายละเอียดอยู่" else "ย่ออยู่ แตะเพื่อขยาย"
                    }
                    .padding(horizontal = 14.dp, vertical = 10.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(10.dp),
            ) {
                Icon(
                    imageVector = Icons.Outlined.Build,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.size(18.dp),
                )
                Text(
                    text = summaryText,
                    style = MaterialTheme.typography.labelLarge,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                    modifier = Modifier.weight(1f),
                )
                Icon(
                    imageVector = if (expanded) Icons.Outlined.ExpandLess else Icons.Outlined.ExpandMore,
                    contentDescription = null,
                    tint = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            AnimatedVisibility(visible = expanded) {
                Column(
                    modifier = Modifier
                        .fillMaxWidth()
                        .padding(start = 14.dp, end = 14.dp, bottom = 12.dp),
                    verticalArrangement = Arrangement.spacedBy(8.dp),
                ) {
                    HorizontalDivider()
                    for (step in steps) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            val stepStatus = step.status.orEmpty()
                            val (stepIcon, stepTint) = when (stepStatus) {
                                "failed" -> Icons.Outlined.ErrorOutline to MaterialTheme.colorScheme.error
                                "running" -> Icons.Outlined.Schedule to LocalChorusColors.current.runningDot
                                else -> Icons.Outlined.CheckCircle to LocalChorusColors.current.connectedDot
                            }
                            Icon(
                                imageVector = stepIcon,
                                contentDescription = null,
                                tint = stepTint,
                                modifier = Modifier.size(16.dp),
                            )
                            Text(
                                text = step.text,
                                style = MaterialTheme.typography.bodySmall,
                                color = MaterialTheme.colorScheme.onSurface,
                                modifier = Modifier.weight(1f),
                            )
                            if (stepStatus.isNotBlank()) {
                                val statusLabel = when (stepStatus) {
                                    "completed" -> "เสร็จแล้ว"
                                    "running" -> "กำลังทำ"
                                    "failed" -> "ล้มเหลว"
                                    else -> stepStatus
                                }
                                Text(
                                    text = statusLabel,
                                    style = MaterialTheme.typography.labelSmall,
                                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                                )
                            }
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun LiveReplyBubble(
    agent: String,
    text: String,
) {
    Column(
        modifier = Modifier
            .fillMaxWidth()
            .semantics { liveRegion = LiveRegionMode.Polite },
        horizontalAlignment = Alignment.Start,
        verticalArrangement = Arrangement.spacedBy(4.dp),
    ) {
        Row(
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
            modifier = Modifier.padding(start = 4.dp),
        ) {
            Text(
                text = agent.ifBlank { "เอเจนต์" },
                style = MaterialTheme.typography.labelMedium,
                color = MaterialTheme.colorScheme.primary,
                fontWeight = FontWeight.SemiBold,
            )
            Text(
                text = "กำลังตอบ...",
                style = MaterialTheme.typography.labelSmall,
                color = MaterialTheme.colorScheme.onSurfaceVariant,
            )
        }
        Surface(
            color = MaterialTheme.colorScheme.surfaceContainerLow,
            shape = RoundedCornerShape(
                topStart = 4.dp,
                topEnd = 18.dp,
                bottomStart = 18.dp,
                bottomEnd = 18.dp,
            ),
            modifier = Modifier.fillMaxWidth(0.95f),
        ) {
            MarkdownContent(
                markdown = text,
                modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
            )
        }
    }
}

@OptIn(ExperimentalLayoutApi::class)
@Composable
fun AskCard(
    ask: AskPrompt,
    isSubmitting: Boolean,
    onAnswer: (String) -> Unit,
) {
    val semanticColors = LocalChorusColors.current
    var otherText by rememberSaveable(ask.id) { mutableStateOf("") }

    Surface(
        color = MaterialTheme.colorScheme.surfaceContainerHigh,
        tonalElevation = 6.dp,
        shadowElevation = 4.dp,
        shape = RoundedCornerShape(topStart = 20.dp, topEnd = 20.dp),
        modifier = Modifier
            .fillMaxWidth()
            .semantics { liveRegion = LiveRegionMode.Assertive },
    ) {
        Column(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 16.dp, vertical = 14.dp),
            verticalArrangement = Arrangement.spacedBy(10.dp),
        ) {
            Row(
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.spacedBy(8.dp),
            ) {
                Surface(
                    color = semanticColors.waitingContainer,
                    contentColor = semanticColors.onWaitingContainer,
                    shape = RoundedCornerShape(999.dp),
                ) {
                    val kindLabel = when (ask.kind) {
                        "permission" -> "ขออนุญาต"
                        "question" -> "คำถามจากเอเจนต์"
                        "secret" -> "ต้องการข้อมูลลับ"
                        "" -> "รอคำตอบ"
                        else -> "ตอบที่ Mac"
                    }
                    Text(
                        text = kindLabel,
                        style = MaterialTheme.typography.labelMedium,
                        fontWeight = FontWeight.SemiBold,
                        modifier = Modifier.padding(horizontal = 10.dp, vertical = 4.dp),
                    )
                }
                if (ask.agent.isNotBlank()) {
                    Text(
                        text = ask.agent,
                        style = MaterialTheme.typography.labelMedium,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }

            if (ask.title.isNotBlank()) {
                Text(
                    text = ask.title,
                    style = MaterialTheme.typography.titleMedium,
                    fontWeight = FontWeight.SemiBold,
                )
            }
            if (ask.detail.isNotBlank()) {
                Text(
                    text = ask.detail,
                    style = MaterialTheme.typography.bodyMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
            }

            when (ask.kind) {
                "permission" -> {
                    FlowRow(
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                        verticalArrangement = Arrangement.spacedBy(8.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Button(
                            onClick = { onAnswer("once") },
                            enabled = !isSubmitting,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) {
                            Text("อนุญาตครั้งนี้")
                        }
                        FilledTonalButton(
                            onClick = { onAnswer("session") },
                            enabled = !isSubmitting,
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) {
                            Text("อนุญาตทั้งเซสชัน")
                        }
                        OutlinedButton(
                            onClick = { onAnswer("deny") },
                            enabled = !isSubmitting,
                            colors = ButtonDefaults.outlinedButtonColors(
                                contentColor = MaterialTheme.colorScheme.error,
                            ),
                            modifier = Modifier.heightIn(min = 48.dp),
                        ) {
                            Text("ปฏิเสธ")
                        }
                    }
                }
                "question" -> {
                    if (ask.options.isNotEmpty()) {
                        FlowRow(
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                            verticalArrangement = Arrangement.spacedBy(8.dp),
                            modifier = Modifier.fillMaxWidth(),
                        ) {
                            for (option in ask.options) {
                                FilledTonalButton(
                                    onClick = { onAnswer(option) },
                                    enabled = !isSubmitting,
                                    modifier = Modifier.heightIn(min = 48.dp),
                                ) {
                                    Text(option)
                                }
                            }
                        }
                    }
                    if (ask.allowOther) {
                        Row(
                            modifier = Modifier.fillMaxWidth(),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(8.dp),
                        ) {
                            OutlinedTextField(
                                value = otherText,
                                onValueChange = { otherText = it },
                                enabled = !isSubmitting,
                                placeholder = { Text("พิมพ์คำตอบอื่น...") },
                                singleLine = true,
                                modifier = Modifier.weight(1f),
                            )
                            Button(
                                onClick = {
                                    val answer = otherText.trim()
                                    if (answer.isNotEmpty()) {
                                        onAnswer(answer)
                                    }
                                },
                                enabled = !isSubmitting && otherText.isNotBlank(),
                                modifier = Modifier.heightIn(min = 48.dp),
                            ) {
                                Text("ตอบ")
                            }
                        }
                    }
                }
                "secret" -> {
                    // A secret is NEVER typed on the phone per docs/mobile/api.md.
                    Surface(
                        color = MaterialTheme.colorScheme.secondaryContainer,
                        contentColor = MaterialTheme.colorScheme.onSecondaryContainer,
                        shape = RoundedCornerShape(12.dp),
                        modifier = Modifier.fillMaxWidth(),
                    ) {
                        Row(
                            modifier = Modifier.padding(horizontal = 14.dp, vertical = 12.dp),
                            verticalAlignment = Alignment.CenterVertically,
                            horizontalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Lock,
                                contentDescription = null,
                            )
                            Text(
                                text = "ใส่ค่าที่ Mac",
                                style = MaterialTheme.typography.titleSmall,
                                fontWeight = FontWeight.SemiBold,
                            )
                        }
                    }
                }
                // Any other kind is answered on the Mac; the label says so.
                else -> Unit
            }
        }
    }
}

@Composable
private fun ComposerBar(
    text: String,
    isRunning: Boolean,
    isSending: Boolean,
    isStopping: Boolean,
    onTextChanged: (String) -> Unit,
    onSend: () -> Unit,
    onStop: () -> Unit,
) {
    Surface(
        tonalElevation = 3.dp,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 12.dp, vertical = 8.dp),
            verticalAlignment = Alignment.Bottom,
            horizontalArrangement = Arrangement.spacedBy(8.dp),
        ) {
            OutlinedTextField(
                value = text,
                onValueChange = onTextChanged,
                placeholder = { Text("พิมพ์ข้อความถึงเอเจนต์...") },
                maxLines = 5,
                shape = RoundedCornerShape(22.dp),
                modifier = Modifier.weight(1f),
            )

            if (isRunning) {
                FilledTonalButton(
                    onClick = onStop,
                    enabled = !isStopping,
                    colors = ButtonDefaults.filledTonalButtonColors(
                        containerColor = MaterialTheme.colorScheme.errorContainer,
                        contentColor = MaterialTheme.colorScheme.onErrorContainer,
                    ),
                    contentPadding = PaddingValues(horizontal = 12.dp),
                    modifier = Modifier
                        .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                        .semantics { contentDescription = "หยุดการทำงานของเอเจนต์" },
                ) {
                    if (isStopping) {
                        CircularProgressIndicator(
                            modifier = Modifier.size(18.dp),
                            strokeWidth = 2.dp,
                        )
                    } else {
                        Icon(
                            imageVector = Icons.Outlined.Stop,
                            contentDescription = null,
                        )
                    }
                }
            }

            Button(
                onClick = onSend,
                enabled = !isSending && text.isNotBlank(),
                contentPadding = PaddingValues(horizontal = 12.dp),
                modifier = Modifier
                    .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                    .semantics { contentDescription = "ส่งข้อความ" },
            ) {
                if (isSending) {
                    CircularProgressIndicator(
                        modifier = Modifier.size(18.dp),
                        strokeWidth = 2.dp,
                        color = MaterialTheme.colorScheme.onPrimary,
                    )
                } else {
                    Icon(
                        imageVector = Icons.AutoMirrored.Outlined.Send,
                        contentDescription = null,
                    )
                }
            }
        }
    }
}
