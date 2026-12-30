package com.chorus.mobile.core

sealed interface MarkdownInline {
    data class Text(val text: String) : MarkdownInline
    data class Bold(val text: String) : MarkdownInline
    data class Italic(val text: String) : MarkdownInline
    data class Code(val code: String) : MarkdownInline
    data class Strikethrough(val text: String) : MarkdownInline
    data class Link(val label: String, val url: String) : MarkdownInline
}

sealed interface MarkdownBlock {
    data class Heading(val level: Int, val inlines: List<MarkdownInline>) : MarkdownBlock
    data class Paragraph(val inlines: List<MarkdownInline>) : MarkdownBlock
    data class CodeBlock(val language: String?, val code: String) : MarkdownBlock
    data class BulletList(val items: List<List<MarkdownInline>>) : MarkdownBlock
    data class OrderedList(val items: List<OrderedListItem>) : MarkdownBlock
    data class Quote(val inlines: List<MarkdownInline>) : MarkdownBlock
}

data class OrderedListItem(
    val number: Int,
    val inlines: List<MarkdownInline>,
)

/**
 * Pure Kotlin Markdown parser covering headings, fenced code blocks (including unclosed live
 * fences), bullet/ordered lists, quotes, paragraphs, and inline bold/italic/code/strike/links.
 */
object MarkdownParser {
    private val HEADING_REGEX = Regex("^(#{1,6})\\s+(.*)$")
    private val BULLET_REGEX = Regex("^\\s*[-*+]\\s+(.*)$")
    private val ORDERED_REGEX = Regex("^\\s*(\\d+)\\.\\s+(.*)$")
    private val FENCE_REGEX = Regex("^```\\s*([A-Za-z0-9_+.#-]*)\\s*$")

    fun parse(input: String): List<MarkdownBlock> {
        if (input.isEmpty()) return emptyList()
        val lines = input.replace("\r\n", "\n").replace("\r", "\n").split("\n")
        val blocks = mutableListOf<MarkdownBlock>()
        var i = 0

        while (i < lines.size) {
            val line = lines[i]

            if (line.isBlank()) {
                i++
                continue
            }

            // Fenced code block
            val fenceMatch = FENCE_REGEX.matchEntire(line.trimEnd())
            if (fenceMatch != null) {
                val language = fenceMatch.groupValues[1].ifBlank { null }
                val codeLines = mutableListOf<String>()
                i++
                while (i < lines.size && !lines[i].trim().startsWith("```")) {
                    codeLines.add(lines[i])
                    i++
                }
                if (i < lines.size && lines[i].trim().startsWith("```")) {
                    i++
                }
                blocks.add(MarkdownBlock.CodeBlock(language = language, code = codeLines.joinToString("\n")))
                continue
            }

            // Heading
            val headingMatch = HEADING_REGEX.matchEntire(line)
            if (headingMatch != null) {
                val level = headingMatch.groupValues[1].length.coerceIn(1, 6)
                blocks.add(MarkdownBlock.Heading(level, parseInlines(headingMatch.groupValues[2].trim())))
                i++
                continue
            }

            // Blockquote
            if (line.trimStart().startsWith(">")) {
                val quoteLines = mutableListOf<String>()
                while (i < lines.size && lines[i].trimStart().startsWith(">")) {
                    quoteLines.add(lines[i].trimStart().removePrefix(">").removePrefix(" "))
                    i++
                }
                blocks.add(MarkdownBlock.Quote(parseInlines(quoteLines.joinToString("\n"))))
                continue
            }

            // Bullet list
            if (BULLET_REGEX.matches(line)) {
                val items = mutableListOf<List<MarkdownInline>>()
                while (i < lines.size) {
                    val m = BULLET_REGEX.matchEntire(lines[i]) ?: break
                    items.add(parseInlines(m.groupValues[1]))
                    i++
                }
                blocks.add(MarkdownBlock.BulletList(items))
                continue
            }

            // Ordered list
            if (ORDERED_REGEX.matches(line)) {
                val items = mutableListOf<OrderedListItem>()
                while (i < lines.size) {
                    val m = ORDERED_REGEX.matchEntire(lines[i]) ?: break
                    val number = m.groupValues[1].toIntOrNull() ?: (items.size + 1)
                    items.add(OrderedListItem(number, parseInlines(m.groupValues[2])))
                    i++
                }
                blocks.add(MarkdownBlock.OrderedList(items))
                continue
            }

            // Paragraph (collect consecutive plain lines)
            val paragraphLines = mutableListOf<String>()
            while (i < lines.size) {
                val current = lines[i]
                if (current.isBlank() ||
                    FENCE_REGEX.matches(current.trimEnd()) ||
                    HEADING_REGEX.matches(current) ||
                    current.trimStart().startsWith(">") ||
                    BULLET_REGEX.matches(current) ||
                    ORDERED_REGEX.matches(current)
                ) {
                    break
                }
                paragraphLines.add(current)
                i++
            }
            if (paragraphLines.isNotEmpty()) {
                blocks.add(MarkdownBlock.Paragraph(parseInlines(paragraphLines.joinToString("\n"))))
            }
        }

        return blocks
    }

