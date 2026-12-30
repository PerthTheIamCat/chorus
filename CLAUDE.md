# CLAUDE.md — บริบทโปรเจกต์ Chorus

ไฟล์นี้คือความจำของโปรเจกต์ อ่านให้จบก่อนเริ่มงานทุกครั้ง
เขียนไว้เพื่อไม่ต้องเล่าเรื่องเดิมซ้ำทุก session

---

## 1. โปรเจกต์นี้คืออะไร

**Chorus — *Many agents. One score.***

Desktop app (macOS ก่อน) ที่ให้ AI agent หลายเจ้า — Claude, Codex, Gemini, โมเดล local —
ทำงานอยู่ใน **session เดียวกัน** ใช้ความจำก้อนเดียวกัน เห็น skill ชุดเดียวกัน
และ **ส่งไม้ต่อกันได้กลางประโยค** เมื่อตัวใดตัวหนึ่งชนลิมิต

Pain point ที่แก้: ทุกวันนี้ dev ที่ใช้ AI หลายตัวไม่ได้เจ็บเพราะโมเดลไม่เก่ง
แต่เจ็บเพราะ **บริบทมันขาดทุกครั้งที่เปลี่ยนเครื่องมือ**

คุยกับเจ้าของโปรเจกต์ (Perth) **เป็นภาษาไทย** เรียกว่า "เพื่อน" โค้ดและคอมเมนต์เป็นอังกฤษ
แต่ข้อความที่ผู้ใช้เห็น (CLI output, README) เป็นไทยได้

---

## 2. กฎ 3 ข้อที่ห้ามแหก

### 2.1 storage ≠ context
ที่เก็บบนดิสก์ กับ สิ่งที่ส่งให้โมเดล เป็นคนละ format กัน **เสมอ**

- **Cold (ดิสก์)** ปรับให้ไบต์น้อย + query เร็ว ไม่ต้องให้ AI อ่านรู้เรื่อง
- **Hot (เข้าโมเดล)** ปรับให้ token น้อย ประกอบใหม่ทุกครั้ง **ไม่เคยเขียนกลับลงดิสก์**
  และไม่มี metadata ที่โมเดลไม่ได้ใช้ (id, timestamp, confidence)

ถ้าเผลอเอา format ฝั่งหนึ่งไปใช้อีกฝั่ง จะได้ทั้งดิสก์บวมและ token เปลืองพร้อมกัน

### 2.2 ledger เป็นแหล่งความจริงเดียว
Session เป็นของแอป **ไม่ใช่ของ provider** provider เป็นแค่ "ผู้ถูกเรียกมาตอบหนึ่งเทิร์น"
พังตัวไหนไป ledger ยังอยู่ครบ อย่าออกแบบอะไรที่ต้องพึ่ง session ฝั่ง agent

### 2.3 ห้ามมี logic ใน Swift
เราทำ macOS ก่อน แต่ทุก logic อยู่ใน Rust และคุยกับ UI ผ่าน event stream ทางเดียว
Swift ทำแค่วาดกับรับ input เพื่อให้วันที่เริ่มทำ WinUI 3 **ไม่ต้องแก้ core แม้แต่บรรทัดเดียว**

---

## 3. สถานะตอนนี้ (19 ต.ค. 2026 · ปล่อยแล้วถึง v0.1.4 — ดู `CHANGELOG.md`)

**Phase 0–2 ครบ + macOS shell ครบ + warm tier + UX v2 (หน้าแชตเดียว + แผงข้าง / sub sessions / live updates) ครบ**
— บน Linux: เทสต์ผ่าน 382 · ล้ม 6 ตัวที่ต้องมี Seatbelt (ดู 7.22) · clippy `-D warnings` สะอาด · build 0 warning · bench invariant ครบ
— CI (`.github/workflows/ci.yml`, macOS) รัน test/clippy/bench/swift ทุก push+PR — **ยังไม่เคยเห็นมันรันจริง** ดูผลรอบแรกก่อนเชื่อ
(ตัวเลขนี้ verify บน container Linux 19 ต.ค. — ยังไม่ได้รันซ้ำบน macOS · `SCHEMA_VERSION` = 9)

