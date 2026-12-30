package com.chorus.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertTrue
import org.junit.Test

class MarkdownParserTest {

    @Test
    fun parsesThaiParagraphAndFencedCodeBlock() {
        val input = """
            เจอแล้ว: คูณจำนวนหลังหักส่วนลด

            ```ts
            const total = items.reduce((sum, item) => sum + item.price * item.quantity, 0)
            ```

            ขอรันเทสต์ก่อนสรุป
        """.trimIndent()

        val blocks = MarkdownParser.parse(input)
        assertEquals(3, blocks.size)
        assertTrue(blocks[0] is MarkdownBlock.Paragraph)
        val codeBlock = blocks[1] as MarkdownBlock.CodeBlock
        assertEquals("ts", codeBlock.language)
        assertTrue(codeBlock.code.contains("const total = items.reduce"))
        assertTrue(blocks[2] is MarkdownBlock.Paragraph)
    }

    @Test
    fun parsesUnclosedCodeFenceDuringLiveStreaming() {
        val input = "กำลังเขียน:\n```kotlin\nfun hello() = 42"
        val blocks = MarkdownParser.parse(input)
        assertEquals(2, blocks.size)
        val code = blocks[1] as MarkdownBlock.CodeBlock
        assertEquals("kotlin", code.language)
        assertEquals("fun hello() = 42", code.code)
    }

    @Test
    fun parsesHeadingsListsAndQuotes() {
        val input = """
            # หัวข้อใหญ่
            ## หัวข้อย่อย

            - รายการหนึ่ง
            - รายการสอง

            1. ขั้นแรก
            2. ขั้นสอง

            > หมายเหตุสำคัญ
        """.trimIndent()

        val blocks = MarkdownParser.parse(input)
        assertEquals(5, blocks.size)
        assertEquals(1, (blocks[0] as MarkdownBlock.Heading).level)
        assertEquals(2, (blocks[1] as MarkdownBlock.Heading).level)
        assertEquals(2, (blocks[2] as MarkdownBlock.BulletList).items.size)
        val ordered = blocks[3] as MarkdownBlock.OrderedList
        assertEquals(2, ordered.items.size)
        assertEquals(1, ordered.items[0].number)
        assertEquals(2, ordered.items[1].number)
        assertTrue(blocks[4] is MarkdownBlock.Quote)
    }

    @Test
    fun parsesInlineFormattingSpans() {
        val inlines = MarkdownParser.parseInlines(
            "ได้รับ **ข้อความ** และ *ตัวเอียง* กับ `npm test` และ ~~เก่า~~ พร้อม [เอกสาร](https://example.com)"
        )
        assertTrue(inlines.contains(MarkdownInline.Bold("ข้อความ")))
        assertTrue(inlines.contains(MarkdownInline.Italic("ตัวเอียง")))
        assertTrue(inlines.contains(MarkdownInline.Code("npm test")))
        assertTrue(inlines.contains(MarkdownInline.Strikethrough("เก่า")))
        assertTrue(inlines.contains(MarkdownInline.Link("เอกสาร", "https://example.com")))
    }

    @Test
    fun emptyInputProducesEmptyList() {
        assertEquals(emptyList<MarkdownBlock>(), MarkdownParser.parse(""))
    }
}
