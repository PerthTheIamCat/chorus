package com.chorus.mobile.core

data class SessionProjectGroup(
    val project: String,
    val sessions: List<SessionSummary>,
    val hasWaiting: Boolean,
)

sealed interface ThreadDisplayItem {
    val stableKey: String

    data class MessageItem(val message: ThreadMessage) : ThreadDisplayItem {
        override val stableKey: String get() = "msg-${message.seq}"
    }

    data class ToolGroup(val steps: List<ThreadMessage>) : ThreadDisplayItem {
        override val stableKey: String get() = "tools-${steps.first().seq}-${steps.last().seq}"
    }
}

object SessionListOrganizer {
    /**
     * Filter sessions by search query, group by project, and prioritize waiting sessions first:
     * projects with waiting sessions come first; within each project waiting rows come first,
     * followed by running, then newest updatedAt.
     */
    fun organize(
        sessions: List<SessionSummary>,
        query: String = "",
    ): List<SessionProjectGroup> {
        val trimmedQuery = query.trim().lowercase()
        val filtered = if (trimmedQuery.isEmpty()) {
            sessions
        } else {
            sessions.filter { s ->
                s.title.lowercase().contains(trimmedQuery) ||
                    s.project.lowercase().contains(trimmedQuery) ||
                    s.agent.lowercase().contains(trimmedQuery) ||
                    s.preview.lowercase().contains(trimmedQuery)
            }
        }

        if (filtered.isEmpty()) return emptyList()

        val grouped = filtered.groupBy { it.project.ifBlank { "ทั่วไป" } }
        return grouped.map { (project, list) ->
            val sortedSessions = list.sortedWith(
                compareBy<SessionSummary> { statusPriority(it.status) }
                    .thenByDescending { it.updatedAt }
                    .thenBy { it.id }
            )
            SessionProjectGroup(
                project = project,
                sessions = sortedSessions,
                hasWaiting = sortedSessions.any { it.isWaiting },
            )
        }.sortedWith(
            compareByDescending<SessionProjectGroup> { it.hasWaiting }
                .thenByDescending { group -> group.sessions.maxOfOrNull { it.updatedAt } ?: 0L }
                .thenBy { it.project.lowercase() }
        )
    }

    private fun statusPriority(status: String): Int = when (status) {
        "waiting" -> 0
        "running" -> 1
        "idle" -> 2
        else -> 3
    }

    fun statusLabelThai(status: String): String = when (status) {
        "waiting" -> "รอคำตอบ"
        "running" -> "กำลังทำงาน"
        "idle" -> "ว่าง"
        "" -> "ไม่ทราบสถานะ"
        else -> status // Unknown status shown as plain text per docs/mobile/api.md
    }

    fun fileStatusLabelThai(status: String): String = when (status) {
        "modified" -> "แก้ไข"
        "added" -> "เพิ่มใหม่"
        "deleted" -> "ลบออก"
        "renamed" -> "เปลี่ยนชื่อ"
        "" -> ""
        else -> status // Unknown status shown as plain text
    }

    fun formatRelativeTimeThai(timestampMs: Long, nowMs: Long): String {
        if (timestampMs <= 0L) return ""
        val diffSec = ((nowMs - timestampMs) / 1000L).coerceAtLeast(0L)
        return when {
            diffSec < 60L -> "เมื่อสักครู่"
            diffSec < 3600L -> "${diffSec / 60L} นาทีที่แล้ว"
            diffSec < 86_400L -> "${diffSec / 3600L} ชั่วโมงที่แล้ว"
            else -> "${diffSec / 86_400L} วันที่แล้ว"
        }
    }
}

object ThreadOrganizer {
    /**
     * Merge existing messages with new/older messages, deduplicating by seq and keeping oldest-first order.
     */
    fun mergeMessages(
        existing: List<ThreadMessage>,
        incoming: List<ThreadMessage>,
    ): List<ThreadMessage> {
        if (incoming.isEmpty()) return existing.sortedBy { it.seq }
        val bySeq = LinkedHashMap<Long, ThreadMessage>(existing.size + incoming.size)
        for (m in existing) {
            bySeq[m.seq] = m
        }
        for (m in incoming) {
            bySeq[m.seq] = m
        }
        return bySeq.values.sortedBy { it.seq }
    }

    /**
     * Fold consecutive tool messages into a single ToolGroup row ("ทำ N ขั้นตอน").
     */
    fun groupMessages(messages: List<ThreadMessage>): List<ThreadDisplayItem> {
        if (messages.isEmpty()) return emptyList()
        val result = mutableListOf<ThreadDisplayItem>()
        val toolBuffer = mutableListOf<ThreadMessage>()

        fun flushTools() {
            if (toolBuffer.isNotEmpty()) {
                result.add(ThreadDisplayItem.ToolGroup(toolBuffer.toList()))
                toolBuffer.clear()
            }
        }

        for (message in messages) {
            if (message.kind == "tool") {
                toolBuffer.add(message)
            } else {
                flushTools()
                result.add(ThreadDisplayItem.MessageItem(message))
            }
        }
        flushTools()
        return result
    }
}