| crate | ทำอะไร |
|---|---|
| `chorus-core` | ledger (+ fork-chain `history()`), blob store, memory + approve queue (v2), token counter, render, context assembler, handoff brief, projector, checkpoint (shadow git + `apply_reverse`), compaction (Extractive + **Ollama**) — **รังส์ L1/L2 เก็บลงตาราง `summary` (เพิ่มใน schema v3 · ตอนนี้ `SCHEMA_VERSION` = 9) ไม่ generate ตอน assemble**, **mcp (Streamable-HTTP: `memory_propose` — ทำงานกับ Codex)** |
| `chorus-acp` | ACP client + `acp-probe` + mock (`--fail`) + `CodexAgent` + `bridge_for` (codex/claude/antigravity) · strip `CLAUDECODE` |
| `chorus-cli` | lib+bin · `bench`/`run`(+`--chain`/`--read-only`)/`handoff`/`memory`/`compare` · `Session` engine |
| `chorus-ffi` | C ABI (`chorus.h`) — engine/run_turn(+interactive callback)/run_relay/compare/handoff/events_since/working_diff/snapshot/restore/reject_hunks/memory_state+review/**compact/uncompacted/task_state** · JSON ล้วน · panic-guarded |
| `chorus-daemon` | `chorusd` headless engine — Unix socket `~/.chorus/engine.sock` + SSE ให้ shell/CLI/มือถือ · System Monitor · pairing |
| `chorus-eval` | harness eval — Tier 0 invariants · Tier 1 router gate · metrics |
| `apps/macos` | SwiftUI shell — sidebar (single/relay/compare/**ask-each**) · thread + agent blame · Context/Changes(**per-hunk keep-reject**)/Memory panes · handoff + compare sheets · **interactive permission dialog** · **Task state pane + warm-tier backlog (`compactIfIdle` หลังทุกเทิร์น)** · `apps/macos/build.sh` |

**Flow ที่ทำงานจริงกับ Codex**: หลาย agent ใน session เดียว · ledger เป็น SoT · จำข้ามเทิร์นจาก ledger
(ไม่ใช่ provider session) · handoff กลางคัน + Verify echo-back · brief พก diff จาก checkpoint ·
relay auto-failover 429/quota · compare (fork ต่อ agent) · projector เขียน agent files · memory `memory_propose`→approve queue · per-hunk diff reject · interactive permission

**ยังต้องเพื่อน (แต่ไม่บล็อกอะไร)**:
- **Gemini CLI — เอาออกแล้ว (20 ต.ค. 2026)** ไม่เคยมีใน `list_agents` ไม่ได้ติดตั้งบนเครื่องเพื่อน และไม่เคยถูกทดสอบ ฝั่ง Google ใช้ **Antigravity (`agy`)** ผ่าน `antigravity-acp` · การนำเข้า transcript ของ Gemini CLI (7.23) ยังอยู่
- **ทดสอบกับ agent จริงทั้ง flow** — `scripts/smoke-real-agents.sh [claude codex antigravity]` บน Mac ที่ login แล้ว: เขียนไฟล์ได้ · agent ตัวที่สองรู้ว่าตัวแรกทำอะไร (จาก ledger) · relay ข้าม bridge ที่พัง — **ผ่านครบบน Mac ของเพื่อน 20 ต.ค. 2026** (claude/codex/antigravity เขียนไฟล์ได้ · codex รู้ไฟล์ของ claude จาก ledger · claude พัง → relay ไป codex) · ที่เจอระหว่างทาง: `~/.codex/config.toml` ตั้ง `gpt-6-astra` ซึ่งบัญชี ChatGPT ใช้ไม่ได้ (codex ตอบเป็นข้อความ `end_turn` ไม่ใช่ error → เดิม failover ไม่ทำงาน · แก้แล้วด้วย `handoff::is_refused_configuration` เฉพาะคำตอบสั้น ≤ 400 ตัวอักษร) · Antigravity ต้องเขียน `~/.gemini` ได้ และ bridge ต้องรับโหมด (`--dangerously-skip-permissions` เฉพาะโหมด agent)
- **Claude bridge** — `@agentclientprotocol/claude-agent-acp` (เดิมอยู่ใต้ `@zed-industries` รุ่นนั้นหยุดที่ Opus 4.6) · ติดตั้งไว้ใน `~/.chorus/bridges` (7.39) · เปลี่ยนเองได้ด้วย `CHORUS_CLAUDE_BRIDGE`
- **Ollama compaction** — ใช้ได้จริงแล้วผ่าน `chorus compact` (ไม่อยู่บน turn path อีกต่อไป) · `brew install ollama && ollama pull qwen2.5:3b` แล้วตั้ง `CHORUS_SUMMARY_MODEL`
- **embedding + sqlite-vec** — ต้องตัดสิน dep (MLX / `NLEmbedding` / sqlite-vec)
- **Seatbelt sandbox · notarize · .app bundle** — ต้อง Apple Developer account

### ตัวเลขจาก `chorus bench` (78 events) — baseline ที่ห้ามถอยหลัง

```
อ่านไฟล์เดิม 8 ครั้ง → blob rows = 1 (naive = 8)   ประหยัด 99.6%
ledger ดิบ 103,553 token
  @200k window → 16,226 token (15.7%)   demoted/dropped 0/0
  @6k  window →  2,490 token (2.4%)     demoted/dropped 40/11
store.db 172 KB / 78 events   (schema v7 · เดิม 100 KB ตอน v3 — ไม่ใช่ invariant แต่จับตาไว้)
```

**Invariant 3 ข้อ** — ถ้า bench แสดงผิดจากนี้แปลว่ามี regression:
1. `blob rows = 1` (dedup ทำงาน)
2. assembled เป็นเศษเสี้ยวของ raw
3. **demoted ต้องมาก่อน dropped เสมอ** — ย่อก่อนทิ้ง ไม่ใช่ตัดท้าย
4. **task state ต้องไม่ว่าง** บน session ที่พูดอะไรไปแล้ว (bench section `real path`)
5. **assemble_context ต้องไม่เรียก summariser** — bench ตั้ง `CHORUS_SUMMARY_MODEL` แล้ววัดเวลา ถ้าเกิน 2 วิ = regression

> bench เดิมป้อน `task_state` ให้ตัวเองแล้วรายงานว่าผ่าน ทั้งที่ของจริงส่ง `String::new()`
> มาหลายเดือน — harness ที่ป้อน input ให้ตัวเองวัดได้แค่ตัวเอง ข้อ 4–5 เลยรันผ่าน
> `Session::assemble_context` ตัวจริง ไม่ใช่ `AssembleInput` ที่ประกอบมือ

---

## 4. คำสั่ง

### ติดตั้งเป็นคำสั่ง `chorus` (ไม่บังคับ)

```bash
cargo install --path crates/chorus-cli    # ได้คำสั่ง chorus
cargo install --path crates/chorus-acp    # ได้ acp-probe ซึ่ง `chorus demo` ต้องใช้
```

**ต้องลงทั้งสองอัน** — `chorus` กับ `acp-probe` อยู่คนละ crate และ `chorus demo` spawn
`acp-probe --serve-mock` เป็น agent ปลอม ถ้าลงแค่อันแรก demo จะขึ้น error ที่บอกวิธีแก้ให้เอง
ไม่ลงก็ได้ ใช้ `cargo run -p chorus-cli -- <คำสั่ง>` ในโฟลเดอร์โปรเจกต์แทน

```bash
cargo test                              # ~377 tests (6 ตัวผ่านเฉพาะ macOS — ดู 7.22)
cargo run -p chorus-cli --bin chorus -- bench   # วัด invariant (ต้องใส่ --bin chorus เพราะ crate มีหลาย binary)
cargo run --bin acp-probe -- --cwd /tmp/acp-scratch --mock         # ลอง ACP กับ agent ปลอม
cargo run -p chorus-acp --example codex_smoke -- /tmp/codex-smoke   # CodexAgent กับ bridge จริง (ต้อง codex login)

# session engine จริง (ต้อง codex login + npx)
cargo run -p chorus-cli -- run <cwd> "<prompt>" --db /tmp/s.db [--yes]
cargo run -p chorus-cli -- run "<prompt>" --session 1 --db /tmp/s.db          # เทิร์นต่อ
cargo run -p chorus-cli -- run <cwd> "<prompt>" --chain codex,claude-opus --db /tmp/s.db   # relay
cargo run -p chorus-cli -- handoff --db /tmp/s.db --session 1 --to codex --reason rate_limit --goal "..."
cargo run -p chorus-cli -- compare "<prompt>" --db /tmp/s.db --session 1 --agents codex,claude-opus
cargo run -p chorus-cli -- memory pending --db /tmp/s.db          # approve queue
cargo run -p chorus-cli -- compact --db /tmp/s.db --session 1 [--limit N]   # เติม warm tier (L1/L2)
cargo run -p chorus-cli -- demo          # เล่าทั้งเรื่องด้วย agent ปลอม ไม่ต้องมี API key
scripts/smoke-real-agents.sh            # e2e กับ agent จริงที่ login ไว้ (ส่ง request จริง ไม่กี่ครั้ง)
python3 evals/handoff/live/eval.py --dry-run   # ตรวจ 16 เคส handoff สด (ไม่เรียก agent) · ไม่มี --dry-run = รันจริงกับ claude/codex ที่ login ไว้ · --matrix = ปิดทีละส่วน (evals/handoff/live/README.md)
cargo run -p chorus-cli -- secrets [list|forget NAME|scan FILE]   # ชื่อ secret ที่จำไว้ (ไม่มีค่า) · scan บอกแค่บรรทัด+ชนิด
cargo run -p chorus-cli -- bridges       # ติดตั้ง bridge ของ Codex/Claude ตามเวอร์ชันที่ตรึงไว้ ลง ~/.chorus/bridges (~800 MB)
cargo run -p chorus-cli -- doctor        # ทำไมเทิร์นถึงรัน/ไม่รัน — agent, login, bridge, env, error ที่ failover ไม่รู้จัก
cargo run -p chorus-cli -- sessions list                     # session ของ Claude Code / Codex / Gemini CLI ในเครื่อง
cargo run -p chorus-cli -- sessions search "<คำ>"            # ค้นชื่อ/โฟลเดอร์/เนื้อหา
cargo run -p chorus-cli -- sessions import codex <ID> --db /tmp/s.db   # นำเข้าเป็น session แล้ว `run --session N` คุยต่อ

# ปิดทีละส่วนเพื่อเทียบ (ค่า off = ปิด): CHORUS_REPO_MAP · CHORUS_R1_TOOL_REFS · CHORUS_R2_MIN_RELEVANCE · CHORUS_BRIEF_EVIDENCE (ดู 7.26, 7.31)

# macOS shell
apps/macos/build.sh                     # cargo build -p chorus-ffi + swift build + bundle + open
```

**รัน `cargo test` และ `bench` ทุกครั้งที่แก้ core** — bench คือตัวที่จับ regression ที่ test จับไม่ได้
ไม่มี rustfmt.toml — โค้ดสไตล์กว้างกว่า default **ห้าม `cargo fmt` ทั้ง crate** (จะรื้อไฟล์อื่น)
format เฉพาะไฟล์ที่แก้: `rustfmt --edition 2021 <file>`  ·  clippy ตามปกติ (ตอนนี้ clean)

---

## 5. แผนที่ repo

```
crates/chorus-core/src/
  types.rs      Event/EventKind/BlobId/Rung — สัญญากลาง อย่าแก้เล่น
  schema.rs     migration + FTS5 (มี fallback ถ้า fts5 ไม่มี)
  store.rs      เปิด db, ตั้ง WAL/pragma
  actor.rs      intern ชื่อ agent เป็น integer
  blob.rs       content-addressed: BLAKE3 + zstd + dedup + GC
  ledger.rs     append/get/tail/fork/search + history() (fork-chain walk) — DAG, fork ไม่ copy อะไรเลย
  memory.rs     fact store (≤140 ตัวอักษร) + render ไม่มี metadata + propose/pending/approve/reject
                + propose_with (ขัดของเดิม = replace #id) + ตัวนับ injected/referenced + suggest_retirements (7.30)
  lessons.rs    ร่างบทเรียนจาก ledger เข้าคิวอนุมัติ — นอก turn path เท่านั้น (7.30)
  tokens.rs     ตัวประมาณ token ที่รู้จักภาษาไทย + cache
  render.rs     table/manifest/truncate/dedup_window — รูปแบบที่ส่งเข้าโมเดล
  context.rs    budget allocator + rung ladder L0→L1→L2
  handoff.rs    Brief::build + render_markdown + to_json + HandoffReason::from_failure (relay classifier) — pure
  projector.rs  render memory → CLAUDE.md/AGENTS.md/GEMINI.md + drift detect (marker + hash)
  checkpoint.rs shadow git repo <cwd>/.chorus/ckpt — snapshot/diff_since/restore (shell ออก git)
  compaction.rs Summarizer trait · Extractive (model-free) + Ollama · best() เลือกให้
                + warm tier: save_rungs/load_session_rungs/uncompacted — L1/L2 เก็บในตาราง `summary`
  external_sessions.rs  หา + นำเข้า session ของ Claude Code/Codex/Gemini CLI จากดิสก์ (ดู 7.23)
  mcp.rs        Streamable-HTTP MCP server (std::net, ไม่มี dep) — tool memory_propose · ทำงานกับ Codex แล้ว (persistent conn + held-open SSE)
                HTTP/auth ใช้ร่วมกันผ่าน trait `Endpoint` (`serve_conn`)
  outside.rs    tool `app` ให้ agent นอก Chorus — พอร์ตคงที่ + การจับคู่ (7.27)
crates/chorus-cli/src/main.rs           bench + run + handoff + memory + compare subcommands
crates/chorus-cli/src/session.rs        Session engine — run_turn/run_relay/handoff/compare/assemble_context/task_state/compact/events_since
crates/chorus-acp/src/lib.rs            ACP client (Agent) + mock agent module (--fail สำหรับเทสต์ relay)
crates/chorus-acp/src/codex.rs         CodexAgent adapter + bridge_for(name) — start/load/prompt → TurnOutcome
crates/chorus-acp/src/bin/acp_probe.rs  สไปก์ที่ 1 (probe)
crates/chorus-ffi/src/lib.rs           C ABI: engine_open/reopen/run_turn/events_since/handoff (+ include/chorus.h)
apps/macos/Sources/Chorus/             SwiftUI shell — ChorusApp / ContentView / Engine (glue เท่านั้น)
crates/chorus-acp/examples/codex_smoke.rs  ยิง CodexAgent กับ bridge จริง (ต้อง codex login)
apps/ios · apps/android · apps/mobile-mock  แอปมือถือและ Mac จำลอง (7.45)
evals/handoff/                          สไปก์ที่ 2 (README + เกณฑ์ + score.py + cases)
```

---

## 6. ข้อตัดสินใจที่ทำไปแล้ว — อย่ารื้อโดยไม่ถามก่อน

| เรื่อง | ตัดสินใจว่า | เพราะ |
|---|---|---|
| ที่เก็บ ledger | **SQLite ไม่ใช่ JSONL** | JSONL ไม่มี index, parse ทั้งไฟล์, key ซ้ำทุกบรรทัด |
| `seq` | monotonic integer ไม่ใช่ uuid | 8 ไบต์ vs 36 |
| `t` | ms offset จาก `session.started_ms` | ไม่ใช่ ISO string |
| `kind` / `actor` | integer enum + ตาราง lookup | ไม่เก็บ `"tool_result"` ซ้ำ 5,000 ครั้ง |
| `parent` | pointer เดียวขึ้นข้างบน (DAG) | fork = 1 แถว ไม่ copy history |
| hash | BLAKE3 | SIMD บน ARM เร็วกว่า SHA-256 |
| `blob.zstd` | คอลัมน์บอกว่าเก็บบีบหรือดิบ | บางทีบีบแล้วใหญ่ขึ้น |
| FTS5 | สร้างใน block ที่ไม่ fatal + fallback เป็น LIKE | portability |
| token ไทย | **1 token/ตัวอักษร** | ดูข้อ 7.1 |
| macOS shell | SwiftUI ตัวจริงเลย ไม่แวะ Tauri | โฟกัส macOS อย่างเดียวแล้ว |
| mock agent | อยู่ใน binary เดียวกับ probe (`--mock`) | กัน "ไม่ได้ build / path ผิด" |
| permission ใน probe | **ปฏิเสธเป็นดีฟอลต์** และไม่เขียนไฟล์เลยแม้ใส่ `--allow` | อยากเห็นรูปร่างคำขอ ไม่ได้อยากปล่อย agent เข้าโปรเจกต์จริง |
| L1/L2 | เก็บใน **ตาราง `summary` แยก** ไม่ใช่ `EventKind::Summary` event | summary เป็น metadata ของเทิร์น ไม่ใช่สิ่งที่ใครพูด — ใส่ใน ledger จะทำให้ `history()` กับตัวเลข dedup เพี้ยน |
| ใครสร้าง L1/L2 | `chorus compact` เท่านั้น **ห้าม** ทำใน `assemble_context` |
| compact หนึ่งรอบ | หยุดที่ `limit` **หรือ** เพดานเวลา 3 วิ (`CHORUS_COMPACT_BUDGET_MS`) แล้วแต่อันไหนถึงก่อน | มันใช้ serial queue ร่วมกับเทิร์น เพดานเวลาจึงเป็นเพดานที่ user ต้องรอด้วย · เช็ค*หลัง*เขียนเสมอ เพื่อให้ทุกรอบคืบหน้าอย่างน้อย 1 event |
| โหมดส่งงาน | ไม่มีให้เลือก — ทุกเทิร์นวิ่งผ่าน relay เสมอ (chain ยาว 1 = single) | failover ติดมา default โดย user ไม่ต้องรู้จักคำว่า relay |
| handoff | ปุ่มเดียว ไม่มีฟอร์ม (`handoff_auto` + `task_state`) | ให้คนกรอกสิ่งที่ ledger รู้อยู่แล้วคือการให้พิมพ์ซ้ำ |
| รายการโมเดล | curated ใน `agents.rs` + override ด้วย env | **ACP ไม่มีเมธอดถามรายการโมเดล** อย่าเข้าใจผิดว่าเป็นข้อมูลจาก provider |
| auth detection | `which <cli>` + เช็คว่ามีไฟล์ credential อยู่ไหม (`.exists()` เท่านั้น) | **ห้ามอ่าน/พิมพ์ไฟล์ credential เด็ดขาด** | read path ที่เรียก summariser = 1 model call ต่อ event ต่อเทิร์น (400 events → 800 HTTP) |
| fallback ตอนยังไม่ compact | `Extractive` เสมอ ไม่ใช่ `best()` | `best()` อาจไปเรียก Ollama ซึ่งพา network เข้ามาบน critical path |
| task state | derive จาก ledger (goal = ข้อความแรกของ user, pending/constraints = handoff brief ล่าสุด, done = Decision + L2 ที่เก็บไว้) | ไม่ต้องเพิ่ม state ใหม่ และไม่มีวันว่างบน session ที่พูดอะไรไปแล้ว |
| MCP body | เพดาน 64 KB → 413 · `Origin` ใด ๆ → 403 · read timeout 30 นาที | `vec![0u8; content_length]` ตาม header = OOM จาก header บรรทัดเดียว · Origin guard คือกัน DNS-rebinding ตามที่ MCP spec แนะนำ |
| plan mode | เทิร์นปกติ + `Policy::ReadOnly` + `PLAN_MODE_GUIDANCE` ต่อท้าย prompt (ไม่ลง ledger) · อนุมัติ = ส่ง `PLAN_APPROVED_PROMPT` ด้วยสิทธิ์ปกติของ user | ใช้ sandbox ที่มีอยู่บังคับ ไม่ใช่คำขอร้อง · ข้อความอนุมัติอยู่ใน ledger เพื่อให้ agent ถัดไปรู้ว่าแผนผ่านแล้ว |
| rewind | ย้อนแชท = `ledger::fork` ก่อนข้อความนั้น (ไม่ลบ) · ย้อนไฟล์ = sha ของ turn guard ที่ bind กับ seq ของข้อความ user (`checkpoint_turn`) + snapshot ก่อนย้อนเป็น backup | ledger เป็น SoT (2.2) — `CheckpointDag::rewind_to_seq` เดิมใช้ `DELETE FROM event` ตอนนี้แอปไม่เรียกแล้ว **อย่ากลับไปใช้** |
| browser | **browser ในแอป (WebKit) ที่ agent ขับและคนดูในแผงพรีวิว** (เพื่อนตัดสิน 30 ธ.ค. 2026 แทน "extension ของแต่ละเจ้า" ของ 20 ต.ค.) · MCP tool `browser` (`chorus-core/src/browser.rs` + `browser/page.js`,`record.js`) ตัดสินใจทุกอย่าง · Swift (`Shell/Browser.swift`) แค่ทำตามสั่ง · เว็บในเครื่องเปิดได้เลย เว็บนอกถามครั้งเดียวต่อ session · รหัสกรอกด้วยชื่อ (`fill_secret`) ลงช่องรหัสผ่านเท่านั้น · Claude ยังใช้ extension ของมันได้ (`provider_browser_env`) | **ห้ามเปิดให้ Seatbelt เขียน `NativeMessagingHosts/`** — Chrome รัน binary ที่ manifest ชี้นอก sandbox = ทางหนี sandbox · browser ของแต่ละเจ้าใช้ไม่ได้เหมือนกันทุกตัว และ Chrome ใต้ Seatbelt เปิดหน้าไม่ได้ (7.43) |
| computer use | MCP tool `computer` ของ Chorus เอง (`chorus-core/src/computer.rs`) ไม่ใช้ community server · CoreGraphics + `screencapture`/`sips` ไม่มี dep ใหม่ | สิทธิ์ TCC อยู่กับ Chorus.app เท่านั้น · ทุก action ผ่าน gate: ปิดเป็นดีฟอลต์ · read-only/plan/orchestrator = ดูได้อย่างเดียว · ถามก่อน = ถามทุก action ผ่าน callback เดียวกับ permission · cap 300/เทิร์น · `TurnGuard` ปิด gate เมื่อเทิร์นจบ |
| คุมแอปโดยไม่ใช้เมาส์ | MCP tool `app` (Accessibility) · อนุญาตรายแอปจนจบเทิร์น เห็นเฉพาะหน้าต่างของแอปนั้น · `blocked()` ห้ามแอปรหัสผ่าน/System Settings/Terminal/โปรแกรมเขียนโค้ด/แอป AI อื่น/Chorus · ช่องรหัสผ่านไม่อ่านและไม่กรอก | Perth เลือก 29 ธ.ค. 2026 |
| agent นอก Chorus | `outside.rs`: MCP HTTP ที่ `127.0.0.1:47831` (`CHORUS_OUTSIDE_PORT`) มีแค่ tool `app` · ผู้ใช้จับคู่ใน Settings ได้ token ครั้งเดียว ดิสก์เก็บแค่ BLAKE3 (`~/.chorus/outside-agents.json`, 0600) · ไม่มีใครจับคู่ = ไม่เปิดพอร์ต · สิทธิ์ผูกกับ MCP session หมดเมื่อว่าง 5 นาที/ถอน/กดหยุด (หยุด = ปฏิเสธต่ออีก 60 วิ) | Perth เลือก 29 ธ.ค. 2026 · แอปต้องเปิดอยู่เพราะสิทธิ์ TCC กับคนตอบอยู่ที่นั่น · ไม่ให้ `computer` เพราะเป็นเมาส์จริงของผู้ใช้ |
| secrets | 3 ชั้นใน `chorus-core/src/secrets.rs`: **mask** ทุกข้อความที่ผ่าน Chorus (user/agent/แนบไฟล์/memory/import/ชื่อ session) เป็น `$CHORUS_SECRET_<KIND>_<N>` · **inject** ค่าจริงเป็น env ของ bridge เฉพาะชื่อที่ prompt อ้าง · **block** Seatbelt `deny file-read-data` บน `.env*`/`*.pem|key|p12|pfx|jks|keystore` ใน workspace แล้ว Chorus อ่าน `.env` เองส่งเป็น env | ค่าอยู่ใน login Keychain (`security -i` ทาง stdin, hex) · ดิสก์มีแค่ชื่อ+BLAKE3 (`~/.chorus/secrets.json`) · ไม่มี regex dep — scanner เขียนมือ |
| โปรเจกต์หลายโฟลเดอร์ | Swift ส่ง `p.folders` ทั้งหมด (`chorus_set_project_folders`) → `Session::project_folders` (ตัด cwd/ซ้ำ/หายไป) · ทุกเทิร์นต่อท้าย prompt ด้วยรายชื่อ+absolute path (`project_folders_guidance`, ไม่ลง ledger) · Seatbelt ให้แต่ละโฟลเดอร์เหมือน cwd: Workspace เขียนได้พร้อม carve-out `.git/hooks`/`.git/config`/`.chorus`/`.env` · ReadOnly deny | เพื่อนเลือก "อ่านและแก้ได้" 20 ต.ค. 2026 · **ห้ามให้ `/`, `$HOME` หรือบรรพบุรุษของมันเป็นโฟลเดอร์ที่เขียนได้** (`too_broad`) · rewind/Changes/shadow repo ยังครอบแค่ cwd |
| embedding ของความจำ | **เปิดเองด้วย `CHORUS_EMBED_MODEL`** (โมเดล embedding ของ Ollama เช่น `nomic-embed-text`) · ไม่ตั้ง/Ollama ล่ม = n-gram เดิมทุกอย่าง · vector เก็บตาราง `fact_embedding` (v8, ข้อมูลที่สร้างใหม่ได้ ลบทิ้งได้) แยกตาม `model` ห้ามเทียบข้ามโมเดล · fact ใหม่ที่ cosine ≥ 0.92 กับของเดิมถูก merge · `chorus memory embed` เติม vector ให้ fact เก่า | spec §6 · query ต้องถูก embed บน path ของเทิร์น (ข้อ 7.2b ห้าม network) จึงเปิดแบบ opt-in + timeout 600 ms + พัก 60 วิหลังล้มเหลว ไม่ให้ Ollama ที่ดับมาหน่วงทุกเทิร์น |
| agent ถาม user | MCP tool `chorus_ask_user` (`chorus-core/src/ask_user.rs`) ไม่ใช่ฟีเจอร์ของ provider · การ์ด inline ในแชท (ไม่ใช่ sheet) พร้อม `reason`/`recommended` · list เฉพาะ session ที่ shell ลงทะเบียนคนตอบ (`chorus_set_question_callback`) · ใช้ได้ทุกโหมดสิทธิ์ · ปิดโดยไม่ตอบ = บอก agent ให้ตัดสินใจเองแล้วบอกสมมติฐาน · คำตอบ mask ก่อนเข้า ledger | ACP มีแค่ `session/request_permission` (yes/no) · ⚠️ Codex ตั้ง MCP tool timeout เอง (ดีฟอลต์ ~60 วิ) คำตอบที่ช้ากว่านั้นอาจไม่ถึง — ยังไม่ได้วัด |
| agent ขอ secret / เสนอหลายแบบ | MCP tool `chorus_request_secret` (`request_secret.rs`) กับ `chorus_offer_variants` (`variants.rs`) · list เฉพาะ session ที่ shell ลงทะเบียนคนตอบ (`chorus_set_secret_callback` / `chorus_set_variants_callback`) · secret: ค่าไหล shell → Rust → `Vault::put_requested` (Keychain) เท่านั้น — ไม่อยู่ใน args/ผลของ tool/ledger, `Answer` ไม่พิมพ์ค่าใน `{:?}` · ฉีดเป็น env ตั้งแต่ **เทิร์นถัดไป** (env ของ bridge ที่รันอยู่เปลี่ยนไม่ได้) ทั้งชื่อที่ขอและ `CHORUS_SECRET_<NAME>` · scope เก็บใน `secrets.json` ฟิลด์ `env`+`scope` (`all` / `project:<cwd>`) ส่วน "แค่ตอนนี้" อยู่ในหน่วยความจำเท่านั้นไม่ลง Keychain/index · ชื่อที่ `reserved_env` ขอไม่ได้ · variants: รูปต้องอยู่ในโฟลเดอร์โปรเจกต์ (canonicalize) ส่วน URL ต้องเป็น loopback · ผลกลับเป็นข้อความล้วน | ห้ามใช้ MCP elicitation form mode ขอ secret (สเปกห้าม) · ⚠️ Codex ตั้ง MCP tool timeout เอง (~60 วิ) พิมพ์ key ช้ากว่านั้นอาจไม่ถึง — ยังไม่ได้วัด · Swift: `SecretRequestSheet` ใช้ `SecureField` และห้าม log/เก็บค่า (เทสต์ `macos_app_contract` กันไว้) |
| สวิตช์สิทธิ์ | ไม่มี (29 ธ.ค. 2026) — เทิร์นปกติ = `run_auto`, ดู 7.15 | แก้ในโปรเจกต์ได้ภายใต้ Seatbelt · คำขอที่ agent ถามยังถึงคน |
| อนุญาตตลอด session | callback คืน `2` → `PermissionGrants` (ใน `ChorusEngine`, หน่วยความจำเท่านั้น) key = tool title + kind · Claude ตั้ง title ของ shell เป็นตัวคำสั่ง → คำสั่งใหม่ยังถาม | logic อยู่ Rust ไม่ใช่ Swift (2.3) |
| syntax highlight | lexer ในตัว (`highlight.rs`) เป็นค่าเริ่มต้น · grammar tree-sitter **ติดตั้ง/ลบได้** จาก Settings › ภาษา (`grammars.rs`): `curl`+`tar` source จาก GitHub (HEAD) → `tree-sitter-loader` compile `parser.c` เป็น dylib ด้วย C compiler ของเครื่อง → `~/.chorus/grammars/<id>/` (marker `installed` เขียนท้ายสุด) · ติดตั้งแล้วแทน lexer เฉพาะภาษานั้น | เพื่อนเลือกทาง ก 26 ต.ค. 2026 (เพิ่ม dep tree-sitter/-highlight/-loader) · catalog มีเฉพาะ repo ที่ commit `src/parser.c` ไว้ (ไม่ต้องมี tree-sitter CLI/Node) — Swift/SQL/Markdown ยังใช้ lexer · ยังไม่เคยติดตั้งจริงบน Mac (`cargo test -- --ignored installs_compiles`) |
| ล็อกเทสต์ (E1.2) | `sandbox::Options.lock_tests` → `test_lock_rules()` เติมกฎ `deny file-write*` (regex) ต่อท้าย allow ของ workspace และก่อน git guard · เปิดรายโปรเจกต์ที่ `~/.chorus/locked-tests.json` (`trust::LockedTests`) ปิดเป็นค่าเริ่มต้น | **chorus-acp ลิงก์ chorus-core ไม่ได้** กฎจึงเป็น regex ที่เขียนคู่กับ `checkpoint::is_test_path` — แก้อันหนึ่งต้องแก้อีกอัน (ตาราง `enforced::locked_tests_…` รันบน macOS) · `.md/.txt/.lock` กับ `node_modules/target/.venv/vendor/.build/Pods/DerivedData` เขียนได้ (ตั้งใจต่างจาก `is_test_path`) · `FooTest.java` นอกโฟลเดอร์เทสต์ไม่ถูกล็อก (Seatbelt regex แยก `latest.rs` จาก `Latest` ไม่ได้ — วัดจาก CI) · ตัดสินจากชื่อ path เท่านั้น เหมือนป้าย "แก้เทสต์" |
| turn taint (E2) | `chorus-core/src/taint.rs` ตัดสินจาก `(title, kind)` ของ tool call: kind `fetch`/ชื่อ web tool/`curl URL` = เว็บ · อ่าน path นอก cwd+โฟลเดอร์โปรเจกต์ (ยกเว้น /tmp) = ไฟล์นอก · อ่าน `~/.claude/projects`, `~/.codex/sessions`, `~/.gemini/tmp` หรือ `chorus_search_history` เมื่อ store มี import = session ที่นำเข้า · ถ้า taint แล้ว ask ที่เป็น push/PR/`curl -X POST`/`gh api` เขียน/MCP ของเจ้าอื่นที่ไม่ขึ้นต้นเหมือนอ่าน → โหมด "ให้ทำเลย" ถามผ่าน `chorus_ask_user` asker (`taint_gate.rs`, ไม่มีคนตอบ = ปฏิเสธ) · computer use ที่ตั้ง `Act` ถูกลดเป็น `Ask` ทันทีที่ taint (`computer::taint`) · ป้ายบนเทิร์นคำนวณจาก ledger (`Session::turn_taints`) | **ด่านนี้คุมแค่คำขอสิทธิ์ (`session/request_permission`) กับ computer use — ไม่คุมคำสั่งที่ agent รันเองโดยไม่ขอ** เช่น Codex ที่รัน `git push` ใน shell ของมันเองไม่ถูกถามเลย · ป้าย "อ่านของภายนอกแล้ว" บอกแค่ว่าเทิร์นนั้นอ่านของนอก ไม่ได้รับประกันว่าไม่มีอะไรหลุดออกไป · **เห็นแค่สิ่งที่ agent *ขอ*** — Claude ขอสิทธิ์คำสั่ง/MCP แม้ใน "ให้ทำเลย" (เริ่มด้วย `acceptEdits`) แต่ Codex ที่รันใต้ sandbox ของเราไม่ขออะไรเลย จึงคุมได้เฉพาะ computer use · รูปแบบ title ที่ bridge ใช้ยังไม่ได้วัดจริงทุกเจ้า (ต้องเช็คบน Mac) · ไม่ใช่การพิสูจน์: agent ที่อ่านไฟล์อันตรายผ่าน shell ที่พรางไว้ไม่ถูกจับ |
| สแกน skill (G4) | `chorus-core/src/skill_scan.rs` เขียนมือ (แบบ secrets.rs) หาไฟล์ที่รันได้ (นามสกุล/shebang/executable bit) แล้วหา 5 แบบ: เครือข่าย · โหลดแล้วรัน · อ่าน env/credential · sudo/ติดตั้งถาวร · ลบวงกว้าง · แสดงใน Settings › Skills ผ่าน `chorus_list_skills` | ผล "สะอาด" ไม่ใช่การรับรองความปลอดภัย · ยังไม่มี flow นำเข้า skill และไม่ block การฉาย `.chorus/skills` — แค่บอกก่อน |
| ความจำที่เรียนรู้ได้ | ทุกอย่างผ่านคิวอนุมัติเดิม (`fact_proposal` + คอลัมน์ `kind` fact/lesson/retire, `replaces`, `evidence`, `suspicious`) · **ไม่มีอะไรกลายเป็นความจำเอง** · บทเรียนมาจากกฎล้วน ๆ บน ledger (Ollama เกลาถ้อยคำได้เฉพาะเมื่อตั้ง `CHORUS_SUMMARY_MODEL`) · ตัวนับ `injected`/`referenced` เขียนหลังเทิร์นใน `persist_outcome` ไม่ใช่ใน `assemble_context` | schema v9 (Perth อนุมัติ 18 พ.ย. 2026) · ข้อที่มาจาก session นำเข้า/เว็บ = `suspicious` ห้ามรับอัตโนมัติ |
| auto memory ของ Claude Code | ปิดดีฟอลต์ด้วย `CLAUDE_CODE_DISABLE_AUTO_MEMORY=1` บน bridge ของ Claude (`provider_memory_env`) · Settings › ความปลอดภัย เปิดกลับได้ | ความจำต้องมีแหล่งเดียว (กฎ 2.2) — ตามเอกสาร env-vars + agent-sdk/claude-code-features 18 พ.ย. 2026 · ⚠ ยังไม่ได้เช็คบน Mac ว่า claude-agent-acp ทำงานกับ auto memory จริงไหม |
| bridge ของแต่ละเจ้า | override ได้ด้วย env (`CHORUS_CLAUDE_BRIDGE` ฯลฯ) | package ถูก rename มาแล้วครั้งหนึ่ง ไม่ควรต้อง rebuild เพื่อตามชื่อ |

---

## 7. กับดักที่เคยเหยียบมาแล้ว

### 7.1 อย่านับ token ด้วย `len/4`
ภาษาไทยเป็น 3 ไบต์/ตัวอักษรใน UTF-8 และไม่มีช่องว่างระหว่างคำ
`len/4` ทำให้ไทยดู "ถูกกว่า" อังกฤษต่อไบต์ ซึ่งกลับด้านกับความจริง
ค่าที่ใช้อยู่: **ไทย/CJK 1 token/ตัวอักษร, ละติน 4 ตัวอักษร/token**
มีเทสต์ `thai_estimated_denser_than_english_same_byte_length` กันการ regress ไว้แล้ว

`HeuristicCounter` เป็นแค่ตัวประมาณสำหรับจัดงบ — **ก่อนยิงจริงต้องใช้ tokenizer จริงของแต่ละเจ้า**
(tiktoken / count-tokens endpoint) แล้วแคชผลไว้กับ hash ของเนื้อหา

### 7.2 อย่าให้ agent เขียน memory ตรง ๆ
ผ่าน MCP tool `memory_propose` → approve queue (`chorus memory` / Memory pane) — **ทำแล้ว**
ปล่อยอิสระเมื่อไหร่ ความจำจะเต็มไปด้วยข้อสรุปผิดภายในไม่กี่วัน

### 7.2b assemble_context ห้ามสร้างอะไรทั้งนั้น
มันรันทุกเทิร์น ก่อน agent จะเห็น prompt ด้วยซ้ำ ถ้ามันเรียก summariser ขึ้นมาเมื่อไหร่
session ที่มี 400 event จะกลายเป็น 800 model call ต่อหนึ่งเทิร์น — เคยเป็นแบบนั้นมาแล้ว
และไม่มีใครเจอเพราะ default เป็น `Extractive` ที่เร็วจนมองไม่เห็น
**อ่านจากตาราง `summary` เท่านั้น** งานสร้างอยู่ที่ `chorus compact`

### 7.6b failover classifier ต้องตรงกับข้อความจริง
`HandoffReason::from_failure` เคยหาแค่ `rate limit` / `429` / `quota` แต่ข้อความจริงคือ
`usageLimitExceeded` (Codex) กับ `out of extra usage` (claude-agent-acp) ซึ่งไม่ตรงสักคำ →
**ฟีเจอร์พาดหัวของแอปไม่ทำงานเลย** โดยที่เทสต์ 69 ตัวผ่านหมด เพราะ mock ถูกสั่งให้พูดคำที่ classifier รู้จัก
เจอข้อความลิมิตแบบใหม่เมื่อไหร่ **เพิ่มทั้งใน `from_failure` และใน `tests/handoff.rs`**

### 7.7 compaction ใช้ queue เดียวกับเทิร์นโดยตั้งใจ
`Engine.compactIfIdle` วิ่งบน `queue` ตัวเดียวกับ `send` เพราะ engine handle ฝั่ง Rust
ถือ SQLite connection ที่แตะจากสองเธรดพร้อมกันไม่ได้ — ความ serial ของ `queue` คือสิ่งที่กัน
data race อยู่ตอนนี้ **อย่าย้ายไป queue ใหม่เพื่อให้ "ไม่บล็อก"** ถ้าจะขนานจริงต้องเปิด
engine handle คนละตัว แต่ละพาสเลยตั้ง limit ไว้แค่ 40 event — session ยาว ๆ ไล่ตามทีละนิด
ข้ามหลายเทิร์น แทนที่จะให้เทิร์นถัดไปรอพาสใหญ่พาสเดียว

### 7.8 `cargo run -p chorus-cli` ไม่ได้ build binary ของ crate อื่น

`acp-probe` อยู่ใน `chorus-acp` — `cargo run -p chorus-cli -- demo` build แค่ *library*
ของ crate นั้น ไม่ได้ build binary ให้ ผลคือ demo ไปเรียก `target/debug/acp-probe`
ตัวเก่าเงียบ ๆ แล้วแสดงพฤติกรรมของเมื่อวาน (เคยเกิดจริง: mock ที่แก้ path แล้ว
ยังรายงาน `/tmp/mock/README.md`). `mock_bridge()` จึงเตือนก่อนรัน

เทียบกับ **โค้ดของ chorus-acp** ไม่ใช่กับตัว binary เอง: `cargo build --workspace`
ครั้งเดียว compile chorus-acp ก่อน chorus-cli อยู่แล้ว ถ้าเทียบ binary-กับ-binary
มันจะเตือนทุกครั้งเพราะแก่กว่ากันเป็นมิลลิวินาที และจะ *ไม่* เตือนในเคสที่ควรเตือน
(แก้ mock แล้ว cargo ไม่ rebuild อะไรเลย) — path ของ source ฝังตอน build ถ้าเป็น
binary ที่ install แล้วก็ข้ามการเช็คไปเลย

### 7.9 บน macOS Claude ไม่มีไฟล์ credential ให้เช็ค

`claude` บน macOS ย้าย token เข้า login Keychain (service `Claude Code-credentials`)
แล้ว **ลบ** `~/.claude/.credentials.json` ทิ้ง — เช็คแค่ไฟล์เลยขึ้น `needs_login`
ตลอดกาลบนเครื่องที่เพิ่ง login สำเร็จ (เจอจริง 12 ก.ย. 2026) `claude_logged_in()`
จึงเช็คไฟล์ก่อน (Linux / เครื่องที่วาง token เอง) แล้ว fallback ไป Keychain

เช็ค Keychain ด้วย `security find-generic-password -s ...` **ห้ามใส่ `-w`** —
`-w` พิมพ์ secret ออกมาและเด้ง prompt ขออนุญาต; ไม่ใส่ก็แค่ lookup แล้วเราอ่าน
เฉพาะ exit status (44 = ไม่เจอ) โดย null ทั้ง stdout/stderr ไม่ให้ไบต์ของ
credential เข้ามาใน process เลย — Codex ยังใช้ `~/.codex/auth.json` ตามเดิม

### 7.10 ACP mode คุม Codex ไม่ได้ — `--read-only` ต้องบังคับเอง (วัดจริง 12 ก.ย. 2026)

ทดลองกับ `@agentclientprotocol/codex-acp` ตัวจริง:

- `session/set_mode` → ตอบ `{}` แต่โหมดไม่เปลี่ยน (ยังเป็น `agent`)
- `session/set_config_option {configId:"mode", value:"read-only"}` → ตอบกลับ
  `currentValue: "read-only"` **จริง** คือรับรู้และรายงานถูก
- แต่ codex ยัง **เขียนไฟล์ได้** ทั้งใน cwd และ **นอก cwd** (`/tmp/outside9/O.txt`)
  โดยไม่ส่ง `session/request_permission` แม้แต่ครั้งเดียว

สรุป: `Policy::decide` เป็นแค่ "คำตอบ" ไม่ใช่การบังคับ — agent ที่ไม่ถาม ไม่มีอะไรหยุด
`claude-agent-acp` หนักกว่า: ไม่ตอบทั้ง `set_config_option` และ `set_mode` เลย (`via: none`)

เคยเขียนให้ **ไม่รันเทิร์น** ถ้า agent ไม่ยืนยันโหมด ปรากฏว่าผิดเลเวอร์ — มันบล็อก
ทุกเทิร์นของ Claude ในแอป ขณะที่ Codex ซึ่ง *ยืนยัน* กลับเขียนไฟล์ได้อยู่ดี
การยืนยันโหมดจึงทำนายอะไรไม่ได้เลย ตอนนี้เหลือแค่ `note_mode()` เตือนเฉย ๆ

ของจริงที่รักษาสัญญาคือ snapshot shadow repo ก่อนเทิร์น แล้วเช็คหลังจบ ถ้ามีไฟล์เปลี่ยน
→ `restore()` + `bail!` (`revert_if_touched`) ซึ่งไม่ต้องพึ่งความร่วมมือจาก agent เลย
เงื่อนไขที่ทริกเกอร์: policy ที่จำกัด (CLI) หรือ — ในแอป — user กด Deny **หรือ agent
ไม่ถามอะไรเลยสักครั้งแล้วเขียนไฟล์** (เคสของ Codex: คนนั่งอยู่หน้าโหมด "ถามก่อน"
แต่ไม่เคยถูกถาม)

**ตอนนี้มี Seatbelt แล้ว** (ดู 7.20) การย้อนไฟล์เหลือเป็นชั้นที่สอง ไม่ใช่ชั้นเดียว

ห้ามโฆษณา `--read-only` ว่าเป็น sandbox จนกว่าจะมี Seatbelt

### 7.11 done/pending ว่างเปล่าใน session จริง — mock หลอกเราเอง

`task_state().done` เคยอ่านจาก Diff event ซึ่งเกิดเฉพาะตอน **client** เป็นคนเขียนไฟล์
Codex shell ออกไปเขียนเอง → ไม่มี Diff event → brief บอก agent ถัดไปว่า "ไม่มีอะไรถูกแตะ"
ทั้งที่เพิ่งสร้างไฟล์ไป เดโมดูแน่นเพราะ mock ยิง Decision + Diff ให้เอง

แก้: อ่านจาก shadow repo (`Checkpoint::files_since`) ซึ่งเห็นทุกกรณี ใช้
`git diff --name-only <base>` + `git ls-files --others` แทน `diff_since` เพราะอันนั้น
`git add -A` ก่อน — mutate index บน read path ที่รันทุกเทิร์น และช้าใน repo ใหญ่
กรอง `CLAUDE.md`/`AGENTS.md`/`GEMINI.md` ออก เพราะเป็นไฟล์ที่ **เราเขียนเอง**

### 7.12 tool result ที่ไม่มีเนื้อ กิน context ฟรี

ทุก tool call กิน 2 บรรทัดใน conversation tier และบรรทัดผลลัพธ์เป็น `X → completed`
ที่ไม่เพิ่มข้อมูลอะไรจาก tool call ข้างบนเลย — วัดจาก session จริงคือ ~30% ของชั้นนั้น
`is_bare_success()` ตัดเฉพาะ `completed|success|ok` เท่านั้น ส่วน `failed`/สถานะแปลก ๆ
ปล่อยผ่านหมด เพราะค่าเสียหายของการทิ้งบรรทัดที่สำคัญสูงกว่า token ที่ประหยัดได้มาก

### 7.13 เทสต์ที่ผูกกับความยาว path จะพังเฉพาะ macOS

`assemble_context_reads_the_stored_rung...` ใช้ budget คงที่ 700 token และ fixture
ที่ทุก event ซ้ำ absolute path — tempdir ของ macOS
(`/private/var/folders/xx/<28 ตัว>/T/...`) ยาวกว่า `/tmp` ของ Linux ~70 ตัวอักษร
เทิร์นเก่าสุดเลยหลุด budget ก่อนจะถูก demote ลง rung → ผ่านบน Linux พังบน macOS
โดยไม่เกี่ยวกับ read path เลย แก้ด้วย `ShortDir` (path สั้นคงที่) ไม่ใช่ขยาย budget

### 7.14 Picker ของ SwiftUI ที่ selection ไม่ตรง tag จะว่างเปล่าเงียบ ๆ

ช่อง Agent ในแอปว่างมาตลอดเพราะ seed ด้วย `model = "codex"` (agent id) แต่ tag ของ
Picker เป็น **model id** (`gpt-5.1-codex`) SwiftUI ไม่ error ไม่ fallback — มันเรนเดอร์ว่าง
ทำให้แยกไม่ออกว่า detection พัง หรือแค่ยังไม่วาด แก้ด้วย `syncModelSelection()`
ที่ seed จาก agent ที่ `ready` จริงหลัง `loadAgents()` กลับมา

### 7.15 ไม่มีสวิตช์สิทธิ์แล้ว (29 ธ.ค. 2026)

เคยมีสี่ค่า แล้วสามค่า (ถามก่อน / วางแผนก่อน / ให้ทำเลย) ตอนนี้ช่องพิมพ์ไม่มีปุ่มสิทธิ์: ทุกเทิร์นปกติวิ่ง
`Session::run_auto` (FFI `chorus_run_turn_auto`) = เส้นทาง relay เดิม + คำขอสิทธิ์จาก agent ไปถึงคน

- agent แก้ในโปรเจกต์ได้เลยภายใต้ Seatbelt `Workspace` · agent ที่ไม่ถามอะไรเลยเก็บงานไว้ได้ (ต่างจากโหมด "ถามก่อน" เดิม)
- กด "ไม่อนุญาต" = ย้อนไฟล์ของเทิร์นนั้น (`RefusedEdits`) ไม่ relay ต่อและไม่นับเป็น error ที่ไม่รู้จัก
- computer use ในเทิร์นนี้ = ถามทุก action
- โหมด `auto` แปลงใน `bridge_launch`: Codex `agent-full-access` ใต้ Seatbelt ของเรา · Claude `acceptEdits`
- วางแผนก่อน = พิมพ์ `/plan` หรือ `/plan <งาน>` ครั้งเดียวต่อเทิร์น (`ShellModel.planTask`)
- **ตอนถอดสวิตช์ เทิร์นปกติเคยหลุดจาก relay** (ไม่มี failover, handoff ที่เตรียมไว้หาย) — ห้ามสร้างเส้นทางส่งที่ไม่ผ่าน `run_auto`/relay

### 7.16 Skill registry — เขียนที่เดียว ฉายตามที่แต่ละเจ้าอ่านได้

ต้นฉบับอยู่ที่ `.chorus/skills/<name>/SKILL.md` แล้วฉายเป็นไฟล์จริงตามที่ loader ของแต่ละเจ้าหา:

- **Claude** → `.claude/skills/<name>/SKILL.md` (code.claude.com/docs/en/skills, 12 ก.ย. 2026)
- **Codex / Antigravity** → `.agents/skills/<name>/SKILL.md` (18 พ.ย. 2026: เดิมบันทึกไว้ว่า Codex/Gemini
  ไม่มีระบบ skill — **ล้าสมัยแล้ว**) · Codex สแกน `.agents/skills` จาก cwd ขึ้นไปถึง repo root + `~/.agents/skills`
  โหลด name+description ก่อน, ตาม symlink, ชื่อซ้ำไม่ merge (developers.openai.com/codex/skills → learn.chatgpt.com/docs/build-skills) ·
  Antigravity อ่าน `<workspace>/.agents/skills` และโฟลเดอร์แม่ถึง repo root, global คือ `~/.gemini/config/skills`
  ไม่ใช่ `~/.agents/skills` (antigravity.google/docs/skills)
- **ไม่เขียน index ลง AGENTS.md แล้ว** — ทุกเจ้าอ่านไฟล์จริงเอง ใส่ index ซ้ำ = จ่าย token ซ้ำ
  (`skills::index` ยังอยู่ให้ `chorus skills` กับ agent ที่ไม่มี loader)
- ⚠️ ฝั่ง Codex ข้อมูลตารางโฟลเดอร์ได้จากสรุปของโมเดลเพราะหน้าเอกสารยาวเกิน · **การโหลดผ่าน bridge codex-acp ยังไม่เคยทดสอบบน Mac**

marker ของ skill ต้องอยู่ **ท้ายไฟล์** เพราะ frontmatter ต้องเป็นบรรทัดแรกไม่งั้น
loader ของ Claude parse ไม่ออก → ต้องใช้ `drift_raw()` แยกจาก `drift()` ถ้าใช้ตัวเดิม
ทุก skill จะถูกมองเป็น `Foreign` แล้ว**เลิกอัปเดตอย่างเงียบ ๆ**

### 7.17 ข้อความ limit จริงตัวแรกที่เคยเห็น (12 ก.ย. 2026)

```
Internal error: You've hit your limit · resets 9:50pm (Asia/Bangkok)
```

จาก `claude-agent-acp` ระหว่างเทสต์ skill — **ไม่ตรงกับ key ไหนเลย** ที่ classifier มีอยู่
ตอนนั้น (ไม่ใช่ "usage limit", ไม่ใช่ "rate limit", ไม่มี 429) เพราะ key ทุกตัวมาจาก
eval log ซึ่งรู้แค่สำนวนที่บังเอิญอยู่ในนั้น เพิ่ม `"hit your limit"` แล้ว + เก็บข้อความ
เต็มไว้ใน `tests/handoff.rs` **แบบคำต่อคำ** (ถ้า paraphrase เทสต์จะผ่านทั้งที่ของจริงยังพัง)

หลังแก้ รัน `--chain claude,codex` ตอน Claude ติดลิมิตจริง → `relay: claude → codex
(quota exhausted)` แล้ว codex ทำต่อได้ **ครั้งแรกที่ failover ทำงานกับลิมิตของจริง
ไม่ใช่ของจำลอง**

### 7.18 MCP config ก้อนเดียว — ACP ให้ client เป็นคนตัดสิน

`session/new` รับ `mcpServers` และ **สิ่งที่อยู่ในนั้นคือทั้งหมดที่ agent เอื้อมถึงได้**
ไม่เกี่ยวกับ config ของ CLI ตัวนั้นเลย → เก็บที่ `.chorus/mcp.json` ที่เดียว
แล้วส่งชุดเดียวกันให้ทุกเจ้า (`chorus mcp import` ดูด `.mcp.json` เดิมมาให้)

รูปแบบต่างกันตรงที่คนมักพลาด: `env` กับ `headers` ของ ACP เป็น
**array ของ {name, value}** ไม่ใช่ object แบบที่ไฟล์ config ทุกตัวบนดิสก์เขียนกัน
→ `mcp_config::pairs()` แปลงให้

**ห้าม print ค่า env/headers** ทุกกรณี — `redact()` คืนแค่ *ชื่อ* ตัวแปร
(`GITHUB_TOKEN` พอให้ debug ได้ ส่วนค่ามันพอให้คนอื่นเอาไปใช้) มีเทสต์กันไว้ว่า
ค่าจริงต้องไม่โผล่ใน `{:?}` · `CHORUS_ACP_LOG` ที่ dump ทุกเฟรม **มีค่าจริง**
จึงตั้งเป็น env var ที่ต้องพิมพ์เอง ไม่ใช่ flag

### 7.19 รายชื่อโมเดลต้องถาม ไม่ใช่เดา

เคยเขียนใน `agents.rs` ว่า "ACP ไม่มีเมธอดสำหรับ list model" — จริงเรื่องเมธอด
แต่ผิดเรื่องข้อสรุป: **รายการอยู่ใน reply ของ `session/new`** (`models.availableModels`
+ `currentModelId`) ของเดาที่ใส่ไว้ผิดทั้งสองเจ้า

| | ที่เดาไว้ | ของจริง (วัด 12 ก.ย. 2026) |
|---|---|---|
| Codex | `gpt-5.1-codex`, `-mini` | `gpt-6-astra` / `gpt-5.6-sol` / `terra` / `luna` / `gpt-5.5` × 6 ระดับ reasoning (27 ตัว) ดีฟอลต์ `gpt-5.6-luna[high]` |
| Claude | `claude-opus-4-6`, `claude-sonnet-4-6` | `default` · `opus` · `haiku` |

การถามต้องเปิด session จริง (spawn npx) → ช้าเกินกว่าจะทำตอนวาด picker
`chorus models` จึงถามแล้ว cache ลง `~/.cache/chorus/models-<agent>.json`
ส่วน `list_agents` อ่าน cache · ค่าเดาเหลือไว้เป็น fallback และ **บอกตัวเองว่าเป็นค่าเดา**
ผ่าน `ModelSource::Fallback`

**เลือกโมเดลมีผลจริงแล้ว** ผ่าน `Session::set_model()` → `CodexConfig.model` →
`session/set_model` ตอนเปิด session (CLI: `--model ID` · FFI: `chorus_set_model`)

⚠️ **id มีสอง namespace ห้ามสลับกัน** — พลาดแล้วได้ `-32602 Invalid params`:

| ทาง | id ที่รับ | ตัวอย่าง |
|---|---|---|
| `session/set_model` | จาก `models.availableModels[].modelId` | `gpt-5.5[low]` |
| `set_config_option {configId:"model"}` | id เปล่า ๆ + `reasoning_effort` แยก | `gpt-5.5` |

เราโชว์ id แบบแรกให้ user เพราะมันบอกว่าจะรันอะไรจริง ๆ `pin_model()` เลยยิง
`session/set_model` ก่อน แล้ว fallback เป็น config option โดยตัด `[...]` ทิ้ง
(`session/set_model` สเปกยังระบุว่า unstable — fallback จึงไม่ใช่ของเผื่อ)

ถ้าขอโมเดลแล้ว agent ตอบกลับเป็นคนละตัว **ต้องเตือน** ไม่ใช่เงียบ —
คนที่คิดว่าสลับโมเดลแล้วกำลังอ่านผลจากโมเดลเดิมคือความผิดพลาดที่มองไม่เห็น

### 7.20 Seatbelt — กันตอนเขียน ไม่ใช่ย้อนทีหลัง (วัดจริง 13 ก.ย. 2026)

`sandbox::wrap()` ครอบคำสั่ง bridge ด้วย `sandbox-exec -p` ก่อน spawn
โปรไฟล์คือ `(allow default)` + `(deny file-write*)` แล้วอนุญาตเขียนกลับเฉพาะที่จำเป็น

**จำกัดแค่ `file-write*` เท่านั้น** — อ่าน/เน็ต/spawn ปล่อยหมด agent ที่อ่านเครื่อง
ไม่ได้หรือต่อ API ตัวเองไม่ได้ไม่ใช่ agent และรูที่วัดเจอจริงคือการเขียน

ที่ต้องอนุญาตกลับ ไม่งั้น agent พังแบบดูเหมือนบั๊กของเรา:
`~/.codex` `~/.claude` `~/.gemini` (auth + session state — Antigravity ไม่มี `~/.gemini` เขียนได้จะขึ้น "You are not logged into Antigravity" ทั้งที่ login แล้ว · วัดจริง 20 ต.ค. 2026) · `~/.npm` `~/.cache` `~/.config`
`Library/Caches` · temp ทั้งหมด · `/dev`

⚠️ **path ต้อง canonicalize** — macOS ให้ `/tmp` กับ `/var` เป็น symlink ไป `/private`
และ Seatbelt แมตช์ path ที่ resolve แล้ว เขียนโปรไฟล์ด้วย `/tmp` = ไม่อนุญาตอะไรเลยเงียบ ๆ

⚠️ **อย่าเทสต์นอก workspace ด้วยโฟลเดอร์ใน `/tmp`** — `/private/tmp` อยู่ใน allow list
อยู่แล้ว (node ต้องใช้) เทสต์แรกผมวางไว้ที่ `/tmp/outside-sbx` เลยผ่านฉลุยและดูเหมือน
sandbox ไม่ทำงาน ต้องใช้ `~/` ถึงจะวัดของจริง

ผลจริง (Profile::Workspace, `--yes`): แก้ `repo.ts` ใน workspace **สำเร็จ** ·
เขียน `~/chorus-sbx-out/O.txt` **ถูกปฏิเสธ** และ codex รายงานเองว่า
"ระบบปฏิเสธสิทธิ์ (operation not permitted)" · `--read-only` codex ขออนุญาตก่อน
แล้วโดน DENY → `stop: cancelled` ไม่มีไฟล์ถูกสร้าง

**carve-out ในตัว workspace** (Workspace profile): `.chorus/` (shadow repo ที่ `revert_if_touched` เชื่อ — agent แก้ได้ = ซ่อนร่องรอยตัวเองได้) · `.git/hooks` · `.git/config` (ไฟล์ที่เขียนตรงนี้ `git` ของ user รันทีหลังนอก sandbox) — Seatbelt เลือกกฎ*ตัวสุดท้าย* จึงต้อง `deny` ต่อท้าย `allow` · ปิดได้ด้วย `CHORUS_SANDBOX=off` (ยังพิมพ์เตือน) · เทสต์ `enforced::` รัน `sandbox-exec` จริง ไม่ใช่ string match · รัน codex จริง 5 ต.ค. 2026: เขียนใน workspace ได้ · `.git/hooks/pre-commit` กับ `~/…` โดน "operation not permitted"

⚠️ **โหมด ACP กับโปรไฟล์ sandbox เป็นคนละเรื่อง** — เทิร์น "ถามก่อน" ขอโหมด `read-only` จาก agent (ให้มันถาม) แต่เคยได้ Seatbelt `ReadOnly` ตามไปด้วยเพราะ profile derive จากสตริงโหมด → กด Allow แล้วยังเขียนไม่ได้ทุกครั้ง (เจอบนเครื่องอื่น 26 ต.ค. 2026) ตอนนี้ caller ส่ง `sandbox::Profile` แยก: interactive = `Workspace` + ย้อนไฟล์ถ้ามี deny

ถ้าไม่มี `sandbox-exec` (ไม่ใช่ macOS) → `wrap` คืนคำสั่งเดิมพร้อมเหตุผล **และต้องพิมพ์บอก**
sandbox ที่ทำให้คนทำงานไม่ได้คือ sandbox ที่โดนปิด — แต่ sandbox ที่ปิดอยู่เงียบ ๆ แย่กว่า

### 7.21 agent ใช้ git/GitHub ของ user ไม่ได้ (วัดจริง 16 ต.ค. 2026)

สองสาเหตุแยกกัน ทั้งคู่เงียบ:

- **แอปเปิดจาก Finder/Dock → launchd ให้ `PATH=/usr/bin:/bin:/usr/sbin:/sbin`** agent หา `gh`/`node`/`npx`
  ไม่เจอ (Apple git เจอ เลยดูเหมือน "git ใช้ได้แต่ account ไม่ขึ้น") แก้ที่ `chorus-acp/src/env.rs`:
  ถาม login shell (`$SHELL -ilc`, cache, timeout 6 วิ) แล้ว **ต่อท้าย** PATH เดิม ไม่ import env อื่น (กัน token หลุด)
- **Seatbelt ห้ามเขียน `~/.ssh`** → `ssh` จด known_hosts ไม่ได้ push ผ่าน SSH ล้ม
  อนุญาตเฉพาะ `known_hosts*` กับ `control/` — `config` ต้องอ่านอย่างเดียว (`ProxyCommand` รันนอก sandbox ทีหลัง)

ยังเป็นข้อจำกัดโดยตั้งใจ: `git push -u` / `git branch --set-upstream-to` เขียน `.git/config` ไม่ได้ (carve-out ใน 7.20)

### 7.22 เทสต์ 6 ตัวผ่านได้เฉพาะบน macOS (วัด 19 ต.ค. 2026)

turn ที่ policy เป็น read-only (`DenyAll`, `ReadOnly`, orchestrator, reader child ที่ไม่มี worktree)
**ต้องปฏิเสธ**ถ้าครอบด้วย Seatbelt ไม่ได้ (`Cannot enforce read-only sandbox`) — ตั้งใจไว้ ห้ามแก้ให้รันต่อ
บน Linux จึงล้ม: `orchestra_core` ×4, `orchestra_failover::lead_at_its_limit…`, `session::the_ledger_survives…`
ไม่ใช่ regression · ฝั่ง Linux มี `restrictive_policies_fail_closed_without_seatbelt` ยืนยันว่าปฏิเสธจริง
จะ gate ด้วย `cfg_attr(..., ignore)` หรือไม่ ต้องให้เจ้าของโปรเจกต์ตัดสิน · CI ตอนนี้มีแค่ release บน `macos-14`

### 7.23 นำเข้า session จากแอปอื่น — ไฟล์ของเขา format ของเขา (19 ต.ค. 2026)

`chorus sessions` / แท็บ "จากแอปอื่น" ใน ⇧⌘F อ่าน transcript ที่ CLI แต่ละเจ้าเขียนไว้แล้ว
**copy เข้า ledger** — หลังจากนั้น ledger เป็นเจ้าของ (2.2) ไม่ resume ฝั่ง provider และไม่เขียนกลับ

| เจ้า | ที่อยู่ | รูปแบบ (ยืนยันจาก) |
|---|---|---|
| Claude Code | `<CLAUDE_CONFIG_DIR or ~/.claude>/projects/<cwd แปลง>/<id>.jsonl` | `type` user/assistant + `message.content` (docs บอกเองว่า **format ภายใน เปลี่ยนได้ทุกเวอร์ชัน** → ทุกฟิลด์ optional) |
| Codex | `<CODEX_HOME>/sessions/YYYY/MM/DD/rollout-*.jsonl` **หรือ `.jsonl.zst`** | `{timestamp,type,payload}` บรรทัดแรก `session_meta` (source codex-rs/rollout) |
| Gemini CLI | `~/.gemini/tmp/<project_hash>/chats/*.jsonl` (+ `.json` เก่า) | metadata แล้ว message `{id,type,content,toolCalls}` + `$rewindTo`/`$set`/`$patch` ที่แก้ของเก่า (source chatRecordingService.ts) |

กับดักที่เจอแล้ว:
- **นับเทิร์นจากของดิบ ไม่ใช่ที่รวมแล้ว** — รวมข้อความติดกันฝั่งเดียวกันทำให้จำนวนไม่นิ่ง (user ส่งต่ออีกบรรทัด = รวมเข้าอันเดิม = "ไม่มีอะไรใหม่")
- Codex เขียนทุกข้อความซ้ำใน `event_msg` — อ่านแค่ `response_item` ไม่งั้นได้ทุกอย่างสองรอบ
- "user" ที่ CLI ยัดเอง (`<environment_context>`, AGENTS.md, `<command-name>`) ไม่ใช่สิ่งที่คนพิมพ์ → `is_wrapper_noise`
- Gemini ที่ rewind ไปแล้ว ถ้าไม่ replay `$rewindTo` จะได้คำตอบที่ user ทิ้งไปแล้วกลับมา

การนำเข้าซ้ำไม่สร้าง session ใหม่: marker = Handoff event (`source`, `turns`) ท้าย import — **ไม่เพิ่มตาราง**
ถ้าต้นทางมีข้อความใหม่และฝั่ง Chorus ยังไม่ได้คุยต่อ → ต่อท้าย · ถ้าคุยต่อไปแล้ว → แค่รายงาน (`not_appended`) ไม่สอดแทรก
marker ต้องอยู่ inline (< 2 KB) เพราะหาด้วย `LIKE` · ใน context เหลือบรรทัดเดียว `(conversation above imported from Codex)` (ดู 7.25)

### 7.24 harness ที่ป้อนผลให้ตัวเอง — เจอซ้ำใน `chorus-eval` (19 ต.ค. 2026)

Tier 1 ส่วน metrics ตั้ง `passed: true` ทุกงาน · token = raw × 0.45 · duration 12 ms แล้วพิมพ์เป็น
"Pass@1 100%" — ไม่มี agent รันเลย ส่วนที่เป็น gate จริง (classification/verification/assembly) วัดของจริง
ตอนนี้ report มี `metrics_simulated: true` และพิมพ์เตือนก่อนตัวเลข · `mlx_runtime` ก็เหมือนกัน
(`generate_tokens` คืนข้อความตายตัว → `MlxInferenceStats::simulated`) **ห้ามอ้างตัวเลขพวกนี้เป็นผลวัด**

### 7.25 handoff เก็บเป็น brief เต็ม แต่ส่งเข้าโมเดลบรรทัดเดียว (วัด 19 ต.ค. 2026)

`assemble_context` เคยส่ง JSON ของ brief (รวม `diff`) เข้า conversation tier ทุกเทิร์นหลัง handoff —
**8,250 token ต่อเทิร์น** สำหรับ diff 300 บรรทัด ทั้งที่ทุกอย่างในนั้นถึงโมเดลทางอื่นอยู่แล้ว
(goal/pending/constraints → task state · ไฟล์ → shadow repo) และ diff เป็นภาพเก่าตั้งแต่ edit ถัดไป
ตอนนี้ `handoff::context_line()` ให้ `handoff: claude → codex (quota exhausted)` ทุก rung = **10 token**
JSON บนดิสก์ไม่แตะ (`task_state` ต้องอ่าน) · brief เต็มยังส่งครั้งเดียวตอน Verify (`render_markdown`)
bench `handoff in later turns' context` กันไว้: เพดาน 30 token + ห้ามมี `` ```diff `` / `"constraints"` ใน context
+ pending/constraints ต้องยังอยู่ (นับแยกเป็นของ task state)

### 7.31 tool result มี output แล้ว — เก็บเต็ม ส่งเข้าโมเดลแค่บรรทัดเดียว (18 พ.ย. 2026)

ledger เคยเก็บ `ToolResult` แค่ `ชื่อ → สถานะ` ไม่มี output/exit code (R1 เลยทำไม่ได้ และ brief บอกไม่ได้ว่ารันอะไรผ่าน) ตอนนี้ `render::encode_tool_result`: บรรทัดแรกเดิม · `[exit N]` ถ้า bridge รายงาน · output (cap 32 KB หัว+ท้าย) — ACP ไม่มีฟิลด์ exit code มาตรฐาน อ่านจาก `rawOutput` เท่าที่รู้จัก (`tool_output` ใน codex.rs) **ยังไม่ได้ยืนยันกับ frame จริง**
- ใน context (`tool_result_rungs`): เทิร์นอายุ < 10 = หัว 8 + ท้าย 8 บรรทัด · เก่ากว่า = `ชื่อ → สถานะ, N lines (blob:xxxxxxxx)` (ล้มเหลวเก็บ 3 บรรทัดท้าย) · body ≤ 240 ไบต์ไม่แตะ · ใช้ rung L1/L2 จาก compaction ไม่ได้เพราะมันตัดกลางบรรทัด
- ความจำถูกจัดอันดับตามข้อความ**ใหม่**ของผู้ใช้ (`assemble_context_for(budget, Some(user_text))`) ไม่ใช่ข้อความก่อนหน้าใน ledger — ไม่งั้นเกณฑ์ด้านล่างเลือก fact ของเทิร์นที่แล้ว
- ความจำ: มีเกณฑ์ relevance ขั้นต่ำ (0.30 lexical) และ**ไม่เติม**ด้วย fact ที่ถูกใช้บ่อยเมื่อมีคำถาม — เกณฑ์วัดจาก store 6 fact เล็ก ๆ ถ้าเจอคำถามสั้น ๆ ที่ fact ควรเข้าแต่ไม่เข้า ปรับ `CHORUS_MEMORY_MIN_RELEVANCE`
- brief: `evidence`/`unverified` มาจาก `handoff::evidence` (กฎล้วน ๆ) · `context_line` ยังบรรทัดเดียว (7.25)
- flag ablation (ค่า `off` ปิด): `CHORUS_R1_TOOL_REFS` · `CHORUS_R2_MIN_RELEVANCE` · `CHORUS_BRIEF_EVIDENCE`
- `blob:xxxx` เป็นหลักฐานว่ามีอะไรอยู่ตรงนั้น ยังไม่มี MCP tool อ่าน blob — agent รันคำสั่งซ้ำตามชื่อในบรรทัด

### 7.26 repo map — จัดอันดับไฟล์ ไม่ใช่ symbol (วัด 19 ต.ค. 2026)

`Session::assemble_context` ใส่ `repo-map` เป็น item แรกของ code tier (≤ 1/3 ของชั้น, เพดาน 1,024 token)
cache ใน `RepoMapCache` (หน่วยความจำ ไม่ลงดิสก์ — 2.1) สร้างใหม่เฉพาะเมื่อ size/mtime ของไฟล์ต้นฉบับเปลี่ยน
รายชื่อไฟล์มาจาก shadow repo (`Checkpoint::files`, อ่านอย่างเดียว ยึด .gitignore) · seed = `files_since(base)`

กับดักที่เจอระหว่างทำ (วัดบนสำเนา repo นี้ 176 ไฟล์):
- graph ระดับ symbol เดิม (`build_graph`) ผูกทุก symbol ในไฟล์กับทุกชื่อที่ไฟล์นั้นพูดถึง → ContentView.swift ไฟล์เดียวเป็นล้าน edge
  **~340 ms ต่อเทิร์น** แม้ cache แล้ว → เปลี่ยนเป็น PageRank ระดับไฟล์ (แบบ Aider) แล้วแจกคะแนนให้ symbol ที่ถูกอ้าง: ~20–30 ms
- สแกน identifier แยกไม่ออกว่าเป็นการเรียกจริงหรือคำในคอมเมนต์ → map เต็มไปด้วย `new`/`default`/`match`
  แก้ด้วย `name_weight`: ชื่อที่นิยาม > 3 ที่ = 0 · snake/camel ≥ 8 ตัว ×10 · คำล้วนตัวเล็ก ×0.1 · คูณ IDF
- render นับด้วย `TokenCounter` ตัวเดียวกับชั้นอื่น ไม่ใช่ `len/4` (7.1)

### 7.27 computer use — สิ่งที่ต้องรู้ก่อนแตะ (ลองกับ Claude และ Codex จริงบน Mac 29 ธ.ค. 2026 ผ่าน FFI · tool `app` ลองจากหน้าแอปกับ Codex แล้ว)

- Codex ส่ง action หลายอันพร้อมกันคนละ connection — `computer::call` จึงทำทีละอัน (`DESK`) และรอ 500 ms หลัง action ก่อนถ่ายภาพ ไม่งั้นได้ภาพก่อนคลิกแล้วรายงานผลผิด
- Claude ขอสิทธิ์ `mcp__chorus__computer` เองทุกครั้งโดยไม่มีรายละเอียด — `taint_gate` ปล่อยผ่านเพราะด่านของเราถามอยู่แล้ว
- **tool `app` (`app_control.rs` + `app_control_mac.rs`) คือทางหลัก** — ทำงานผ่าน Accessibility กับหน้าต่างที่อยู่ข้างหลัง ไม่ขยับเมาส์ ไม่ดึงแอปขึ้นหน้า · อนุญาตรายแอปจนจบเทิร์น (`permit` + `grants`) · `computer` เป็นทางสำรองสำหรับแอปที่ไม่มี element (canvas) และยังถามทุก action
- คลิกด้วยพิกัดแบบ `postToPid` ไม่ถึง view แบบ canvas · Chrome สร้าง tree ของหน้าเว็บเมื่อเปิด `AXEnhancedUserInterface` เท่านั้น (Electron ใช้ `AXManualAccessibility`) · หน้าเว็บไม่มี scroll bar ใน AX จึงใช้ Page Up/Down · `AXEnabled` ของเมนูไม่จริงจนกว่าเมนูถูกเปิด
- `AXWindows` ไม่คืนหน้าต่างที่อยู่คนละ Space — แอปแบบไม่มีเมนูบาร์จะดูเหมือนไม่ได้รัน
- แถบลอย/เคอร์เซอร์ของ agent (`AppControlOverlay.swift`) เป็น non-activating panel: กดอนุญาตแล้ว Chorus ไม่ขึ้นหน้า
- **agent นอก Chorus** (ลองกับ Claude Code 2.1.352 และ codex-cli 0.180 จริงแล้ว): `codex exec` ยกเลิก MCP call เองถ้าไม่ตั้ง `default_tools_approval_mode = "approve"` — ข้อความตั้งค่าที่เราให้ใส่ไว้แล้วเพราะ Chorus ถามเอง · ไม่ตอบใน 120 วิ = ปฏิเสธ (คำถามถือ `DESK` อยู่ ไม่ให้ agent ใน Chorus ค้าง) · โปรแกรมเขียนโค้ด/แอป AI ถูกห้ามเพราะ agent กดอนุมัติคำขอของตัวเองในนั้นได้
- **`set_memory_db` เคยสร้าง MCP server ใหม่บน `memory.db` ที่ไม่มี session** → ทุก session ในแอปเหลือแค่ `memory_propose` (CLI/เทสต์ไม่เจอเพราะไม่ผูกโปรเจกต์) · ตอนนี้เปลี่ยนแค่ที่เก็บความจำผ่าน `McpServer::set_memory_db` — tool ใหม่ต้องลองในแอปจริงที่ผูกโปรเจกต์ ไม่ใช่แค่ harness
- **ยังไม่แก้ (เฉพาะ `computer`):** กดอนุญาตในหน้าต่าง Chorus ทำให้ Chorus มาอยู่หน้าสุด คลิกถัดไปอาจโดน Chorus เองแทนแอปเป้าหมาย
- ทดสอบโดยไม่ส่งจอจริงให้โมเดล: เปิดหน้าต่างทึบเต็มจอ แล้วให้ harness ตายทันทีที่หน้าต่างหาย

- action ตามคำศัพท์ของ computer-use tool ของ Anthropic (`left_click`, `key` แบบ `cmd+s`, `coordinate` เป็น pixel ของ screenshot)
  Claude เทรนกับชุดนี้ · screenshot ย่อให้ด้านยาว ≤ 1280 px แล้ว map กลับเป็น point ในโค้ด — Retina 2× ไม่ถึงโมเดล
- TCC: Screen Recording (ภาพ) + Accessibility (เมาส์/คีย์บอร์ด) **ผูกกับ code signature** — build ad-hoc ใหม่แต่ละครั้ง
  macOS อาจถือว่าเป็นแอปใหม่แล้วขอสิทธิ์ซ้ำ (แก้จริงด้วย notarize/Developer ID) · CLI ใช้สิทธิ์ของ Terminal ที่รัน
- `Package.swift` ต้อง link `CoreGraphics` + `ApplicationServices` (staticlib ไม่พา `#[link]` ไปให้ Swift linker)
- ส่วน `mac` ใน computer.rs คอมไพล์เฉพาะ macOS — clippy/test ของมันอยู่ที่ CI · ตรรกะ (gate, parse, scaling) เทสต์บน Linux ด้วย `Desktop` ปลอม
- โหมดถามก่อน: FFI ลงทะเบียน `computer_asker` ก่อน `run_turn_decide*` แล้วถอดหลังจบ — **เทิร์นที่ไม่มี asker จะปฏิเสธ action ที่เปลี่ยนสถานะ** ไม่ใช่ปล่อยผ่าน

### 7.28 secrets — กับดักที่ต้องรู้ (20 ต.ค. 2026 · Keychain/Seatbelt ยังไม่เคยรันบน Mac จริง)

- **`assemble_context` ไม่ต้อง mask** เพราะทุกทางที่ข้อความเข้า ledger mask ไปแล้ว (`mask_secrets` ใน session.rs, `secrets::user_vault().mask` ใน mcp.rs/external_sessions.rs) — ทางเข้าใหม่ต้องเพิ่มเอง
- ค่าที่ไม่มี pattern (URL ที่มีรหัสผ่านใน `.env`) จับได้เพราะ vault จำค่าที่เคยเห็นในรอบนี้ (`known`) แล้วแทนแบบตรงตัว — agent `echo $X` แล้วพูดค่ากลับมา ledger ยังได้ชื่อ แต่ **provider ของ agent ตัวนั้นเห็นค่าไปแล้ว** ป้องกันไม่ได้ ได้แค่ไม่ให้ไปต่อ
- `.env` ที่ฉีดเป็น env ห้ามทับตัวแปรที่ bridge ใช้เอง (`ANTHROPIC_*` `OPENAI_*` `CLAUDE*` `CODEX_*` `GEMINI_*` `CHORUS_*` `PATH` `DYLD_*` …) — `ANTHROPIC_API_KEY` ของโปรเจกต์จะเปลี่ยน Claude จาก login เป็นจ่ายตาม API เงียบ ๆ ตัวพวกนี้ยังได้ทางชื่อ `$CHORUS_SECRET_…`
- deny แค่ `file-read-data` ไม่ใช่ `file-read*` — ไฟล์ยังโผล่ใน `ls`/`git status` และเขียนได้ · template (`.env.example` ฯลฯ) allow กลับหลัง deny (last-match-wins) · **ไม่**ปิด `~/.netrc` `~/.aws/credentials` `~/.ssh` — git/aws/npm ของ agent ต้องใช้ (7.21)
- framework ที่อ่าน `.env` จากไฟล์เองโดยไม่ดู env (บางเวอร์ชันของ Next.js) จะเห็นไฟล์อ่านไม่ได้ → ปิดใน Settings › Secret
- เทสต์ตั้ง `CHORUS_SECRETS_BACKEND=memory` — `user_vault()` เช็คทุกครั้ง ไม่งั้น `cargo test` บน Mac จะเขียนค่าปลอมลง Keychain จริงของคนรัน · Keychain ล็อก (CI) → เก็บในหน่วยความจำรอบนี้แทน (`fallback`) ยัง mask และ inject ได้
- เทสต์สร้าง key ปลอมตอนรัน (`fake()`) ห้ามเขียนเป็น literal — GitHub push protection จะบล็อก push

### 7.30 compare ที่ให้คะแนน · review ข้ามเจ้า · journal ผลข้างเคียง (18 พ.ย. 2026)

- ผลของ compare/review/journal เก็บเป็น `Decision` ที่ body ขึ้นต้นด้วย marker (`chorus:compare` / `chorus:review` / `chorus:intent` / `chorus:intent-done`, ดู `chorus_core::journal`) — **ทุกที่ที่อ่าน Decision เป็น "สิ่งที่ตกลงกันแล้ว" ต้องกรองด้วย `journal::is_marker`** (ตอนนี้: `Brief::build`, `task_state`) ไม่งั้น bookkeeping จะโผล่ใน `done` · ต้องสั้นกว่า 2 KB เพื่อให้ค้นด้วย `LIKE` ได้
- ผู้ตัดสินกับ reviewer วิ่งเทิร์น `Policy::ReadOnly` → ต้องมี Seatbelt (7.22) เทสต์บน Linux เลยใช้ `judge_policy` / `CrossReview.policy` แทน — ค่าเริ่มต้นห้ามเปลี่ยน
- เช็คในเลนใช้ consent ของโปรเจกต์แม่ (`LaneTrust`) เพราะ worktree ไม่อยู่ในรายการ trust · ไม่ trust = ไม่รันและ `passed = None` ห้ามนับเป็นผ่าน · `Session::with_lane_confine` มีไว้ให้เทสต์/โฮสต์ที่มี sandbox ของตัวเอง
- ผลเช็คมาก่อนความเห็นของ judge (`final_order`) · judge เห็นเลนเป็น A/B ตามลำดับหลักฐาน ไม่เห็นชื่อ agent (LLM judge เอนเอียงตามตำแหน่ง/ความยาว: Zheng et al. 2023)
- journal จดตอน tool observer เห็นการเรียก (ก่อนมันรัน) ด้วย connection แยก จึงรอดแม้เทิร์นตายก่อน `persist_outcome` · ปิดรายการด้วยการจับคู่ชื่อ tool ของ ToolResult ในเทิร์นเดียวกัน

### 7.29 multi-agent v2 — แผน, ลูกถาม lead, board (18 พ.ย. 2026 · ยังไม่เคยรันกับ agent จริงบน Mac)

- **แผนอยู่ใน ledger** (`chorus-core/src/orchestra_plan.rs`): event `ToolCall` เนื้อ `{"event":"orchestra_plan",...}` (ต้อง < 2 KB ไม่งั้นลง blob แล้วหาไม่เจอ → ตรวจขนาดตอนบันทึก) + checklist ของ lead · `check_spawn` บังคับที่ MCP `chorus_spawn_agent` เท่านั้น (ปุ่ม spawn ของผู้ใช้ผ่าน FFI ไม่ต้องมีแผน) · บังคับเฉพาะ **writer** (มี worktree) ที่จะรันข้าง writer อีกตัว — ผู้อ่านรันขนานได้เหมือนเดิม
- **`TaskSpec` มีฟิลด์เพิ่ม** `plan_task`, `signatures`, `prefer_provider` (เก็บในคอลัมน์ `task` เดิม ไม่แตะ schema) · `prefer_provider` ไม่ว่าง = ลูกแบบ "ขอความเห็น" (read-only, ไม่นับเป็นงานใน plan): `other_than:<agent>` หรือชื่อ provider
- **ตรวจงานลูก** (`chorus-cli/src/child_verify.rs`): verify ของโปรเจกต์ + `done_when` (`sh -c` ใน worktree) ผ่าน `TrustStore::consent_for_worktree` + sandbox Workspace — โปรเจกต์ไม่ trust หรือไม่มี sandbox = **ไม่ตรวจและบอกว่าไม่ได้ตรวจ** ไม่ใช่ผ่านเงียบ ๆ · ส่งกลับให้ลูกเดิมแก้ 1 ครั้ง · `done_when` มาจาก agent (lead) จึงห้ามรันนอก Consent เด็ดขาด
- **loop guard ของ lead** ใช้ `chorus_acp::cancel_own_turn()` (ฆ่าเฉพาะ `ACTIVE_PID`) ไม่ใช่ `cancel_active()` · ห้ามตั้ง `CANCELLED` ระดับโปรเซสจากการหยุดของ Chorus เอง เพราะ thread ของลูกอ่านค่าเดียวกันแล้วนึกว่าถูกกด Stop
- **child→lead / board** เก็บใน `subagent_message` (`child_to_parent`, `board`) และสะท้อนเป็น `Msg` ใน ledger ของ lead (นำหน้า ❓ / 📌 / 🔎) เพื่อให้เห็นในเธรดและเข้า context เทิร์นถัดไปเอง · เพดาน: 3 คำถาม + 5 โน้ต ต่อลูก, 3 ความเห็นต่อเทิร์น · ข้อความ mask ผ่าน `secrets::user_vault()` ก่อนลง ledger
- เทสต์ลูกที่เป็น read-only (รวม "ขอความเห็น") รันไม่ได้บน Linux (ไม่มี Seatbelt, 7.22) — เทสต์ `orchestra_v2` ของ chorus-cli จึงอ่านว่า agent ไหนรันจากข้อความล้มเหลวเมื่อไม่ใช่ macOS

### 7.30 ความจำที่เรียนรู้ได้ — กับดักที่ต้องรู้ (18 พ.ย. 2026 · วัดบน Linux เท่านั้น)

- **ตัวนับห้ามขยับใน `assemble_context`** (7.2b) — มันแค่จดว่า fact ไหนเข้า prompt จริง (เช็คว่าข้อความอยู่ในผลที่ประกอบ ไม่ใช่แค่ถูกดึงมา) ลง `injected_facts` แล้ว `account_memory` ใน `persist_outcome` เป็นคนเขียน · เทิร์นที่ล้ม/relay ที่ยังไม่ได้ persist ไม่นับ · assemble ซ้ำระหว่างเทิร์น (ปุ่มดู context) **แทน**ชุดเดิม ไม่สะสม · ไฟล์ที่ฉาย (CLAUDE.md/AGENTS.md) ไม่นับเป็น injected
- **`referenced` เป็นการเดาแบบหยาบ:** fact ที่มีศัพท์ละติน → path/identifier ยาว ≥10 ตัวปรากฏ หรือคำสำคัญครึ่งหนึ่งขึ้นไปปรากฏ · fact ไทยล้วนใช้ 5-gram ซ้อนกัน ≥50% · fact ที่เป็นแค่ stop word ไม่เคยถูกนับ · ปรับเกณฑ์ที่ `memory::mentions` พร้อมเทสต์ `an_output_mentions…`
- **เกณฑ์ "ขัดกัน" ของ `propose_with`:** n-gram cosine ≥ 0.55 (วัด: "ใช้ pnpm ไม่ใช่ npm" vs "ใช้ yarn ไม่ใช่ npm" = 0.69, "Postgres 15" vs "16" = 0.92, คำสั่งต่างกัน ≈0.5) · เปิด embedding ใช้ cosine ≥ `DEDUP_COSINE` (0.92) กับ vector ที่เก็บไว้ · ประโยคเดียวกันเป๊ะ = ไม่เพิ่ม · **บทเรียนไม่ผ่านทางนี้** (บทเรียนไม่ใช่ถ้อยคำใหม่ของ fact เดิม ห้ามกลายเป็น "แทนที่")
- **L1 อ่านต่อจาก watermark** (`session.lessons_seq/lessons_ms`) ที่ขยับหลังคิวสำเร็จเท่านั้น — ข้อที่ถูกปฏิเสธเลยไม่กลับมา · ข้อที่เกินเพดานรอบนั้น (5) ถูกทิ้ง ไม่เลื่อนไปรอบหน้า (ตั้งใจ) · ต้องมี `exit code` จริงถึงจะแม่นกว่านี้: ตอนนี้ ledger เก็บแค่ `title → failed|completed` ของ tool (R5 จะเพิ่มหลักฐาน) · Diff event มีเฉพาะตอน client เป็นคนเขียนไฟล์ (7.11) บทเรียน "ล้มแล้วผ่านหลังแก้ไฟล์…" จึงอาจไม่มีรายชื่อไฟล์
- **`reject_hunks` เขียน Decision** `ผู้ใช้ปฏิเสธการแก้ไข <ไฟล์>` ลง ledger (ไม่มี event ชนิดใหม่) — มันเข้า `task_state.done` เหมือน Decision อื่น ซึ่งตั้งใจ: agent ถัดไปควรรู้ว่าส่วนนั้นถูกทิ้ง
- ใช้ `chorus_core::lessons::session_tainted` ตัดสิน `suspicious` ของข้อที่ agent เสนอ: นำเข้า session หรือเรียก tool `fetch` ตั้งแต่ข้อความล่าสุดของผู้ใช้

### 7.31 เรียนรู้จากงานที่ผ่านมา — สิ่งที่ต้องรู้ (18 พ.ย. 2026 · ยังไม่เคยรันกับ agent จริงบน Mac)

- **router เรียนรู้จากผลจริง** (`outcomes.rs`): คะแนนเทิร์น = เทสต์ผ่าน ∧ ไม่ถูก rewind (fork ชื่อลงท้าย `(ย้อนกลับ)`) ∧ ไม่มี handoff แบบ context_exhausted/failover · handoff เพราะโควตา/rate limit/ผู้ใช้ขอ = เป็นกลาง ข้ามทั้งเทิร์น · เทิร์นไม่มีหลักฐาน (ไม่รันเทสต์ ไม่ถูก rewind ไม่ถูกส่งต่อ) ไม่ถูกเก็บ · "เทสต์ผ่าน" ดูจาก status `completed` ของคำสั่งทดสอบ ไม่มี exit code (bridge ไม่ส่งมา) — ถ้า bridge ไหนรายงาน completed ทั้งที่ exit≠0 ตัวเลขจะเอนเอียง
- **ห้ามข้ามระดับราคา**: ข้อเสนอจาก outcome ต้องอยู่ tier เดียวกับตัวที่ router เลือก (`tier_of` = ราคา output ≥ $15/M) — นโยบายเจ้าของ: คิดหนัก→ใหญ่ ตามแผน→เล็ก · ต้อง ≥5 เทิร์น/เซลล์ และ Wilson lower bound ชนะตัวเดิม ≥0.05 และ ≥0.5
- ledger เป็นรายโปรเจกต์ (`<โปรเจกต์>/.chorus/store.db`) แต่ router เป็น global → idle pass คัดลอกคะแนนไป `~/.chorus/store.db` (`router_outcome`, key มี `src`) · `chorus_route_json` อ่านที่นั่นผ่าน `outcomes::refine_proposal` · `chorus_route_fast_json` ไม่ได้ถูก Swift เรียก
- **ร่าง skill ไม่เปิดใช้เอง** (`skill_drafts.rs`) อยู่ `.chorus/skill-drafts/` (agent เขียนไม่ได้ — carve-out `.chorus` ของ Seatbelt) · autonomy ไม่มีผลกับ skill
- idle pass (`chorus_learn_idle_json`) เปิด connection ของตัวเอง รันบน queue แยก ไม่แตะ queue ของ engine (7.7) · โน้ตโปรเจกต์อ่านใน `assemble_context` ได้เฉพาะตอนตั้ง `CHORUS_SUMMARY_MODEL` และเป็นการอ่านแถวที่เก็บไว้เท่านั้น (7.2b)
- ตาราง `project_notes` สร้างใน `schema.rs` (บล็อก v9, `CREATE TABLE IF NOT EXISTS`) ไม่ใช่ lazy · บทเรียนจาก `Session::learn` ผ่าน `learn::decide()` ตามโหมดอัตโนมัติ: ถามก่อน = เข้าคิว · ปิด = ทิ้ง · ยอมรับเมื่อเทสต์ผ่าน = รับเองเฉพาะ `FixedAfterFailing` ที่คำสั่งเป็นเทสต์ และไม่ `suspicious`

### 7.32 ลดการถาม + ส่งต่อด้วยการเลือกโมเดล (19 พ.ย. 2026 · Rust เทสต์แล้ว, Swift ยังไม่เคย build บน Mac)

- `chorus-core/src/ask_policy.rs` (`~/.chorus/ask_policy.json`, override `CHORUS_ASK_POLICY_FILE`): `children` lead_first/user · `lead` when_stuck/often · ดีฟอลต์ = เงียบ · `ask_user::available` ซ่อนเครื่องมือจากลูกของ orchestrator และ `ask_user::call` ปฏิเสธซ้ำ · ข้อความที่ mirror ไปหา lead และ `honesty_guidance()` ใน session.rs เปลี่ยนตามค่า
- ความจำ: `learn::Autonomy::Auto` เป็นดีฟอลต์ · `memory_propose` ที่ไม่ suspicious + ไม่ขัดของเดิม (`Proposed::Queued`) ถูก `approve` ทันที · ที่ขัดของเดิม (`Replaces`) กับที่ suspicious ยังเข้าคิว · test ที่ต้องการคิวต้องตั้ง `CHORUS_LEARN_FILE` เป็น `ask` (env ของทั้งโปรเซส → ใช้ lock ใน tests/mcp.rs)
- handoff ที่เตรียมไว้ (`Session::prepare_handoff`) อยู่ในหน่วยความจำ ไม่เขียน ledger · เทิร์นถัดไปไปหา agent เดียวกัน (เทียบชื่อก่อน `@`) เขียน Handoff event + นำ brief ไว้หน้า prompt แล้วใช้หมด · เทิร์นไปหา agent อื่นทิ้งมัน · brief ดูได้อย่างเดียว ยังแก้ไม่ได้ (ตามแบบ board 2 ที่เสนอ "ดู/แก้" — ส่วนแก้ยังไม่ทำ)

### 7.33 ศูนย์ความจำ + ความจำส่วนตัว (29 ธ.ค. 2026 · ลองในแอปจริงกับ Codex/Claude แล้ว)

- ความจำมีสองที่: ของโปรเจกต์ (`memory.db`) กับของทุกโปรเจกต์ (`personal-memory.db`, เลือกเข้า prompt สูงสุด 6 ข้อ) · จัดการในปุ่ม "ความจำ" (เพิ่ม แก้ เก็บเข้าคลัง กู้คืน นำเข้า)
- นำเข้าทุกทาง (วางข้อความ, สแกนประวัติในเครื่อง, ให้ AI เสนอ) จบที่หน้าตรวจทาน **ไม่มีข้อไหนถูกบันทึกเอง**
- แชตที่ให้ AI เสนอความจำเป็น read-only ไม่มี MCP/secret/browser/ไฟล์โปรเจกต์ และอยู่ในโฟลเดอร์ `memoryChatFolder` ซึ่ง**ต้องสร้างก่อนเปิด** ไม่งั้น sandbox ล้ม (`resolve sandbox workspace: No such file`)
- **prompt ที่หน้าตาเหมือน marker ของเครื่อง (`CHORUS_MEMORY_WORKER`) ถูก Claude มองเป็น prompt injection แล้วปฏิเสธ** — เขียนเป็นคำขอภาษาคน · ข้อความงานมี `memory_scan::TASK_MARK` เพื่อไม่ให้รอบหน้าสแกนคำขอของเราเองกลับมาเป็นความจำ
- session id เริ่มที่ 1 ใหม่ในทุก store: state ใน Swift ที่ key ด้วย session id เปล่า ๆ (`sessionStatus`) ใช้ได้เฉพาะ store ที่เปิดอยู่ · งานย่อยอ่านจาก `subagentsByDB` เท่านั้น
- brief ของการสลับ**อัตโนมัติ** (โควตา/rate limit/context/failover) สั่งให้ทำต่อจนจบ ไม่ echo-back — เคยทำให้ Codex แค่ทวนงานแล้วถามว่าเริ่มไหม · ส่งต่อด้วยมือยัง echo-back
- **Antigravity เปลี่ยนชื่อโมเดลบ่อย** (`gemini-3.x-flash` หายไปหมดเมื่อ 29 ธ.ค. 2026) — bridge ห้ามมีโมเดลดีฟอลต์ฝังไว้ ถ้าถามรายการไม่ได้ก็ไม่ส่ง `--model` · CLI หา `antigravity-acp` จาก PATH จึงอาจได้ตัวเก่าใน `~/.local/bin` ส่วนแอปใช้ตัวใน bundle
- ทดสอบสแกน/รวมความจำโดยไม่ส่งประวัติจริงข้ามเจ้า: ตั้ง `CLAUDE_CONFIG_DIR`/`CODEX_HOME` เป็นโฟลเดอร์ปลอม แล้วให้ `CHORUS_*_BRIDGE="env -u … npx -y …"` คืนค่า login จริงให้ bridge
- `CHORUS_STATE_DIR` ย้าย `~/.chorus` (limits.json, unclassified-failures) — เทสต์ต้องตั้ง ไม่งั้น limit ปลอมของ mock ไปขึ้นในแอปจริงของคนรัน
- ลองแอปแบบไม่แตะข้อมูลจริง: `CFFIXED_USER_HOME` + `CHORUS_DATA_DIR` + `CHORUS_SECRETS_BACKEND=memory` + `CHORUS_STATE_DIR` แล้วรัน binary ใน bundle ตรง ๆ · `apps/macos/build.sh` ทับ `~/Applications/Chorus.app`

### 7.34 หลายเทิร์นพร้อมกัน — กติกาใน `chorus-cli/src/turns.rs` (29 ธ.ค. 2026 · ขั้นที่ 1 ของ `.scratch/parallel-sessions/spec.md`)

- เทิร์นหลักทุกเทิร์นเริ่มที่ `Session::begin_turn` (อยู่ใต้ `cancel_scope` ของตัวเอง) — **จุดเข้าเทิร์นใหม่ต้องเรียกมันด้วย** ไม่งั้นหยุดทีละ session ไม่ได้และไม่ถูกล็อกโฟลเดอร์ · เทิร์นที่ซ้อนอยู่ข้างใน (relay, เลน compare, ลูก orchestra) ไม่ถูกนับ
- หนึ่งโฟลเดอร์มีเทิร์นที่เขียนได้ทีละหนึ่ง (รวมโฟลเดอร์แม่/ลูก และ `project_folders`) เพราะใช้ shadow repo ร่วมกัน · เทิร์นอ่านอย่างเดียวรันข้างกันได้ และไม่ย้อนไฟล์ถ้ามีคนอื่นเขียนระหว่างนั้น (`turns::watch`) · rewind/restore/reject hunk ถูกปฏิเสธขณะมีเทิร์นเขียนอยู่ (`turns::hold`)
- หยุดหนึ่ง session = `chorus_cancel_session(db, sess)` · `chorus_cancel()` หยุดทุก session · loop guard ใช้ `cancel_own_turn()` ซึ่งไม่ปักธงว่าถูกยกเลิก
- ค่าที่ key ด้วย session id ต้องมี store ด้วย (`Session::store_key`) — id เริ่มที่ 1 ใหม่ทุกโปรเจกต์
- transaction ที่อ่านก่อนเขียนต้องใช้ `store::write_tx` · index ของ shadow repo ล็อกต่อคำสั่งใน `Checkpoint::git_with` เพราะ git ไม่รอ `index.lock`
- ล็อกอยู่ในหน่วยความจำของโปรเซสเดียว: CLI ที่รันข้างแอปมองไม่เห็นกัน

### 7.35 หนึ่ง session หนึ่ง `SessionRuntime` ฝั่ง Swift (29 ธ.ค. 2026 · ขั้นที่ 2 · ลองในแอปกับ agent ปลอมแล้ว ยังไม่ได้ลองกับ agent จริง)

- `Engine` = ของทั้งแอป (รายชื่อ session, บัญชี, ตั้งค่า) · `SessionRuntime` = engine handle + serial queue + การ์ดคำถาม + เธรดของ session เดียว · `Composer` = ช่องพิมพ์/คิว/โมเดลของ session นั้น · `engine.x` / `shell.text` อ่านต่อไปที่ session **บนจอ** ผ่าน `dynamicMemberLookup`
- ฟังก์ชันที่จบทีหลัง (ส่ง, route, compare, แนบไฟล์) ต้องถือ `rt` ตั้งแต่ต้น ห้ามอ่าน `engine.current` ใน completion — ตอนนั้นคนอาจดู session อื่นอยู่
- `engine.objectWillChange` ส่งต่อเฉพาะ session บนจอ · sidebar อ่าน `sessionStatus`/`attention` ซึ่ง key ด้วย `StoreSession` (store + id)
- เปิดค้างไว้ได้ 3 session ที่ว่างนอกจากตัวบนจอ (`keepIdle`) · ตัวที่กำลังทำ/รอคำตอบ/มีคิว ไม่ถูกปิด · ตัวที่ถูกปิด `Composer` ยังอยู่ใน `parkedComposers`
- prune checkpoint กัน base ของ**ทุก** session ที่เปิดอยู่ (`OPEN_BASES` ใน chorus-ffi) · ล้าง session ว่างข้ามตัวที่มีเทิร์นรันหรือรอคิว (`turns::sessions_in`)
- `ThreadView` ต้องมี `.id` ต่อ session ไม่งั้นได้ตำแหน่งเลื่อนของ session ก่อนหน้า

### 7.36 สำเนาแยกของ session — `chorus-core/src/session_copy.rs` (29 ธ.ค. 2026 · ขั้นที่ 3 · ลองในแอปกับ Codex+Claude จริงแล้ว: ทำพร้อมกัน ชน ให้ agent แก้ รวม ลบ)

- session ใหม่ที่เริ่มขณะโฟลเดอร์มีเทิร์นเขียนอยู่ ได้ git worktree จากงานปัจจุบันรวมที่ยังไม่ commit (`Session::create_beside`) · session เดิมหรือโปรเจกต์ที่ไม่ใช่ git = รอคิว
- `session.cwd` = สำเนา แต่ ledger/ความจำ/skill/trust เป็นของโปรเจกต์: ใช้ `project_dir()` กับของโปรเจกต์ `cwd()` กับไฟล์ที่ agent แก้ · ฝั่ง Swift คือ `rt.folder` กับ `rt.workdir` — เลือกผิดตัวแล้วดู diff/terminal/ไฟล์ผิดที่โดยไม่มี error
- รวม = `git merge-tree` แล้ว `git apply` ลงโฟลเดอร์โปรเจกต์ ไม่ commit และไม่แตะอะไรถ้าชน · ไฟล์ใหม่ที่ดูเป็น secret ไม่ถูกรวม (`left_out`) แต่นับเป็นงานที่จะหายตอนลบ
- `delete_session` ปฏิเสธถ้าสำเนามีงานค้าง เว้นแต่ `force` — หน้าจอต้องบอกชื่อไฟล์ก่อนส่ง force · session ที่ fork ใช้สำเนาร่วมกัน ลบสำเนาเมื่อตัวสุดท้ายไป
- สำเนาไม่มี `node_modules`/ผล build/`.env` (เพิ่มได้ใน `.worktreeinclude`) · ที่เก็บเปลี่ยนด้วย `CHORUS_WORKTREES_DIR` (`$HOME` ไม่ตาม `CFFIXED_USER_HOME` — ตั้งเองตอนลองแอปแบบแยก)
- `computer`/`app`: `DESK` ถูกปล่อยระหว่างรอคนตอบ session อื่นจึงทำต่อได้ · action ใน session เดียวกันยังเรียงตามลำดับ และถามคนทีละคำถาม

### 7.37 หน้าจอเดียว + สัญญาณที่ agent รับช่วงจากแอป (29 ธ.ค. 2026 · ขั้นที่ 4 · ลองในแอปกับ agent ปลอม)

- หน้าเดียว: `ConversationView` + `SidePanel` (`ShellModel.PanelTab`) ไม่มีหน้าโต๊ะงาน/Orchestra แล้ว · รายชื่อ/ชื่อ/สถานะของ session อยู่ที่ `Shell/SessionList.swift` · แถวเครื่องมือ `UI/ToolSteps.swift`
- live push `tool` ส่ง `title\tkind` และ `tool_title` ส่ง `ชื่อเดิม\tชื่อใหม่` เพราะ Claude ประกาศ tool ก่อนรู้ argument (`Accumulator::report` ใน codex.rs)
- **เทิร์นรันบน dispatch thread ซึ่ง block signal เกือบทุกตัว และโปรเซสลูกรับ mask ไปด้วย** → `SIGTERM` จากปุ่มหยุดไม่ถึง (Node ล้าง mask เอง จึงเห็นเฉพาะ bridge ที่ไม่ใช่ Node เช่น `antigravity-acp`) · `Agent::spawn_env` ล้างให้ใน `pre_exec` — เทสต์/CLI ไม่เจอเพราะ thread ปกติไม่ block
- โฮสต์ที่ไม่ใช่ Rust ไม่ได้ ignore `SIGPIPE`: เขียนหา agent ที่ตายแล้ว = แอปหายไปโดยไม่มี crash report · ตั้ง ignore ตอน spawn (`tests/stop.rs` กันทั้งสองเรื่อง)
- `.keyboardShortcut(.cancelAction)` กิน ⌘. ด้วย ไม่ใช่แค่ Esc — การ์ดในหน้าแชตใช้ `.escape` ตรง ๆ

### 7.38 ความลื่นของหน้าต่าง (29 ธ.ค. 2026 · ขั้นที่ 5 · วัดด้วย release build + agent ปลอม)

- สตรีม 45% → 17.5% ของหนึ่งคอร์ · session ที่ไม่ได้ดู 38% → 1% · กลับไป session ที่เปิดค้าง 165–210 → ~90 ms (61–107) · เปิดครั้งแรกยังราว 0.2–0.3 วิ
- **ห้ามใช้ animation `repeatForever` ของ SwiftUI กับของที่หมุนค้าง** — ตัวเดียวกิน ~30% ของหนึ่งคอร์ แม้อยู่แค่ใน sidebar · `Spinner` จึงเป็น Core Animation
- ค่าที่ refresh ตามเวลาต้องตั้งผ่าน `update(\.x, new)` (`SessionRuntime.swift`) ซึ่ง publish เฉพาะเมื่อค่าเปลี่ยน — ตั้ง `@Published` ตรง ๆ ด้วยค่าเดิมก็วาดทั้งหน้าต่างใหม่
- `PushCoalescer`: ข้อความ/ความคิด/usage รอจังหวะ 1/8 วิ อย่างอื่นไปเฟรมถัดไปและพาข้อความที่ค้างไปด้วยตามลำดับ · `LiveMarkdown` วาดใหม่เฉพาะบล็อกที่กำลังโต (`cut` ต้องไม่เปลี่ยนผลการอ่าน มีเทสต์กัน)
- เธรดของ session บนจอกับอีก 3 อันล่าสุดวางค้างไว้ใน `ZStack` (`Engine.drawn`) · `ThreadView` จึง**ห้ามอ่าน `engine.x`/`shell.x`** (นั่นคือ session บนจอ) — รับค่าของ `rt` ตัวเองเป็น value + `Equatable` ที่ไม่วาดใหม่ตอนซ่อน · ค่าใหม่ที่แถวต้องใช้ต้องเพิ่มใน `==` ด้วย ไม่งั้นหน้าจอไม่อัปเดต
- ข้อความที่มาตอนซ่อนถูกวางทีเดียวตอนกลับมา ดูเหมือนคนเลื่อนขึ้น → `resume` จำไว้ว่าเดิมตามท้ายข้อความอยู่ไหม
- `ThreadView` วาดแค่แถวท้าย ๆ ที่เต็มจอในเฟรมแรก แล้วค่อยใส่ที่เหลือ (`settled`)
- ตอนวัด: `sample` และตัวอ่านหน้าจอผ่าน Accessibility ทำให้ตัวเลขสูงขึ้น · `apps/macos/build.sh release no-run` ยังทับ `~/Applications/Chorus.app`

### 7.39 agent เปิดค้างระหว่างเทิร์น — `chorus-cli/src/live.rs` (29 ธ.ค. 2026 · ลองกับ Codex/Claude จริงผ่าน FFI ใต้ Seatbelt)

- หลังเทิร์นที่จบดี โปรเซสของ agent อยู่ต่อ (หนึ่งตัวต่อ session, รวมทั้งแอปไม่เกิน 2, ว่าง 10 นาทีปิด) เทิร์นถัดไปส่งเฉพาะแถว ledger/ความจำ/คำแนะนำที่มันยังไม่เห็น · **ledger ยังเป็นความจริงเดียว: สงสัยเมื่อไหร่ให้ทิ้งแล้วเริ่มจาก context เต็ม** · เปิดเฉพาะแอป (`set_keep_agents` ใน FFI) · ปิดด้วย `CHORUS_LIVE_AGENT=off`
- ไม่ใช้ตัวเดิมเมื่อ: เปลี่ยน agent/สิทธิ์/env, กดหยุด, ย้อนไฟล์, fact ที่เคยบอกไปถูกลบหรือแก้, context เกิน 70% หรือไม่รู้ขนาด, มีคำสั่งค้างเบื้องหลัง (`strays.rs`), Antigravity รุ่นที่ไม่มี `agy acp` (7.44)
- ทางส่งข้อความใหม่ต้องส่ง `TurnText { full, new }`: `new: None` = เริ่มใหม่เสมอ (handoff, reviewer) · ข้อความที่เพิ่มท้าย prompt ต้องอยู่ใน `sections` ไม่งั้นถูกส่งซ้ำทุกเทิร์น
- taint ติดไปกับโปรเซส ไม่ใช่กับเทิร์น · agent ที่ตายก่อนส่งเฟรมแรกถูกลองใหม่หนึ่งครั้งด้วย context เต็ม
- bridge: `chorus-acp/src/bridges.rs` ตรึงเวอร์ชันไว้ ติดตั้งเองเบื้องหลังครั้งแรก (`CHORUS_BRIDGE_INSTALL=off` ปิด) · ลำดับที่หา: env, ที่ติดตั้งไว้, PATH, `npx` · **ขยับเวอร์ชันต้องลองกับ agent จริงก่อน** · Claude รุ่นนี้บอกรายชื่อโมเดลทาง `configOptions` เท่านั้น และค่าใช้จ่ายเป็นยอดสะสมของโปรเซส
- ร่างกลายเป็น session ตั้งแต่ตัวอักษรแรก (`ShellModel.startEarly`) เพราะ agent เปิดให้ session เท่านั้น · ออกไปโดยไม่ส่ง = ถูกลบ (`isAbandoned`) · ถ้ามี session อื่นเขียนโฟลเดอร์นั้นอยู่จะรอจนส่งจริง
- วัดถึงคำแรก ("ตอบว่า ok", session สั้น, อย่างละครั้ง): ข้อความแรกแบบไม่อุ่น Codex 8.2 / Claude 5.5 วิ, อุ่นแล้ว 3.0 / 1.3 · ข้อความต่อไป Codex 1.8–2.1 (ปิดฟีเจอร์ 3.4–4.1), Claude 1.2–1.4 (ปิด 1.5–3.2) · สลับ agent ไปมายัง 5–7 วิ เพราะเริ่มใหม่
- `cargo test -p chorus-cli` ใช้ `acp-probe` ที่ build ไว้ — แก้ mock แล้วต้อง `cargo build -p chorus-acp --bins` ก่อน (7.8)

### 7.40 login ในแอป — `chorus-cli/src/login.rs` (29 ธ.ค. 2026 · CLI จริงลองถึงขั้นเปิดหน้า login · จบ login จริงยังไม่ได้ลอง)

- CLI ของแต่ละเจ้าเป็นคน login และเก็บ token เอง Chorus แค่รันมันและดูว่าเสร็จไหม (`chorus_login` start/status/code/cancel, หน้าจอ `UI/LoginView.swift`) · Claude = `claude auth login --claudeai` · Antigravity = `agy login` · Codex = `codex app-server` + `account/login/start`
- **ห้ามใช้ `codex login`**: มันลบ `auth.json` เดิมตั้งแต่เริ่ม ปิดเบราว์เซอร์กลางคัน = หลุด login · app-server ไม่ลบ แต่ไม่เปิดเบราว์เซอร์ให้ เราจึง `open` เอง
- รหัสที่หน้าเว็บให้ (Claude) ไหล Swift → stdin ของ CLI เท่านั้น ห้าม log และห้ามใส่ใน error · error ที่โชว์มาจากบรรทัดสุดท้ายของ CLI
- login เสร็จ = ทิ้ง agent ที่เปิดค้างของบัญชีนั้นกับตัวที่อุ่นไว้ทั้งหมด (ยังถือ login เก่าอยู่)
- login ที่ถูกปฏิเสธจำแยกตามบัญชี (`claude@work` ไม่ใช่ `claude`) · Antigravity ไม่มีทางรู้ว่า login อยู่ไหม จึงขึ้น "พร้อม" จนกว่าเทิร์นจะล้ม
- โปรเซสลูกใหม่ทุกตัวต้องผ่าน `chorus_acp::own_group` (กลุ่มของตัวเอง + ล้าง signal mask) ไม่งั้นปุ่มยกเลิกไม่ถึง

### 7.41 รอบ QA ทั้งแอป — กับดักที่เจอ (30 ธ.ค. 2026 · ลองในแอปกับ agent ปลอม)

- **เธรดแชตห้ามใช้ `LazyVStack`**: มันเดาความสูงแถวแล้วแก้ตำแหน่งเลื่อนเอง พอหน้าเลื่อนตามคำตอบ การแก้วนไม่จบในเฟรมเดียว = หน้าต่างค้าง 80–100% CPU (sample เห็นแต่ `ScrollViewCommitMutation`/`LazySubviewPlacements` ไม่มีโค้ดเรา จึงกันจากฝั่งเราไม่ได้) · ใช้ `VStack` ที่วาด 60 แถวท้าย + ปุ่ม "ดูข้อความก่อนหน้า" · `TailGuard` ยังกันกรณี scroll bar ทำให้ข้อความตัดบรรทัดใหม่สลับไปมา · ทำซ้ำได้ด้วย session ใหม่ในโปรเจกต์ที่ยังไม่มีการแก้ แล้วให้ agent แก้ไฟล์ — ลองหลายรอบก่อนบอกว่าหาย
- หยุดเทิร์นกลางคัน = เก็บสิ่งที่ทำไปแล้วลง ledger (`keep_partial` + `STOPPED_NOTE`) ห้ามกลับไปทิ้ง
- ข้อความผิดพลาดที่ผู้ใช้เห็นผ่าน `chorus-core/src/plain_error.rs` (`chorus_explain_error`) — logic อยู่ Rust
- สวิตช์ใน Settings ต้องมีคนอ่านค่า: เคยมี 7 ตัวที่ไม่มีผล และ "เชื่อถือโปรเจกต์" เขียน key ที่ไม่มีใครอ่าน · ตอนนี้เขียน `trusted-projects.json` ผ่าน `chorus_set_project_trusted`
- `Checkpoint::apply_reverse` ตัดบรรทัดว่างท้าย patch ก่อน ไม่งั้น hunk สุดท้ายถูกปฏิเสธเสมอ
- `chorus_working_diff` มี `uncommitted` (null = ไม่ใช่ git) แยกจาก diff เทียบ base ของ session ซึ่งยังมีอยู่หลัง commit
- กดสวิตช์ SwiftUI ผ่าน Accessibility (AXPress) ตอบ ok แต่ค่าไม่เปลี่ยน — ทดสอบสวิตช์ต้องคลิกจริง

### 7.42 ภาพทีม, การแสดงผล, สิ่งที่ถูกถาม (30 ธ.ค. 2026 · ลองในแอปกับ agent ปลอม)

- คำถาม/คำขอทุกแบบจดลง ledger เป็น `Decision` marker `chorus:asked ` (`journal::note_asked`: ask_user, variants, request_secret, permission, computer) — secret จดแค่ชื่อ ห้ามจดค่า · Swift วาดด้วย `UI/AskedCard.swift` และวางไว้ตรงที่ agent เรียก (`ThreadView.fold`)
- ป้ายว่าใครเป็นเจ้าของเครื่องมือดูจากชื่อ tool (`ToolStep.Owner`) เพิ่ม MCP tool ของเราแล้วต้องเพิ่มชื่อไทยใน `ChorusTool.of`
- mermaid/KaTeX อยู่ใน `Resources/Rich/` (MIT, ~6 MB, ไม่ใช้ CDN) วาดใน WKWebView ซ่อนแล้วเก็บเป็นภาพ (`RichRenderer`) · ต้องโหลดฟอนต์ทุกตัวก่อนวาดสูตร ไม่งั้นตัวอักษรหาย · วาดเฉพาะบล็อกที่ข้อความมาครบแล้ว · HTML ของ agent รันในหน้าที่ต่อเน็ตและอ่านไฟล์ไม่ได้
- ภาพทีม (`OrchestraStage.swift`) เป็น Core Animation ล้วน · เทสต์คลิก/ลากต้อง `orderFrontRegardless` ก่อน ไม่งั้น `NSWindow.sendEvent` ไม่ส่งต่อ
- ใครกำลังตอบอยู่: `Session::answering` จดในหน่วยความจำ (`agent_control::note_answering`) และ push `agent` — ledger ของลูกว่างจนกว่าเทิร์นจบ
- `Composer.previewTarget` เป็นของ session ไม่ใช่ของหน้าต่าง

### 7.43 browser กับที่เก็บรหัส — สิ่งที่วัดได้ (30 ธ.ค. 2026 · Codex และ Claude จริงผ่าน CLI)

- Chrome DevTools ใน catalog **ใช้ไม่ได้ใต้ Seatbelt** (`Requesting main frame too early!` — นอก sandbox เปิดหน้าเดียวกันได้) แต่ต่อ Chrome ที่เปิดอยู่นอก sandbox ด้วย `--browserUrl` ได้ครบถึง login
- ก่อนมี `fill_secret` ค่าถึง agent เป็น env เท่านั้น: Codex จึง `printf` ค่าออกมา (provider เห็นค่า, ledger ไม่มีค่า) ส่วน Claude เขียนค่าลงไฟล์ชั่วคราวในโปรเจกต์แล้วลบ
- Seatbelt ห้ามเขียน `~/Library/Keychains` → Claude ใต้ Chorus บันทึก token ที่ต่ออายุไม่ได้ (`Failed to refresh OAuth token: can't save to the Keychain`) login ใหม่จากแอปแก้ได้เพราะรันนอก sandbox

- **`:hover` ไม่ติดเมื่อหน้าต่าง Chorus ไม่ได้อยู่หน้าสุด** (WebKit ข้ามถ้าไม่มีปุ่มเมาส์กดอยู่) → ส่ง `leftMouseDragged` แทน `mouseMoved` เสมอ (`isKeyWindow`/`NSApp.isActive` เชื่อไม่ได้) เทสต์ `testPointingAtSomethingHoversIt`
- ลองจริงแล้ว: Antigravity login ด้วยรหัสที่เก็บไว้ · Claude ครบ 12 อย่าง (console, แนบ/ดาวน์โหลดไฟล์, แท็บ, alert, network, ขนาดจอ, โหมดมืด, ลาก, JavaScript, hover)

### 7.44 Antigravity ผ่าน ACP ของมันเอง + เวลาของเทิร์น (30 ธ.ค. 2026 · agy 1.6.5 ใต้ Seatbelt)

- `antigravity-acp` เช็ค `agy acp --help` ถ้ามีก็ส่งต่อให้ `agy acp` ทั้งหมด (`pass_through`, ปิดด้วย `CHORUS_AGY_ACP=off`) แปลแค่โหมด, id โมเดล (`x[high]` ↔ `x-high`) และชื่อ tool · ได้ MCP ของ Chorus, เปิดค้างระหว่างเทิร์น และเห็นขั้นตอนสด · รุ่นเก่ายังใช้ print mode
- โควตามาจาก `agy usage --json` (ไม่ใช้ token, cache 2 นาที, `limits::ask_agy`) ถ้าไม่ตอบค่อยอ่านไฟล์ของ AIUsageBar ที่อายุไม่เกิน 10 นาที · ห้ามกลับไปดึง token จาก `ps`
- **ห้ามใช้โหมด `auto` ของ agy** — มันเปิด sandbox ของตัวเอง ซึ่ง macOS ไม่ให้ซ้อนใน Seatbelt (`sandbox_apply: Operation not permitted`) ใช้ `accept-edits` แล้ว `taint_gate` (`walled`) อนุญาตแทนคน เพราะ Seatbelt กั้นอยู่แล้ว ยกเว้นทางออกนอกเครื่องหลังอ่านของภายนอก
- ชื่อ MCP call ของ agy คือ `MCP Tool x` kind `execute` → `name_call` เปลี่ยนเป็น `mcp__<server>__<tool>` kind `other` ไม่งั้นถูกนับเป็นคำสั่ง shell
- Claude ส่ง argument ของ tool มาใน update ที่**ไม่มี title** — `named_call(update, known)` ต้องใช้ชื่อเดิม ไม่งั้นแถวขึ้นแค่ "ใช้เบราว์เซอร์" และ loop guard เตือนผิด
- เทิร์นไม่มีเพดาน 10 นาทีแล้ว (เคยตัด Antigravity กลางงาน และนับเวลารอคนตอบด้วย): เงียบ 4 นาที หรือ 30 นาทีถ้ามี tool ค้าง = หยุด (`idle_timeout`) · เพดานรวม 24 ชม.

### 7.45 แอปมือถือ — `apps/ios`, `apps/android` (30 ธ.ค. 2026 · เขียนโดย Codex และ Antigravity ใน Chorus)

- มือถือเป็น**หน้าต่างของ Mac**: ไม่มี agent, ledger หรือ login อยู่บนเครื่อง · สัญญาอยู่ที่ `docs/mobile/api.md` แก้ที่นั่นก่อนแล้วค่อยแก้สองแอปกับ `apps/mobile-mock/server.py`
- ฝั่ง Mac = `chorus-daemon/src/mobile.rs` รันในโปรเซสของแอป (ไม่ใช่ `chorusd`) ผ่าน FFI `chorus_mobile_start`/`chorus_mobile_json` · พอร์ต 47832 (`CHORUS_MOBILE_PORT`) เป็น HTTP ธรรมดา เปิดแค่ 127.0.0.1 **ห้ามเปิดออกเครือข่าย** · token เก็บเป็น BLAKE3 ใน `~/.chorus/phones.json` (0600)
- อ่านจาก ledger โดยตรง ส่วนการเขียน (ส่ง/ตอบ/หยุด) กลับไปที่ Swift (`Phones.swift`) ให้วิ่งทางเดียวกับที่คนกดเอง · ข้อความจากมือถือไม่เปลี่ยน session บนจอ Mac
- ทางเข้าจากมือถือ = Wi-Fi/LAN เดียวกัน (Perth เลือก 30 ธ.ค. 2026 แทน Tailscale): `PhoneDoor.swift` เปิด TLS ที่พอร์ตถัดไป (47833) บนที่อยู่ private ของ `en*` แล้วส่งไบต์ต่อให้ 127.0.0.1 · ใบรับรองสร้างครั้งเดียวที่ `~/.chorus/phone-key/` (ลบ = ต้องจับคู่ใหม่ทุกเครื่อง) · QR พก SHA-256 ของใบรับรองใน `#pin=` และชื่อ `.local` ใน `&host=` เผื่อ IP เปลี่ยน · แอปมือถือปฏิเสธใบรับรองอื่น และปฏิเสธ `http` ที่ไม่ใช่เครื่องตัวเอง
- จับคู่ได้สองทาง: QR หรือหาเอง (30 ธ.ค. 2026) — Mac ประกาศ Bonjour `_chorus._tcp` บน listener TLS · มือถือส่ง hash ของเลขตัวเองก่อนได้เลขของ Mac แล้วทั้งสองจอแสดงเลข 6 หลักจากใบรับรอง+เลขสองฝั่ง (`chorus-daemon/src/knock.rs`) **ห้ามสลับลำดับหรือตัดปุ่ม "เลขตรงกัน" บนมือถือ** ไม่งั้นคนกลางปลอมเป็น Mac ได้ · ถามคนด้วยแผงลอย `PhoneKnock.swift` · เปลี่ยนสูตรเลขต้องแก้ 3 ที่ (knock.rs, `Nearby.swift`, `Knock.kt`) เทสต์ใช้เลขชุดเดียวกัน `541291`
- Network.framework: พอร์ตเดียวกับ loopback ใช้ซ้ำไม่ได้แม้คนละที่อยู่ · callback ของสองฝั่งต้องอยู่ queue เดียวกัน · ห้ามผสม `.defaultMessage` กับ `.finalMessage` (ก้อนสุดท้ายไม่ถูกส่ง) ใช้ `.defaultStream`
- ลองครบกับ Codex/Claude จริงบน Android emulator และ iOS Simulator แล้ว · **ยังไม่ได้ลอง:** เครื่องจริง (ไฟร์วอลล์ของ macOS จะถามให้อนุญาตครั้งแรก), กล้องสแกน QR, และการกดสวิตช์ในตั้งค่าด้วยเมาส์จริง (ตอนลองเปิดด้วย `-chorus.phones YES`)
- actor `chorus` ใน ledger คือหมายเหตุของแอป (เช่น "คุณหยุดเทิร์นนี้") ไม่ใช่ agent: ถามว่า "ใครตอบล่าสุด" ให้ใช้ `LedgerEvent.isReply`
- Codex รันแต่ละคำสั่งใน process group ของตัวเอง — `killpg` ที่ bridge ไม่ถึง การหยุดจึงใช้ `kill_tree` (`strays::below`)
- เทสต์บน JVM จับ `NetworkOnMainThreadException` ไม่ได้ (เคยเด้งเมื่อ Mac ตอบช้า) — แก้เครือข่ายแล้วต้องลองใน emulator
- thread ของ Android เป็น `reverseLayout` และจำ `following` จากตอนคนเลื่อนเสร็จ ไม่ใช่จากตำแหน่งขณะข้อความใหม่เข้า

### 7.2c ตัวตรวจ context ต้องอ่านอย่างเดียว (21 ต.ค. 2026 → 18 พ.ย. 2026)
`Session::assemble_report` / `inspector::inspect` ประกอบ context เหมือนเทิร์นจริงแต่ **ไม่นับ `hits` ของความจำ** (`memory::ranked_with` แยกจาก `relevant_with` ที่นับ) — ถ้านับ ทุกครั้งที่เปิดแผงจะเปลี่ยนอันดับความจำของเทิร์นถัดไป · ผล `ContextReport` มาจาก bookkeeping ของ assembler เอง ไม่มี model call · ตัวเลข cache hit มาจาก `usage` ใน reply ของ `session/prompt` (bridge ทั้งสอง `inputTokens` **ไม่รวม** cache) ไม่ใช่ `usage_update` · preview "ถ้าส่งให้ agent อื่น" ใช้ `brief_for` ตัวเดียวกับ `handoff()` จึงเพี้ยนจากของจริงไม่ได้ · ขนาดหน้าต่างของ agent ที่ยังไม่เคยรันไม่มีทางรู้ (ACP ไม่ให้ถามก่อนเปิด session) → ใช้ budget เดิมและบอกผู้ใช้ ห้ามเดาเลข

### 7.3 repo เงาสำหรับ checkpoint
ต้องยึด `.gitignore` ของผู้ใช้ ไม่งั้น `.chorus/` จะโตกว่าโปรเจกต์จริง

### 7.4 ledger บวม
tool output ดิบทำให้ log โตเป็น GB ได้ (Codex เคยเจอ — issue #24948)
เก็บ output ใหญ่แยก blob แล้วอ้างด้วย hash ตั้งแต่วันแรก

### 7.5 ACP — ข้อเท็จจริงที่ยืนยันจากสเปกแล้ว
- transport = **newline-delimited JSON over stdio** ไม่ใช่ Content-Length header แบบ LSP
- `protocolVersion` เป็น **integer `1`** ไม่ใช่ string
- `session/new` ต้องมี `cwd` + `mcpServers`; `session/load` ต้องมี `sessionId` + `cwd` + `mcpServers`
- `session/update` เป็น tagged union ผ่านฟิลด์ `sessionUpdate`
- **client เป็นคนถือไฟล์** — agent ต้องขอ `fs/read_text_file` ผ่านเรา
  แปลว่า permission engine ของเราแทรกตรงนี้ได้ ไม่ต้อง sandbox ซ้อน sandbox

### 7.6 Codex ไม่มี ACP ในตัว — ต้องผ่าน bridge (ยืนยันจากเครื่องจริง 11 ก.ย. 2026)
`codex-cli 0.153.4` **ไม่มี** subcommand `acp` (`codex acp` = ตกลง TUI แล้วตายเพราะ `stdin is not a terminal`)
ที่มีคือ `codex mcp-server` (stdio) กับ `codex app-server` (experimental, JSON-RPC ของตัวเอง) — ทั้งคู่ไม่ใช่ ACP
**ทางที่ใช้**: bridge `@agentclientprotocol/codex-acp` (npm, v1.11.0, bin `codex-acp`)
เดิมชื่อ `@zed-industries/codex-acp` — deprecated แล้ว อย่าใช้ตัวเก่า
คำสั่ง probe จริง: `cargo run --bin acp-probe -- --cwd /tmp/acp-scratch -- npx -y @agentclientprotocol/codex-acp`

---

## 8. ถัดไป

### สไปก์ที่ 1 — ACP กับ Codex จริง ✅ (probe สำเร็จ 11 ก.ย. 2026 ผ่าน bridge)
รันผ่าน `@agentclientprotocol/codex-acp` v1.11.0 (ดู 7.6) auth = ChatGPT login
transcript อยู่ที่ราก repo (`acp-probe-*.jsonl`, gitignored) — 1789059819734 = probe เต็ม

**คำตอบสามข้อ:**
- **Q1 session/load** — รองรับ (`loadSession:true`) แต่ **replay ประวัติกลับมา ~12–14 เฟรม** ไม่ใช่ no-replay
  ไม่กระทบ "ledger = SoT" — เราทิ้ง replay ของ codex ทิ้ง ใช้ ledger เราต่อ แค่ต้องรู้ว่ามันจะส่งมา
- **Q2 permission** — ✅ **คุมได้ที่ ACP layer** ถ้า pin โหมดถูก (ครั้งแรกสรุปผิดว่า ❌ เพราะทดสอบผิด —
  ยิงแต่ write ที่ sandbox อนุญาตอยู่แล้ว)
  โหมดของ bridge (จาก `AgentMode` ใน bundle):
  | mode | approvalsReviewer | sandbox |
  |---|---|---|
  | `agent` (default) | `auto_review` — โมเดล codex อนุมัติเอง เราไม่เห็น request | workspace-write |
  | `read-only` | **`user` — request วิ่งมาที่ `session/request_permission` ของเรา** | workspace-write |
  | `agent-full-access` | — | danger-full-access |
  `session/set_mode "read-only"` ทำงานจริง (`--mode read-only` ใน probe)
  ใต้ sandbox `workspace-write`: write ใน workspace + `/tmp` ไม่ต้องขอ; **write นอกนั้น / network / คำสั่ง →
  `on-request` → `user` → probe เราได้ `session/request_permission`** (ทดสอบ: เขียน `~/acp-outside-test.txt`
  ในโหมด read-only → probe ปฏิเสธ → `stopReason: cancelled` ไฟล์ไม่ถูกสร้าง)
  bridge map ตัวเลือกของ codex (`accept_execpolicy_amendment` ฯลฯ) เป็น ACP `kind` (allow_once/allow_always/reject_once) ให้แล้ว — engine เราคีย์ที่ `kind` ได้
  ⚠️ **`approvalPolicy` ทั้งสองโหมดคือ `on-request` = โมเดล codex เลือกเองว่าจะถามเมื่อไหร่** ไม่ใช่ทุก action ที่ถูกบล็อกจะกลายเป็น prompt
  (เทสต์: `curl` ในโหมด read-only → codex ไม่ถาม รันใน sandbox ที่ `networkAccess:false` แล้ว report fail กลับโมเดลเอง)
  → **กำแพงจริงคือ sandbox** (`networkAccess:false`, write เฉพาะ workspace) `session/request_permission` เป็นแค่ทาง escalation ตอน codex เลือกถาม
  **adapter Phase 2**: `session/new` แล้ว `session/set_mode read-only` ทันที; ถ้าอยากให้ทุก write ใน workspace ผ่าน engine ด้วย
  ต้อง `sandboxMode: read-only` (ไม่ใช่ workspace-write) — bridge ไม่มี preset ต้องลองผ่าน `CODEX_CONFIG`
- **Q3 โครงสร้าง** — ✅ ดีกว่าที่กลัว ได้ `tool_call` / `tool_call_update` แยกชัด + `agent_thought_chunk`
  แยกจาก `agent_message_chunk` + `usage_update` (token count มาด้วย) → **ไม่ต้องเขียน text parser เปราะ ๆ**

**สรุปสไปก์ 1**: Q1 ✅ Q2 ✅ Q3 ✅ — ผ่านครบ · probe ได้ flag `--mode` (ส่ง `session/set_mode` หลัง `session/new`) ทำงานจริง

### สไปก์ที่ 2 — handoff eval (ทำไปแล้ว 7 เคส · ผ่าน 7/7)
`python3 evals/handoff/score.py` → 7/7 (100%) เป้าคือ ≥70%

**แต่ยังอย่าเพิ่งเชื่อตัวเลขนี้เต็มร้อย** ทั้ง 7 เคสเป็นงานที่เลือกมาจาก repo ตัวเอง
(in-domain ทั้งหมด) และคนเขียน brief คือคนให้คะแนนเอง สเปกเดิมบอกให้ใช้ *งานจริงของ Perth*
ซึ่งยังไม่มีสักเคส — เคสที่ 8 เป็นต้นไปควรเป็นงานนอก repo นี้ และถ้าเป็นไปได้ให้คนอื่นให้คะแนน
failure note ของแต่ละเคสมีค่ากว่าตัวเลขรวม (เคส 06 จับได้เองว่า agent พลาด `refresh()`
เพราะชื่อฟังก์ชันไม่มีคำว่า checkpoint ให้ grep เจอ)

### Phase 1 (หลังสองสไปก์)
- SwiftUI shell ตัวจริง — แชท, diff review, context inspector
- compaction ladder L1/L2 ด้วย Ollama ตอนเครื่อง idle (ผูกกับ thermal state + แบตเตอรี่)
- embedding ด้วย MLX บน Apple Silicon (หรือ `NLEmbedding` ถ้าเอาเบา)
- memory store + projector ไป `CLAUDE.md` / `AGENTS.md` / `GEMINI.md`

---

## 9. Handoff brief format (ใช้ทั้งในแอปและในสไปก์ที่ 2)

```json
{
  "goal": "แก้ N+1 query ในหน้า order list ให้เหลือ < 200ms",
  "done": ["พบว่า OrderRepo.findAll โหลด relation ทีละแถว", "เพิ่ม index แล้ว (migration 0042)"],
  "pending": ["เขียน eager-load ใน findAll", "รัน test ชุด order"],
  "constraints": ["ห้ามแตะ schema เพิ่ม", "ต้องผ่าน pnpm test:order"],
  "files": ["src/order/repo.ts:88", "migrations/0042_*.sql"],
  "diff": "<unified diff ตั้งแต่ checkpoint>",
  "handoff": { "from": "claude-opus", "to": "codex", "reason": "rate_limit", "at": "..." }
}
```

Handoff pipeline 5 ขั้น: **Freeze → Repack → Brief → Verify → Resume**
(Verify = ให้ agent ใหม่ echo-back ความเข้าใจก่อนลงมือ ผู้ใช้แก้ brief ได้ก่อนปล่อย)

---

## 10. Context budget (หน้าต่าง 200k เป็นตัวอย่าง)

| ชั้น | เพดาน | เต็มแล้วทำยังไง |
|---|---|---|
| System + skill | คงที่ | ปิด skill ที่ไม่เกี่ยว |
| Task state | 5% | **ไม่มีวันตัด** |
| Memory | 9% | ลด top-k |
| Conversation | 38% | ไล่ลง L1 → L2 (ย่อก่อนทิ้ง) |
| Code/diff | 26% | เปลี่ยนเป็น manifest ให้ agent เรียกอ่านเอง |
| Reserve | 16% | กันไว้ให้โมเดลตอบ |

Rung ladder: 10 เทิร์นล่าสุด = L0 · เทิร์น 11–40 = L1 · เก่ากว่านั้น = L2 · ข้าม session = L3

---

## 11. วิธีทำงานที่เจ้าของโปรเจกต์อยากได้

- **อธิบายเหตุผลก่อนเปลี่ยนอะไรที่ไม่ trivial** — architecture, dependency, schema, refactor
- **ถามก่อนทำ high-impact**: เปลี่ยน schema/migration, เพิ่ม-ถอด dependency, แก้ contract ใน `types.rs`,
  ลบไฟล์หรือ rename เป็นวงกว้าง, เปลี่ยน CI/deployment
- ทำ **เล็ก ตรงจุด typed** ดีกว่ารื้อใหญ่ ตามแบบแผนที่มีอยู่แล้วก่อนสร้างแบบแผนใหม่
- **รัน validation จริงก่อนบอกว่าเสร็จ** แล้วรายงานว่ารันอะไร ผ่านไหม อะไรที่ยังไม่ได้ตรวจ
- ห้าม commit/push/สร้าง PR เว้นแต่ถูกสั่ง
- ห้ามอ่านหรือพิมพ์ `.env` / credential / token
- ถ้ามี Serena MCP ให้ใช้สำรวจ symbol ก่อนแก้โค้ดหลายไฟล์

---

## 12. เอกสารฉบับเต็ม

อยู่ในรีโปที่ `docs/ref/` (มิเรอร์จาก Claude project **"AI Agent All In One"**):

- `docs/ref/Chorus_design.md` — blueprint: pain point, หลักการ, สถาปัตยกรรม, adapter, UI/UX, roadmap
- `docs/ref/Chorus_storage_spec.md` — สเปกการเก็บข้อมูลฉบับเต็ม
- `docs/ref/Chorus_phase0_status.md` — สถานะล่าสุด
- (มี `.html` + `_files/` ที่เซฟหน้า artifact มาด้วย — อ่าน `.md` พอ ตัว `_files/` ควร gitignore)

Artifact (มีไดอะแกรมกับ wireframe):
- Design blueprint — https://claude.ai/code/artifact/46e28c3e-8410-4446-ae5d-b7c0b865cc98
- Storage spec — https://claude.ai/code/artifact/d9b8ceb2-e6a9-4f63-a929-608f4c66725f

อ้างอิงภายนอกที่ใช้ตัดสินใจ:
- Claude Agent SDK sessions — https://code.claude.com/docs/en/agent-sdk/sessions
- Agent Client Protocol — https://agentclientprotocol.com/protocol/overview
- TOON benchmarks (ข้อมูลรูปตารางประหยัด token 30–60%) — https://toonformat.dev/guide/benchmarks
- TOON vs JSON, ข้อควรระวังเรื่อง "ค่าสอนไวยากรณ์" — https://arxiv.org/abs/2603.03306

---

## Agent skills

### Issue tracker

Issues/specs live as local markdown under `.scratch/<feature>/`. See `docs/agents/issue-tracker.md`.

### Triage labels

Default canonical vocabulary (`needs-triage`, `needs-info`, `ready-for-agent`, `ready-for-human`, `wontfix`). See `docs/agents/triage-labels.md`.

### Domain docs

Single-context: `CONTEXT.md` + `docs/adr/` at repo root. See `docs/agents/domain.md`.