    fun parseInlines(text: String): List<MarkdownInline> {
        if (text.isEmpty()) return emptyList()
        val result = mutableListOf<MarkdownInline>()
        val buffer = StringBuilder()
        var i = 0

        fun flushBuffer() {
            if (buffer.isNotEmpty()) {
                result.add(MarkdownInline.Text(buffer.toString()))
                buffer.clear()
            }
        }

        while (i < text.length) {
            val ch = text[i]

            // Inline code `...`
            if (ch == '`') {
                val end = text.indexOf('`', startIndex = i + 1)
                if (end > i + 1) {
                    flushBuffer()
                    result.add(MarkdownInline.Code(text.substring(i + 1, end)))
                    i = end + 1
                    continue
                }
            }

            // Link [label](url)
            if (ch == '[') {
                val closeBracket = text.indexOf(']', startIndex = i + 1)
                if (closeBracket > i + 1 && closeBracket + 1 < text.length && text[closeBracket + 1] == '(') {
                    val closeParen = text.indexOf(')', startIndex = closeBracket + 2)
                    if (closeParen > closeBracket + 2) {
                        flushBuffer()
                        val label = text.substring(i + 1, closeBracket)
                        val url = text.substring(closeBracket + 2, closeParen)
                        result.add(MarkdownInline.Link(label, url))
                        i = closeParen + 1
                        continue
                    }
                }
            }

            // Bold **...**
            if (ch == '*' && i + 1 < text.length && text[i + 1] == '*') {
                val end = text.indexOf("**", startIndex = i + 2)
                if (end > i + 2) {
                    flushBuffer()
                    result.add(MarkdownInline.Bold(text.substring(i + 2, end)))
                    i = end + 2
                    continue
                }
            }

            // Strikethrough ~~...~~
            if (ch == '~' && i + 1 < text.length && text[i + 1] == '~') {
                val end = text.indexOf("~~", startIndex = i + 2)
                if (end > i + 2) {
                    flushBuffer()
                    result.add(MarkdownInline.Strikethrough(text.substring(i + 2, end)))
                    i = end + 2
                    continue
                }
            }

            // Italic *...* (not ** and not whitespace right after *)
            if (ch == '*' && (i + 1 >= text.length || text[i + 1] != '*')) {
                val end = text.indexOf('*', startIndex = i + 1)
                if (end > i + 1 && !text[i + 1].isWhitespace()) {
                    flushBuffer()
                    result.add(MarkdownInline.Italic(text.substring(i + 1, end)))
                    i = end + 1
                    continue
                }
            }

            buffer.append(ch)
            i++
        }

        flushBuffer()
        return result
    }
}
