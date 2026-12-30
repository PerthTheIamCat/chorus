package com.chorus.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class SessionAndThreadLogicTest {

    @Test
    fun organizesSessionsByProjectWithWaitingFirst() {
        val sessions = listOf(
            SessionSummary(id = "blog-1", project = "blog", title = "Astro", agent = "antigravity", status = "idle", updatedAt = 5000),
            SessionSummary(id = "shop-2", project = "shop", title = "ค้นหา", agent = "claude", status = "idle", updatedAt = 4000),
            SessionSummary(id = "shop-1", project = "shop", title = "ตะกร้า", agent = "codex", status = "waiting", updatedAt = 1000),
            SessionSummary(id = "shop-3", project = "shop", title = "ชำระเงิน", agent = "codex", status = "running", updatedAt = 3000),
        )

        val groups = SessionListOrganizer.organize(sessions)
        assertEquals(2, groups.size)
        // shop has waiting session so it comes before blog even though blog has newer updatedAt
        assertEquals("shop", groups[0].project)
        assertTrue(groups[0].hasWaiting)
        assertEquals(listOf("shop-1", "shop-3", "shop-2"), groups[0].sessions.map { it.id })
        assertEquals("blog", groups[1].project)
    }

    @Test
    fun filtersSessionsBySearchQuery() {
        val sessions = listOf(
            SessionSummary(id = "1", project = "shop", title = "แก้หน้าตะกร้า", agent = "codex", preview = "npm test"),
            SessionSummary(id = "2", project = "blog", title = "ย้ายไป Astro", agent = "claude", preview = "RSS"),
        )
        val byTitle = SessionListOrganizer.organize(sessions, "ตะกร้า")
        assertEquals(1, byTitle.size)
        assertEquals("1", byTitle[0].sessions[0].id)

        val byAgent = SessionListOrganizer.organize(sessions, "claude")
        assertEquals(1, byAgent.size)
        assertEquals("2", byAgent[0].sessions[0].id)
    }

    @Test
    fun preservesUnknownStatusAsPlainText() {
        assertEquals("รอคำตอบ", SessionListOrganizer.statusLabelThai("waiting"))
        assertEquals("กำลังทำงาน", SessionListOrganizer.statusLabelThai("running"))
        assertEquals("ว่าง", SessionListOrganizer.statusLabelThai("idle"))
        assertEquals("paused_by_mac", SessionListOrganizer.statusLabelThai("paused_by_mac"))
    }

    @Test
    fun foldsConsecutiveToolMessagesAndKeepsOrder() {
        val messages = listOf(
            ThreadMessage(seq = 1, kind = "user", text = "แก้หน่อย"),
            ThreadMessage(seq = 2, kind = "tool", text = "อ่าน a.ts", status = "completed"),
            ThreadMessage(seq = 3, kind = "tool", text = "แก้ a.ts", status = "completed"),
            ThreadMessage(seq = 4, kind = "tool", text = "รัน test", status = "completed"),
            ThreadMessage(seq = 5, kind = "agent", agent = "codex", text = "เรียบร้อย"),
            ThreadMessage(seq = 6, kind = "tool", text = "เช็ค git status", status = "completed"),
        )

        val grouped = ThreadOrganizer.groupMessages(messages)
        assertEquals(4, grouped.size)
        assertTrue(grouped[0] is ThreadDisplayItem.MessageItem)
        val group1 = grouped[1] as ThreadDisplayItem.ToolGroup
        assertEquals(3, group1.steps.size)
        assertTrue(grouped[2] is ThreadDisplayItem.MessageItem)
        val group2 = grouped[3] as ThreadDisplayItem.ToolGroup
        assertEquals(1, group2.steps.size)
    }

    @Test
    fun mergesAndDeduplicatesMessagesOldestFirst() {
        val existing = listOf(
            ThreadMessage(seq = 10, kind = "user", text = "a"),
            ThreadMessage(seq = 11, kind = "agent", text = "b"),
        )
        val older = listOf(
            ThreadMessage(seq = 8, kind = "user", text = "old"),
            ThreadMessage(seq = 10, kind = "user", text = "a-updated"),
        )
        val merged = ThreadOrganizer.mergeMessages(older, existing)
        assertEquals(listOf(8L, 10L, 11L), merged.map { it.seq })
    }

    @Test
    fun formatsRelativeThaiTimes() {
        val now = 1_700_000_000_000L
        assertEquals("เมื่อสักครู่", SessionListOrganizer.formatRelativeTimeThai(now - 10_000, now))
        assertEquals("5 นาทีที่แล้ว", SessionListOrganizer.formatRelativeTimeThai(now - 5 * 60_000, now))
        assertEquals("3 ชั่วโมงที่แล้ว", SessionListOrganizer.formatRelativeTimeThai(now - 3 * 3600_000, now))
        assertEquals("2 วันที่แล้ว", SessionListOrganizer.formatRelativeTimeThai(now - 2 * 86_400_000, now))
    }
}
