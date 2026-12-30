package com.chorus.mobile.ui.screens

import androidx.compose.foundation.background
import androidx.compose.foundation.clickable
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.IntrinsicSize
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
import androidx.compose.foundation.layout.width
import androidx.compose.foundation.layout.widthIn
import androidx.compose.foundation.lazy.LazyColumn
import androidx.compose.foundation.lazy.items
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.verticalScroll
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.automirrored.outlined.ArrowBack
import androidx.compose.material.icons.outlined.Description
import androidx.compose.material.icons.outlined.Difference
import androidx.compose.material3.CircularProgressIndicator
import androidx.compose.material3.ExperimentalMaterial3Api
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Scaffold
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.material3.TopAppBar
import androidx.compose.material3.pulltorefresh.PullToRefreshBox
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextOverflow
import androidx.compose.ui.unit.dp
import com.chorus.mobile.core.ChangedFile
import com.chorus.mobile.core.DiffLine
import com.chorus.mobile.core.DiffLineKind
import com.chorus.mobile.core.DiffParser
import com.chorus.mobile.core.SessionListOrganizer
import com.chorus.mobile.state.ChangesUiState
import com.chorus.mobile.ui.components.OfflineBanner
import com.chorus.mobile.ui.theme.LocalChorusColors

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun ChangesScreen(
    state: ChangesUiState,
    onBack: () -> Unit,
    onRefresh: () -> Unit,
    onFileClick: (String) -> Unit,
) {
    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(
                        onClick = onBack,
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics { contentDescription = "กลับไปหน้าสนทนา" },
                    ) {
                        Icon(
                            imageVector = Icons.AutoMirrored.Outlined.ArrowBack,
                            contentDescription = null,
                        )
                    }
                },
                title = {
                    Text(
                        text = "ไฟล์ที่เปลี่ยนแปลง",
                        maxLines = 1,
                        overflow = TextOverflow.Ellipsis,
                    )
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
                    onRetry = onRefresh,
                )
            }

            PullToRefreshBox(
                isRefreshing = state.isLoading && state.files.isNotEmpty(),
                onRefresh = onRefresh,
                modifier = Modifier.fillMaxSize(),
            ) {
                when {
                    state.isLoading && state.files.isEmpty() -> {
                        Box(
                            modifier = Modifier.fillMaxSize(),
                            contentAlignment = Alignment.Center,
                        ) {
                            CircularProgressIndicator(
                                modifier = Modifier.semantics { contentDescription = "กำลังโหลดรายการไฟล์" },
                            )
                        }
                    }
                    state.files.isEmpty() -> {
                        Column(
                            modifier = Modifier
                                .fillMaxSize()
                                .verticalScroll(rememberScrollState())
                                .padding(32.dp),
                            verticalArrangement = Arrangement.Center,
                            horizontalAlignment = Alignment.CenterHorizontally,
                        ) {
                            Icon(
                                imageVector = Icons.Outlined.Difference,
                                contentDescription = null,
                                tint = MaterialTheme.colorScheme.onSurfaceVariant,
                                modifier = Modifier.size(48.dp),
                            )
                            Spacer(modifier = Modifier.height(12.dp))
                            Text(
                                text = "ยังไม่มีไฟล์ที่เปลี่ยนแปลง",
                                style = MaterialTheme.typography.titleMedium,
                                fontWeight = FontWeight.SemiBold,
                            )
                        }
                    }
                    else -> {
                        LazyColumn(
                            modifier = Modifier.fillMaxSize(),
                            contentPadding = PaddingValues(16.dp),
                            verticalArrangement = Arrangement.spacedBy(10.dp),
                        ) {
                            items(
                                items = state.files,
                                key = { it.path },
                            ) { file ->
                                ChangedFileRow(
                                    file = file,
                                    onClick = { onFileClick(file.path) },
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
private fun ChangedFileRow(
    file: ChangedFile,
    onClick: () -> Unit,
) {
    val semanticColors = LocalChorusColors.current
    val statusLabel = SessionListOrganizer.fileStatusLabelThai(file.status)
    val accessibilityText = buildString {
        append(file.path)
        if (statusLabel.isNotBlank()) {
            append(", สถานะ ")
            append(statusLabel)
        }
        append(", เพิ่ม ")
        append(file.added)
        append(" บรรทัด, ลบ ")
        append(file.removed)
        append(" บรรทัด")
    }

    Surface(
        shape = RoundedCornerShape(14.dp),
        color = MaterialTheme.colorScheme.surfaceContainerLow,
        modifier = Modifier
            .fillMaxWidth()
            .heightIn(min = 56.dp)
            .clip(RoundedCornerShape(14.dp))
            .clickable(onClick = onClick)
            .semantics(mergeDescendants = true) {
                contentDescription = accessibilityText
            },
    ) {
        Row(
            modifier = Modifier
                .fillMaxWidth()
                .padding(horizontal = 14.dp, vertical = 12.dp),
            verticalAlignment = Alignment.CenterVertically,
            horizontalArrangement = Arrangement.spacedBy(12.dp),
        ) {
            Icon(
                imageVector = Icons.Outlined.Description,
                contentDescription = null,
                tint = MaterialTheme.colorScheme.primary,
            )
            Column(
                modifier = Modifier.weight(1f),
                verticalArrangement = Arrangement.spacedBy(4.dp),
            ) {
                Text(
                    text = file.path,
                    style = MaterialTheme.typography.bodyLarge.copy(fontFamily = FontFamily.Monospace),
                    fontWeight = FontWeight.Medium,
                    maxLines = 2,
                    overflow = TextOverflow.Ellipsis,
                )
                if (statusLabel.isNotBlank()) {
                    Text(
                        text = statusLabel,
                        style = MaterialTheme.typography.labelSmall,
                        color = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            Row(
                horizontalArrangement = Arrangement.spacedBy(6.dp),
                verticalAlignment = Alignment.CenterVertically,
            ) {
                if (file.added > 0 || file.removed == 0) {
                    Text(
                        text = "+${file.added}",
                        style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
                        color = semanticColors.diffAddedText,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
                if (file.removed > 0 || file.added == 0) {
                    Text(
                        text = "-${file.removed}",
                        style = MaterialTheme.typography.labelLarge.copy(fontFamily = FontFamily.Monospace),
                        color = semanticColors.diffRemovedText,
                        fontWeight = FontWeight.SemiBold,
                    )
                }
            }
        }
    }
}

@OptIn(ExperimentalMaterial3Api::class)
@Composable
fun FileDiffScreen(
    path: String,
    diffText: String,
    isLoading: Boolean,
    errorMessage: String?,
    onBack: () -> Unit,
    onRetry: () -> Unit,
) {
    val parsed = remember(diffText) { DiffParser.parse(diffText) }
    val fileName = remember(path) { path.substringAfterLast('/', path) }

    Scaffold(
        topBar = {
            TopAppBar(
                navigationIcon = {
                    IconButton(
                        onClick = onBack,
                        modifier = Modifier
                            .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                            .semantics { contentDescription = "กลับไปรายการไฟล์ที่เปลี่ยนแปลง" },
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
                            text = fileName,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.titleMedium,
                        )
                        Text(
                            text = path,
                            maxLines = 1,
                            overflow = TextOverflow.Ellipsis,
                            style = MaterialTheme.typography.bodySmall,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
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
            if (errorMessage != null) {
                OfflineBanner(
                    message = errorMessage,
                    onRetry = onRetry,
                )
            }

            when {
                isLoading -> {
                    Box(
                        modifier = Modifier.fillMaxSize(),
                        contentAlignment = Alignment.Center,
                    ) {
                        CircularProgressIndicator(
                            modifier = Modifier.semantics { contentDescription = "กำลังโหลด diff" },
                        )
                    }
                }
                parsed.lines.isEmpty() -> {
                    Box(
                        modifier = Modifier
                            .fillMaxSize()
                            .padding(32.dp),
                        contentAlignment = Alignment.Center,
                    ) {
                        Text(
                            text = "ไม่มีรายละเอียดการเปลี่ยนแปลงในไฟล์นี้",
                            style = MaterialTheme.typography.bodyLarge,
                            color = MaterialTheme.colorScheme.onSurfaceVariant,
                        )
                    }
                }
                else -> {
                    // Vertically and horizontally scrollable colored unified diff
                    Column(
                        modifier = Modifier
                            .fillMaxSize()
                            .verticalScroll(rememberScrollState())
                            .horizontalScroll(rememberScrollState())
                            .width(IntrinsicSize.Max)
                            .padding(vertical = 8.dp),
                    ) {
                        for (line in parsed.lines) {
                            DiffLineRow(line = line)
                        }
                    }
                }
            }
        }
    }
}

@Composable
private fun DiffLineRow(line: DiffLine) {
    val semanticColors = LocalChorusColors.current
    val bgColor: Color
    val textColor: Color
    val prefix: String

    when (line.kind) {
        DiffLineKind.ADDED -> {
            bgColor = semanticColors.diffAddedBg
            textColor = semanticColors.diffAddedText
            prefix = "+"
        }
        DiffLineKind.REMOVED -> {
            bgColor = semanticColors.diffRemovedBg
            textColor = semanticColors.diffRemovedText
            prefix = "-"
        }
        DiffLineKind.HUNK_HEADER -> {
            bgColor = semanticColors.diffHunkBg
            textColor = semanticColors.diffHunkText
            prefix = ""
        }
        DiffLineKind.FILE_HEADER, DiffLineKind.META -> {
            bgColor = MaterialTheme.colorScheme.surfaceContainerHigh
            textColor = MaterialTheme.colorScheme.onSurfaceVariant
            prefix = ""
        }
        DiffLineKind.CONTEXT -> {
            bgColor = Color.Transparent
            textColor = MaterialTheme.colorScheme.onSurface
            prefix = " "
        }
    }

    val lineNumText = if (line.kind == DiffLineKind.ADDED ||
        line.kind == DiffLineKind.REMOVED ||
        line.kind == DiffLineKind.CONTEXT
    ) {
        val oldStr = line.oldLineNumber?.toString()?.padStart(4, ' ') ?: "    "
        val newStr = line.newLineNumber?.toString()?.padStart(4, ' ') ?: "    "
        "$oldStr $newStr "
    } else {
        ""
    }

    Row(
        modifier = Modifier
            .fillMaxWidth()
            .widthIn(min = 360.dp)
            .background(bgColor)
            .padding(horizontal = 12.dp, vertical = 2.dp),
        verticalAlignment = Alignment.CenterVertically,
    ) {
        if (lineNumText.isNotEmpty()) {
            Text(
                text = lineNumText,
                style = MaterialTheme.typography.bodySmall.copy(
                    fontFamily = FontFamily.Monospace,
                ),
                color = MaterialTheme.colorScheme.onSurfaceVariant,
                softWrap = false,
            )
        }
        Text(
            text = prefix + line.content,
            style = MaterialTheme.typography.bodySmall.copy(
                fontFamily = FontFamily.Monospace,
            ),
            color = textColor,
            softWrap = false,
        )
    }
}
