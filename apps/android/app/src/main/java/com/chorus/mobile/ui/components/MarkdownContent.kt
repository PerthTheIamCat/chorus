package com.chorus.mobile.ui.components

import androidx.compose.foundation.background
import androidx.compose.foundation.horizontalScroll
import androidx.compose.foundation.layout.Arrangement
import androidx.compose.foundation.layout.Box
import androidx.compose.foundation.layout.Column
import androidx.compose.foundation.layout.Row
import androidx.compose.foundation.layout.fillMaxWidth
import androidx.compose.foundation.layout.padding
import androidx.compose.foundation.layout.sizeIn
import androidx.compose.foundation.rememberScrollState
import androidx.compose.foundation.shape.RoundedCornerShape
import androidx.compose.foundation.text.selection.SelectionContainer
import androidx.compose.material.icons.Icons
import androidx.compose.material.icons.outlined.ContentCopy
import androidx.compose.material3.Icon
import androidx.compose.material3.IconButton
import androidx.compose.material3.MaterialTheme
import androidx.compose.material3.Surface
import androidx.compose.material3.Text
import androidx.compose.runtime.Composable
import androidx.compose.runtime.remember
import androidx.compose.ui.Alignment
import androidx.compose.ui.Modifier
import androidx.compose.ui.draw.clip
import androidx.compose.ui.graphics.Color
import androidx.compose.ui.platform.LocalClipboardManager
import androidx.compose.ui.semantics.contentDescription
import androidx.compose.ui.semantics.semantics
import androidx.compose.ui.text.AnnotatedString
import androidx.compose.ui.text.SpanStyle
import androidx.compose.ui.text.TextStyle
import androidx.compose.ui.text.buildAnnotatedString
import androidx.compose.ui.text.font.FontFamily
import androidx.compose.ui.text.font.FontStyle
import androidx.compose.ui.text.font.FontWeight
import androidx.compose.ui.text.style.TextDecoration
import androidx.compose.ui.text.withStyle
import androidx.compose.ui.unit.dp
import com.chorus.mobile.core.MarkdownBlock
import com.chorus.mobile.core.MarkdownInline
import com.chorus.mobile.core.MarkdownParser
import com.chorus.mobile.ui.theme.LocalChorusColors

@Composable
fun MarkdownContent(
    markdown: String,
    modifier: Modifier = Modifier,
    textColor: Color = MaterialTheme.colorScheme.onSurface,
) {
    val blocks = remember(markdown) { MarkdownParser.parse(markdown) }
    val semanticColors = LocalChorusColors.current
    val primaryColor = MaterialTheme.colorScheme.primary

    Column(
        modifier = modifier,
        verticalArrangement = Arrangement.spacedBy(8.dp),
    ) {
        for (block in blocks) {
            when (block) {
                is MarkdownBlock.Heading -> {
                    val style = when (block.level) {
                        1 -> MaterialTheme.typography.titleLarge
                        2 -> MaterialTheme.typography.titleMedium
                        else -> MaterialTheme.typography.titleSmall
                    }
                    InlineMarkdownText(
                        inlines = block.inlines,
                        style = style.copy(fontWeight = FontWeight.SemiBold, color = textColor),
                        inlineCodeBg = semanticColors.inlineCodeBg,
                        linkColor = primaryColor,
                    )
                }
                is MarkdownBlock.Paragraph -> {
                    InlineMarkdownText(
                        inlines = block.inlines,
                        style = MaterialTheme.typography.bodyLarge.copy(color = textColor),
                        inlineCodeBg = semanticColors.inlineCodeBg,
                        linkColor = primaryColor,
                    )
                }
                is MarkdownBlock.CodeBlock -> {
                    CodeBlockView(
                        language = block.language,
                        code = block.code,
                    )
                }
                is MarkdownBlock.BulletList -> {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        for (item in block.items) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text(
                                    text = "•",
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = textColor,
                                )
                                InlineMarkdownText(
                                    inlines = item,
                                    style = MaterialTheme.typography.bodyLarge.copy(color = textColor),
                                    inlineCodeBg = semanticColors.inlineCodeBg,
                                    linkColor = primaryColor,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                    }
                }
                is MarkdownBlock.OrderedList -> {
                    Column(verticalArrangement = Arrangement.spacedBy(4.dp)) {
                        for (item in block.items) {
                            Row(
                                horizontalArrangement = Arrangement.spacedBy(8.dp),
                                modifier = Modifier.fillMaxWidth(),
                            ) {
                                Text(
                                    text = "${item.number}.",
                                    style = MaterialTheme.typography.bodyLarge,
                                    color = textColor,
                                )
                                InlineMarkdownText(
                                    inlines = item.inlines,
                                    style = MaterialTheme.typography.bodyLarge.copy(color = textColor),
                                    inlineCodeBg = semanticColors.inlineCodeBg,
                                    linkColor = primaryColor,
                                    modifier = Modifier.weight(1f),
                                )
                            }
                        }
                    }
                }
                is MarkdownBlock.Quote -> {
                    Row(
                        modifier = Modifier
                            .fillMaxWidth()
                            .clip(RoundedCornerShape(8.dp))
                            .background(semanticColors.codeBlockBg.copy(alpha = 0.6f))
                            .padding(horizontal = 12.dp, vertical = 8.dp),
                        horizontalArrangement = Arrangement.spacedBy(8.dp),
                    ) {
                        Box(
                            modifier = Modifier
                                .background(primaryColor, RoundedCornerShape(2.dp))
                                .padding(horizontal = 1.5.dp, vertical = 10.dp),
                        )
                        InlineMarkdownText(
                            inlines = block.inlines,
                            style = MaterialTheme.typography.bodyMedium.copy(
                                color = MaterialTheme.colorScheme.onSurfaceVariant,
                                fontStyle = FontStyle.Italic,
                            ),
                            inlineCodeBg = semanticColors.inlineCodeBg,
                            linkColor = primaryColor,
                            modifier = Modifier.weight(1f),
                        )
                    }
                }
            }
        }
    }
}

