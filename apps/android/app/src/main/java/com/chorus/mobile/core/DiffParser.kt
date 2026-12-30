package com.chorus.mobile.core

enum class DiffLineKind {
    FILE_HEADER,
    HUNK_HEADER,
    CONTEXT,
    ADDED,
    REMOVED,
    META,
}

data class DiffLine(
    val kind: DiffLineKind,
    val content: String,
    val oldLineNumber: Int? = null,
    val newLineNumber: Int? = null,
)

data class ParsedDiff(
    val lines: List<DiffLine>,
    val addedCount: Int,
    val removedCount: Int,
)

/**
 * Pure Kotlin unified diff parser tracking old/new line numbers and change counts.
 */
object DiffParser {
    private val HUNK_REGEX = Regex("^@@\\s+-(\\d+)(?:,(\\d+))?\\s+\\+(\\d+)(?:,(\\d+))?\\s+@@.*$")

    fun parse(unifiedDiff: String): ParsedDiff {
        if (unifiedDiff.isBlank()) {
            return ParsedDiff(emptyList(), 0, 0)
        }

        val rawLines = unifiedDiff.replace("\r\n", "\n").replace("\r", "\n").split("\n")
        val trimmedLines = if (rawLines.isNotEmpty() && rawLines.last().isEmpty()) {
            rawLines.dropLast(1)
        } else {
            rawLines
        }

        val out = mutableListOf<DiffLine>()
        var oldLine: Int? = null
        var newLine: Int? = null
        var addedCount = 0
        var removedCount = 0

        for (raw in trimmedLines) {
            when {
                raw.startsWith("diff --git ") ||
                    raw.startsWith("index ") ||
                    raw.startsWith("new file mode") ||
                    raw.startsWith("deleted file mode") ||
                    raw.startsWith("rename from ") ||
                    raw.startsWith("rename to ") -> {
                    out.add(DiffLine(DiffLineKind.META, raw))
                }
                raw.startsWith("--- ") || raw.startsWith("+++ ") -> {
                    out.add(DiffLine(DiffLineKind.FILE_HEADER, raw))
                }
                raw.startsWith("@@ ") -> {
                    val match = HUNK_REGEX.matchEntire(raw)
                    if (match != null) {
                        oldLine = match.groupValues[1].toIntOrNull()
                        newLine = match.groupValues[3].toIntOrNull()
                    }
                    out.add(DiffLine(DiffLineKind.HUNK_HEADER, raw))
                }
                raw.startsWith("\\ ") -> {
                    out.add(DiffLine(DiffLineKind.META, raw))
                }
                raw.startsWith("+") && oldLine != null && newLine != null -> {
                    addedCount++
                    out.add(
                        DiffLine(
                            kind = DiffLineKind.ADDED,
                            content = raw.substring(1),
                            oldLineNumber = null,
                            newLineNumber = newLine,
                        )
                    )
                    newLine = newLine!! + 1
                }
                raw.startsWith("-") && oldLine != null && newLine != null -> {
                    removedCount++
                    out.add(
                        DiffLine(
                            kind = DiffLineKind.REMOVED,
                            content = raw.substring(1),
                            oldLineNumber = oldLine,
                            newLineNumber = null,
                        )
                    )
                    oldLine = oldLine!! + 1
                }
                raw.startsWith(" ") && oldLine != null && newLine != null -> {
                    out.add(
                        DiffLine(
                            kind = DiffLineKind.CONTEXT,
                            content = raw.substring(1),
                            oldLineNumber = oldLine,
                            newLineNumber = newLine,
                        )
                    )
                    oldLine = oldLine!! + 1
                    newLine = newLine!! + 1
                }
                raw.startsWith("+") -> {
                    addedCount++
                    out.add(DiffLine(DiffLineKind.ADDED, raw.substring(1)))
                }
                raw.startsWith("-") -> {
                    removedCount++
                    out.add(DiffLine(DiffLineKind.REMOVED, raw.substring(1)))
                }
                else -> {
                    out.add(DiffLine(DiffLineKind.CONTEXT, raw))
                }
            }
        }

        return ParsedDiff(
            lines = out,
            addedCount = addedCount,
            removedCount = removedCount,
        )
    }
}
