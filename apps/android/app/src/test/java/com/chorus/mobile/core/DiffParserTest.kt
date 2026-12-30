package com.chorus.mobile.core

import org.junit.Assert.assertEquals
import org.junit.Assert.assertNull
import org.junit.Test

class DiffParserTest {

    @Test
    fun parsesUnifiedDiffWithLineNumbersAndCounts() {
        val diff = """
            --- a/src/cart.ts
            +++ b/src/cart.ts
            @@ -10,5 +10,7 @@ export function total(items: Item[]) {
               if (!items.length) return 0
            -  return items.reduce((sum, i) => sum + i.price - i.discount, 0) * items.length
            +  return items.reduce(
            +    (sum, i) => sum + i.price * i.quantity * (1 - i.discount), 0,
            +  )
             }
        """.trimIndent()

        val parsed = DiffParser.parse(diff)
        assertEquals(3, parsed.addedCount)
        assertEquals(1, parsed.removedCount)
        assertEquals(9, parsed.lines.size)

        assertEquals(DiffLineKind.FILE_HEADER, parsed.lines[0].kind)
        assertEquals(DiffLineKind.FILE_HEADER, parsed.lines[1].kind)
        assertEquals(DiffLineKind.HUNK_HEADER, parsed.lines[2].kind)

        val ctx1 = parsed.lines[3]
        assertEquals(DiffLineKind.CONTEXT, ctx1.kind)
        assertEquals(10, ctx1.oldLineNumber)
        assertEquals(10, ctx1.newLineNumber)

        val removed = parsed.lines[4]
        assertEquals(DiffLineKind.REMOVED, removed.kind)
        assertEquals(11, removed.oldLineNumber)
        assertNull(removed.newLineNumber)

        val added1 = parsed.lines[5]
        assertEquals(DiffLineKind.ADDED, added1.kind)
        assertNull(added1.oldLineNumber)
        assertEquals(11, added1.newLineNumber)

        val added3 = parsed.lines[7]
        assertEquals(DiffLineKind.ADDED, added3.kind)
        assertEquals(13, added3.newLineNumber)

        val ctx2 = parsed.lines[8]
        assertEquals(DiffLineKind.CONTEXT, ctx2.kind)
        assertEquals(12, ctx2.oldLineNumber)
        assertEquals(14, ctx2.newLineNumber)
    }

    @Test
    fun parsesGitMetaAndNoNewlineMarker() {
        val diff = """
            diff --git a/a.txt b/a.txt
            index 1111111..2222222 100644
            --- a/a.txt
            +++ b/a.txt
            @@ -1 +1 @@
            -old
            +new
            \ No newline at end of file
        """.trimIndent()

        val parsed = DiffParser.parse(diff)
        assertEquals(1, parsed.addedCount)
        assertEquals(1, parsed.removedCount)
        assertEquals(DiffLineKind.META, parsed.lines.first().kind)
        assertEquals(DiffLineKind.META, parsed.lines.last().kind)
    }

    @Test
    fun handlesBlankDiff() {
        val parsed = DiffParser.parse("   ")
        assertEquals(0, parsed.lines.size)
        assertEquals(0, parsed.addedCount)
        assertEquals(0, parsed.removedCount)
    }
}