@Composable
private fun InlineMarkdownText(
    inlines: List<MarkdownInline>,
    style: TextStyle,
    inlineCodeBg: Color,
    linkColor: Color,
    modifier: Modifier = Modifier,
) {
    val annotated = remember(inlines, inlineCodeBg, linkColor) {
        buildAnnotatedString {
            for (span in inlines) {
                when (span) {
                    is MarkdownInline.Text -> append(span.text)
                    is MarkdownInline.Bold -> withStyle(SpanStyle(fontWeight = FontWeight.Bold)) {
                        append(span.text)
                    }
                    is MarkdownInline.Italic -> withStyle(SpanStyle(fontStyle = FontStyle.Italic)) {
                        append(span.text)
                    }
                    is MarkdownInline.Strikethrough -> withStyle(
                        SpanStyle(textDecoration = TextDecoration.LineThrough)
                    ) {
                        append(span.text)
                    }
                    is MarkdownInline.Code -> withStyle(
                        SpanStyle(
                            fontFamily = FontFamily.Monospace,
                            background = inlineCodeBg,
                        )
                    ) {
                        append(" ${span.code} ")
                    }
                    is MarkdownInline.Link -> withStyle(
                        SpanStyle(
                            color = linkColor,
                            textDecoration = TextDecoration.Underline,
                        )
                    ) {
                        append(span.label)
                    }
                }
            }
        }
    }

    Text(
        text = annotated,
        style = style,
        modifier = modifier,
    )
}

@Composable
private fun CodeBlockView(
    language: String?,
    code: String,
) {
    val semanticColors = LocalChorusColors.current
    val clipboard = LocalClipboardManager.current

    Surface(
        shape = RoundedCornerShape(12.dp),
        color = semanticColors.codeBlockBg,
        modifier = Modifier.fillMaxWidth(),
    ) {
        Column(modifier = Modifier.fillMaxWidth()) {
            Row(
                modifier = Modifier
                    .fillMaxWidth()
                    .padding(start = 12.dp, end = 4.dp, top = 2.dp),
                verticalAlignment = Alignment.CenterVertically,
                horizontalArrangement = Arrangement.SpaceBetween,
            ) {
                Text(
                    text = language?.ifBlank { "โค้ด" } ?: "โค้ด",
                    style = MaterialTheme.typography.labelMedium,
                    color = MaterialTheme.colorScheme.onSurfaceVariant,
                )
                IconButton(
                    onClick = { clipboard.setText(AnnotatedString(code)) },
                    modifier = Modifier
                        .sizeIn(minWidth = 48.dp, minHeight = 48.dp)
                        .semantics { contentDescription = "คัดลอกโค้ด" },
                ) {
                    Icon(
                        imageVector = Icons.Outlined.ContentCopy,
                        contentDescription = null,
                        tint = MaterialTheme.colorScheme.onSurfaceVariant,
                    )
                }
            }
            SelectionContainer {
                Text(
                    text = code,
                    style = MaterialTheme.typography.bodyMedium.copy(
                        fontFamily = FontFamily.Monospace,
                        color = MaterialTheme.colorScheme.onSurface,
                    ),
                    softWrap = false,
                    modifier = Modifier
                        .fillMaxWidth()
                        .horizontalScroll(rememberScrollState())
                        .padding(start = 12.dp, end = 12.dp, bottom = 12.dp),
                )
            }
        }
    }
}
