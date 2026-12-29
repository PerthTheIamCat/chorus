# T3 Code vs Chorus — ทำไมถึงอยากใช้ T3 Code มากกว่า

> วิจัยวันที่ 25 พ.ย. 2026 · T3 Code อ่านจาก repo `pingdotgg/t3code` ที่ commit
> [`9e38508`](https://github.com/pingdotgg/t3code/tree/9e385083d6255d4f4a94153ed25533f309f0da16)
> (release ล่าสุด `v0.1.12` 25 พ.ย. 2026 + nightly `v0.1.13-nightly.20261125.5245`) ·
> Chorus อ่านจาก branch `claude/project-thread-2aimul` (HEAD `e0b40ea`, หลัง 0.5.1)
>
> แหล่งของ T3 Code มีแค่ primary source: README, `docs/`, `package.json`, source tree และ GitHub API
> **ไม่ได้เปิดเว็บ t3.codes และไม่ได้รันแอปจริง** ข้อที่เป็นการอนุมานจะเขียนกำกับว่า *(อนุมาน)*

---

## สรุปสั้น

1. **T3 Code ทำ "คำขายหลัก" ของ Chorus ไปแล้ว** คือหลาย agent ในเธรดเดียว เปลี่ยนโมเดลกลางเธรดได้
   และส่ง context ข้ามเจ้า (portable handoff) ส่วน Chorus ยังเหลือของที่ T3 ไม่มีอยู่บ้าง ได้แก่ความจำร่วม
   + คิวอนุมัติ, Seatbelt, การ mask secret และ relay อัตโนมัติตอนชนลิมิต แต่ของพวกนี้เป็นสิ่งที่**คนใช้ไม่ได้เห็นทุกวัน**
2. **T3 ใช้ harness ตัวจริงของแต่ละเจ้า** คือ Claude ผ่าน `@anthropic-ai/claude-agent-sdk` และ Codex ผ่าน Codex
   app-server ส่วนเจ้าอื่นใช้ ACP แต่ Chorus คุยกับ Claude และ Codex ผ่าน **bridge ACP ของบุคคลที่สามที่เรียกด้วย `npx`**
   แล้ว **spawn bridge ใหม่ + `initialize` + `session/new` ทุกเทิร์น**
   ผลที่น่าจะตามมาคือเทิร์นแรกของทุกข้อความช้า และพฤติกรรมไม่ตรงกับ CLI ที่ user คุ้นเคย *(อนุมานจากโค้ด ยังไม่ได้วัด)*
3. **เรื่องสิทธิ์ T3 คาดเดาได้กว่า** T3 มีกฎเขียนไว้ว่า "ห้ามจำลองโหมดที่ provider ไม่รองรับ" และใช้โหมดของ provider ตรง ๆ
   ส่วน Chorus มี 3 โหมดของตัวเอง แล้วบังคับใช้ด้วย Seatbelt บวกย้อนไฟล์หลังเทิร์น CLAUDE.md เองก็บันทึกว่าบางโหมด
   ใช้กับบาง agent ไม่ได้
4. **git คือ workflow หลักของ T3** ทุกเธรดเลือกใช้ worktree ของตัวเองได้ มี diff แยกต่อเทิร์น และ commit/push/PR
   ได้ด้วยปุ่มเดียว ส่วน Chorus เอา "Commit & PR" ไปไว้ในเมนู "เพิ่มเติม" และ worktree มีเฉพาะเลนของ Orchestra
5. **ใน Chorus มีแนวคิดที่ต้องเรียนก่อนเริ่มงานเยอะกว่า** หน้าจอแรกมี 3 มุมมอง (สนทนา/โต๊ะงาน/Orchestra)
   ปุ่ม ส่งไม้/เทียบ agent แผงข้อมูล 5 แท็บ และค่าเริ่มต้นคือ "Auto route" ที่เรียก router model ก่อนทุกข้อความ
   **แต่ตัวเลขจำนวน settings ไม่ใช่ประเด็น** เพราะ T3 มีหน้า settings ~27 หน้า มากกว่า Chorus (18 หน้า)
   ต่างกันที่ T3 ไม่บังคับให้ต้องเข้าใจหน้าพวกนั้นก่อนเริ่มงาน
6. **ความเชื่อใจเรื่องความเสถียรต่างกันมาก** Chorus เขียน UI ใหม่ 3 รอบในสองวัน (0.4.0 → 0.5.0, 19–20 พ.ย.)
   และ changelog ทุกรอบเขียนว่า "ยังไม่เคยเปิดดูบน Mac จริง" ส่วน T3 มีงบ performance ใน CI, มี replay fixture
   ที่อัดจาก provider จริง และประกาศว่า "dropped frame = bug"

---

## ลองใช้จริง (25 พ.ย. 2026 · debug build จาก `e0b40ea` · โปรเจกต์ `~/chorus-uitest`)

สิ่งที่เห็นเองบนหน้าจอ ไม่ใช่อนุมาน:

| # | เจอ | ทำไมทำให้ไม่อยากใช้ |
|---|---|---|
| 1 | เปิดแอปแล้ว 3–5 วิแรกขึ้น **"0 agent พร้อม"** และ picker ขึ้น "เลือกโมเดล" ก่อนจะเปลี่ยนเป็น 3 agent | ความประทับใจแรก = แอปพัง |
| 2 | ข้อความแรกใน session: **TTFT 6.8 วิ** สำหรับ "list files" · เทิร์นถัดไป 2.1 วิ / 1.4 วิ | สนับสนุนข้อ 2 ข้างบน: ต้นทุน spawn bridge อยู่ที่เทิร์นแรก |
| 3 | picker โชว์ `Claude Default (recommended)` แต่ Auto route ส่งไป **Codex gpt-6-luna** และการ์ด router เป็นภาษาอังกฤษปน jargon (`In-Process Fast Router · ความยาก 0.15`) | สิ่งที่เห็นก่อนกดส่ง ≠ สิ่งที่รันจริง |
| 4 | หลังเลือก Claude เอง การ์ด "Auto เลือก Codex" **ค้างอยู่** เหนือช่องพิมพ์ | ข้อมูลเก่าที่ขัดกับเทิร์นปัจจุบัน |
| 5 | สลับโมเดลกลาง session = มีแถบ **"ส่งไม้"** + "Claude รับงาน: *list the files in this folder…*" ซึ่งเป็นข้อความแรก ไม่ใช่งานปัจจุบัน | goal ของ task state = ข้อความแรกเสมอ (ตามที่ตัดสินไว้ใน CLAUDE.md §6) — ผิดเมื่อ session เปลี่ยนเรื่อง; แผง "งาน" และ CLAUDE.md ที่ฉายก็ขึ้น goal เดิม |
| 6 | Codex ตอบ "ไฟล์ในโฟลเดอร์" เป็น **`.chorus/ckpt/*`, `.chorus/store.db`, `AGENTS.md`, `CLAUDE.md`** | Chorus เขียนของตัวเองลง repo ของผู้ใช้ (untracked ทั้งหมด) แล้ว agent เห็นเป็นเนื้องาน |
| 7 | สร้างไฟล์ 1 ไฟล์ → การ์ดบอก **"แก้ 2 ไฟล์ · เครื่องมือ 1 · ล้มเหลว 1 ⚠"**, แผงที่แก้ขึ้น 3 ไฟล์ (`.gitignore`, `.ignore`, `notes_t3test.md`) | `.gitignore`/`.ignore` เขียนโดย hook ของ graft ใน `~/.claude` ที่ claude-agent-acp รันด้วย — แต่ Chorus แปะว่าเป็นงานของ agent · ไม่บอกว่าอะไรล้มเหลว |
| 8 | แถวเครื่องมือขยายแล้วได้แค่ `edit: Write` / `other: ToolSearch` — **ไม่มีชื่อไฟล์ ไม่มี diff inline** | ต้องเปิดแผงขวาแยกถึงจะรู้ว่าแก้อะไร |
| 9 | ค่าใช้จ่ายเทิร์นสร้างไฟล์ 3 บรรทัด = **$0.0952** · context 10% หลัง 3 เทิร์นสั้น | prompt ที่ประกอบเอง (task state + memory + repo-map + guidance) หนักกว่างานจริง |
| 10 | Settings เปิดมาที่ "บัญชีและโควตา" + ลำดับ relay · sidebar มี 17 หน้า · model picker ยาว ~25 รายการรวม Orchestrator 3 ตัว | ตรงกับข้อ 5 ข้างบน |
| 11 | sidebar เต็มไปด้วย `hi` / `session #13` / `เซสชัน #41` (ชื่อไทย/อังกฤษปนกัน) | ชื่อ session อัตโนมัติไม่มีประโยชน์ → หาของเก่าไม่เจอ |

ทดสอบแค่ 3 เทิร์นในโปรเจกต์ทดสอบ ยังไม่ได้ลอง: Orchestra, compare, rewind, โหมดถามก่อน, relay ตอนชนลิมิต

---

## T3 Code คืออะไร

| เรื่อง | สิ่งที่พบ | แหล่ง |
|---|---|---|
| นิยามตัวเอง | "The open-source control plane for coding agents" รัน agent บนเครื่องเราแล้วให้หน้าจอเดียวที่เร็ว | [README.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/README.md) |
| สถานะ repo | MIT · TypeScript · ~79k stars · push ล่าสุด 25 พ.ย. 2026 · release เสถียร `v0.1.12` 25 พ.ย. + nightly หลายตัวต่อวัน | GitHub API `repos/pingdotgg/t3code`, `/releases` |
| ไม่ใช่ harness | ตัวมันเองไม่ใช่ harness แต่ไปใช้ harness ของ Claude Code (Agent SDK) และ Codex (App Server) | [docs/user/faq.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/faq.md) |
| provider | Claude Code, Codex, Cursor, OpenCode, Grok Build, Antigravity, Kiro, Pi, Muse Code, fx + agent ACP ทุกตัว (มี ACP Registry) | README · `packages/provider-*` |
| วิธีคุยกับ provider | Claude ใช้ `@anthropic-ai/claude-agent-sdk ^0.3.321` · Codex ใช้ `effect-codex-app-server` (workspace package) · ตัวอื่นใช้ `packages/provider-acp` ซึ่งยึดสเปก ACP เคร่ง ๆ | [apps/server/package.json](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/apps/server/package.json) · [docs/internals/03_providers.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/internals/03_providers.md) |
| สถาปัตยกรรม | server (`apps/server`) เป็นเจ้าของ provider process, terminal, git, checkpoint และ state · client เป็น web/desktop (Electron `44.10.1`)/mobile (iOS+Android) คุยผ่าน RPC ที่ typed · orchestration เป็นแบบ event-sourced (Orchestrator → EventSink → EffectWorker) | [docs/internals/01_architecture.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/internals/01_architecture.md) · [apps/desktop/package.json](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/apps/desktop/package.json) |
| ข้ามเจ้ากลางเธรด | "Change models in the middle of a thread. Let Claude hand a task to Codex." · handoff เป็น**การเลือกข้อความเดิมตามงบ ไม่ใช่ให้ agent เขียนสรุป** (ดีฟอลต์ 16k token) และให้ agent ใช้ tool อ่านเธรดเพื่อดึงส่วนที่ตัดไป | README · [docs/user/portable-handoffs.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/portable-handoffs.md) |
| thread/project | เธรด = งานหนึ่งชิ้น เลือก "New worktree" ได้ · เธรดที่ไม่มีโปรเจกต์ได้โฟลเดอร์ scratch ของตัวเอง (`~/.t3/scratch/…`) แล้วเปลี่ยนเป็นโปรเจกต์ทีหลังได้ · pin/settle/snooze/archive มี Undo 5 วิ · ลากเพื่อจัดลำดับ | [docs/user/thread-sidebar.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/thread-sidebar.md) |
| ส่งพร้อมกันหลายโมเดล | กด Shift-click โมเดลใน picker แล้วส่ง ได้เธรด + worktree แยกต่อโมเดล ไม่มีโหมด "compare" แยกออกมา | thread-sidebar.md § Start in the background |
| งานเบื้องหลัง | `Cmd+Enter` ส่งแล้วเปิดร่างใหม่ทันที · ระหว่างที่ agent ทำงานเลือก Queue หรือ Steer ข้อความถัดไปได้ | [docs/user/keybindings.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/keybindings.md) |
| diff/checkpoint | diff ต่อเทิร์นแสดงเฉพาะงานของเทิร์นนั้น · checkpoint เก็บใน hidden git refs จึงไม่เพิ่ม commit ใน branch · ถ้า provider ย้อนบทสนทนาไม่ได้จะปฏิเสธการ revert **ก่อน**แตะไฟล์ | [docs/user/source-control.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/source-control.md) · 01_architecture.md § Turn completion |
| git/PR | commit, push, เปิด PR ได้ด้วยปุ่มเดียว · รองรับ GitHub/GitLab/Forgejo/Gitea/Bitbucket/Azure DevOps · ดู diff ทีละ commit ได้ · `mod+f` ค้นในทั้ง diff | README · source-control.md |
| สิทธิ์ | Supervised / Auto-accept edits / Auto / Full access (**ดีฟอลต์ Full access**) เลือกต่อเธรดจาก composer หรือ `mod+shift+a` · approval ของ subagent ขึ้นในเธรดแม่ | [docs/user/permission-modes.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/permission-modes.md) |
| หลักเรื่องความซื่อสัตย์ | "Never emulate missing permission modes" · ถ้า capability เปิดไว้แต่ใช้ไม่ได้จริงถือเป็น bug · "A misleading permission guarantee in T3 is a T3 bug" | 03_providers.md § Honest capabilities |
| คีย์ลัด | มีคีย์ลัดให้ทุกตัวเลือกใน composer: `mod+shift+m` โมเดล · `mod+shift+e` effort · `mod+shift+a` สิทธิ์ · `mod+shift+x` workspace · `mod+shift+g` branch · แก้ได้ทุกตัวใน `~/.t3/userdata/keybindings.json` | keybindings.md |
| performance | "Performance is a feature… we treat a dropped frame as a bug" · มี budget ของ payload บน wire ใน CI · มี server metrics benchmark (CPU/RSS/latency, soak หา leak) · output ของคำสั่งที่กำลังรันไม่วิ่งผ่าน event store | README · [docs/internals/16_performance-regressions.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/internals/16_performance-regressions.md) |
| เทสต์กับของจริง | พิสูจน์พฤติกรรมของ adapter ด้วย replay fixture ที่อัดจาก provider จริง โดยมีเหตุผลว่า "Hand-written protocol frames guess at wire behavior" | 03_providers.md § Cross-provider traps |
| หน้าเปิดครั้งแรก | หน้าเดียว แสดง agent ที่เจอ, โปรเจกต์จากประวัติ Claude Code/Codex/Pi และแอปมือถือ · "Only an agent is needed to start chatting" | [docs/user/welcome-page.md](https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/welcome-page.md) |
| remote/มือถือ | `t3 up` แล้วคุมได้จากมือถือ เว็บ หรือเครื่องอื่น (LAN / Tailscale / T3 Connect) | README · faq.md |
| ขนาด settings | หน้า settings 27 route (`apps/web/src/routes/_chat.settings.*.tsx`) และ component ใน `components/settings/` 176 ไฟล์ | source tree |

---

## เทียบทีละมิติ

| มิติ | T3 Code | Chorus | ใครได้เปรียบเรื่องใช้ทุกวัน |
|---|---|---|---|
| ต่อ Claude/Codex ยังไง | Agent SDK / Codex app-server ซึ่งเป็น harness ตัวจริงของแต่ละเจ้า | bridge ACP ของบุคคลที่สามผ่าน `npx -y @zed-industries/claude-agent-acp` / `@agentclientprotocol/codex-acp` (`crates/chorus-acp/src/codex.rs:27,32`) · package เคยถูก rename ไปแล้วรอบหนึ่ง (CLAUDE.md §3) | T3: พฤติกรรมตรงกับ CLI ที่คุ้นเคยและไม่ต้องรอ bridge ตามรุ่น |
| อายุของ process ต่อเทิร์น | server ถือ provider session ไว้ข้ามเทิร์น *(อนุมานจาก 03_providers.md: "Startup phases… turn start republishes runtime.providerSession")* | `one_turn_decide_inner` เรียก `CodexAgent::start` ทุกเทิร์น (`crates/chorus-cli/src/session.rs:2993,3107`) ซึ่งทำ spawn → initialize → `session/new` (`codex.rs:378-391`) | T3 *(อนุมาน: Chorus ต้องจ่ายค่า node+npx+MCP startup ทุกข้อความ ยังไม่ได้วัด)* |
| ค่าเริ่มต้นตอนกดส่ง | ส่งให้โมเดลที่เลือกไว้ทันที | `sessionMode` ดีฟอลต์เป็น `.autoRoute` (`Shell/ShellModel.swift:125-126`) ซึ่งเรียก router `chorus-openthai-systemone:0.8b` (Ollama) ก่อน (`Shell/ShellRouting.swift:44,75`) ถ้าล้มจะถอยไป heuristic (`crates/chorus-core/src/router.rs:697-700`) ถ้ายังไม่ได้ก็เปิด sheet "เลือกโมเดลก่อนส่ง" (`ShellRouting.swift:97`) | T3: ผลคาดเดาได้และไม่มีขั้นกลางก่อนส่ง |
| โหมดสิทธิ์ | 4 โหมดที่ map ไปยังโหมดจริงของ provider · ถ้า provider ไม่มีโหมดนั้นจะถอยไป Supervised · ดีฟอลต์ Full access | 3 ค่า ถามก่อน / วางแผนก่อน / ให้ทำเลย (`Shell/ShellModel.swift:10-19`) บังคับด้วย Seatbelt + `revert_if_touched` เพราะ "ACP mode คุม Codex ไม่ได้" (CLAUDE.md 7.10) · Antigravity โหมด "ถามก่อน" เขียนไม่ได้ (CLAUDE.md §3) | T3 คาดเดาได้กว่า Chorus ปลอดภัยกว่าในเชิงหลักการ แต่ผู้ใช้อาจเจอไฟล์ถูกย้อนหลังเทิร์นโดยไม่คาดคิด *(อนุมาน)* |
| git / worktree / PR | worktree ต่อเธรด · branch picker `mod+shift+g` · ปุ่มเดียว commit+push+PR · ดู diff ทีละ commit · ผูก PR กับเธรด | "Commit & PR" อยู่ในเมนู "เพิ่มเติม" ของ toolbar (`UI/RootView.swift:163-170`) และในโต๊ะงาน (`UI/WorkbenchView.swift:85`) · worktree มีเฉพาะลูกของ Orchestra (CLAUDE.md 7.29) · rewind/Changes ครอบแค่ cwd (CLAUDE.md §6 "โปรเจกต์หลายโฟลเดอร์") | T3 ชัดเจน |
| diff/review | diff ต่อเทิร์นที่ไม่รวมสิ่งที่ git ดึงเข้ามาเอง · ค้นใน diff ได้ · restore ได้ | ดูทีละ hunk แล้ว เก็บ/ตีกลับ/คอมเมนต์ได้ (CHANGELOG 0.5.0 "โต๊ะงาน") · diff สด ≤ 1 ครั้ง/วิ (`Engine.swift:846-855`) | ใกล้กัน Chorus เด่นเรื่อง per-hunk reject |
| ส่งให้หลายตัวพร้อมกัน | Shift-click โมเดลใน picker ได้เธรดละ worktree | ปุ่ม "เทียบ agent" + `CompareConfirmSheet` + `CompareSheet` (`UI/RootView.swift:71-74`, `UI/Sheets.swift:507-650`) | T3: ไม่ต้องรู้จักโหมดใหม่ |
| ส่งไม้ข้ามเจ้า | เลือกโมเดลของเจ้าอื่นในเธรดเดิม แล้วระบบจัด context ให้เอง | ปุ่ม "ส่งไม้" ใน toolbar (`UI/RootView.swift:146-151`) + `HandoffSheet` + แถบส่งไม้ใน composer (`UI/ComposerView.swift:395-457`) + relay อัตโนมัติตอนชนลิมิต | relay อัตโนมัติเป็นจุดที่ Chorus ยังเหนือกว่า ส่วนการส่งไม้ด้วยมือ T3 ง่ายกว่า |
| มุมมองหลัก | เธรด + composer + แผงขวา (diff/PR/terminal) | segmented 3 มุมมอง สนทนา/โต๊ะงาน/Orchestra (`UI/RootView.swift:137-144`, `Shell/ShellModel.swift:72-82`) + inspector 5 แท็บ งาน/ที่แก้/ความจำ/คอนเท็กซ์/ย้อน (`Shell/ShellModel.swift:45-46`) + โต๊ะงานอีก 3 แท็บ (`Shell/ShellModel.swift:85-86`) | T3: มีที่ให้ดูน้อยกว่า |
| ปุ่มใน composer | โมเดล, effort, สิทธิ์, workspace, branch (ทุกตัวมีคีย์ลัด) | แนบไฟล์, RouteChip, EffortChip, PermissionSwitch, "วางแผนก่อน", ContextRing, ไมค์, ส่ง (`UI/ComposerView.swift:91-106`) | ใกล้กัน แต่ของ Chorus เป็นแนวคิดของ Chorus เอง (route, plan) |
| sheet/modal | (ไม่ได้นับ) | `.sheet(` 17 จุดใน shell (grep) · 7 จุดที่ root (`UI/RootView.swift:69-77`) | — |
| settings | 27 หน้า แต่หน้าแรกคือ General | 18 หน้าใน 4 กลุ่ม (`UI/SettingsWindow.swift:9-96`) · หน้าแรกคือ "บัญชีและโควตา" ที่ขึ้นต้นด้วยลำดับส่งไม้ (`SettingsWindow.swift:41,97,120-122`) · `Toggle(` 40 จุด · `Picker(` 8 จุดใน `Settings.swift` | T3 มีมากกว่าแต่เป็นเรื่องที่ผู้ใช้รู้จักอยู่แล้ว (keybindings, diffs, worktrees) ส่วนของ Chorus เป็นแนวคิดเฉพาะ (Auto route, Orchestra, ความจำที่เรียนรู้, ภาษาโค้ด) |
| onboarding | 1 หน้า "Only an agent is needed" | 1 หน้า: เลือกโฟลเดอร์ + รายชื่อ agent + คีย์ลัด 3 ตัว (`UI/Sheets.swift:148-233`) | เท่ากัน |
| คีย์ลัด | ทุกอย่างแก้ได้ผ่านไฟล์ JSON มี `when` | มีชุดคงที่ · เพิ่งแก้ ⇧⌘I/⇧⌘E ที่ "อยู่ในเมนูแต่ไม่ทำอะไร" (CHANGELOG Unreleased) | T3 |
| ความเร็ว/เสถียร | ใช้ perf budget ใน CI, benchmark server, replay fixture จริง | Unreleased: แก้ streaming ที่ parse ทั้งคำตอบใหม่ทุก token · timer โหลด subagent ทุก 4 วิ (`UI/RootView.swift:58-62`) · bench ของ Chorus วัด token ไม่ได้วัด latency/frame | T3 |
| ความเชื่อใจใน release | release เสถียร + nightly ต่อเนื่อง และมีทีมดูแล | 0.4.0, 0.4.1, 0.5.0 ออกในสองวัน แต่ละรอบเขียนใหม่ทั้งหน้าต่าง · "ยังไม่เคยเปิดดูบน Mac จริง" (`CHANGELOG.md:57,61,80`) · มีวลี "ยังไม่เคย…/ยังไม่ได้ทดสอบ…" 21 จุดใน CLAUDE.md+CHANGELOG | T3 |
| remote/มือถือ | ทำได้เต็มรูปแบบ (web, iOS, Android, Tailscale) | `chorusd` + pairing + Settings › มือถือ (CLAUDE.md §3, `RemotePairingView.swift`) | T3 |
| สิ่งที่ Chorus มีแต่ T3 ไม่มี (เท่าที่เห็นใน docs) | — | ความจำร่วม + คิวอนุมัติ + projector ไป CLAUDE.md/AGENTS.md · Seatbelt ที่กันการเขียนนอก workspace · mask/inject secrets · relay อัตโนมัติตอนชนโควตา · นับ token ภาษาไทยถูกต้อง · ตัวตรวจ context · Orchestra ที่มีแผน | Chorus แต่เป็นของที่ "ไม่เห็นจนกว่าจะเกิดเรื่อง" |

หมายเหตุ: T3 เองก็มี secrets (1Password), managed policy, MCP ของ T3 ที่ฉีดเข้าเธรด และ subagent
(`docs/user/secrets*.md`, `managed-policy.md`, 03_providers.md § T3 MCP tools) ยังไม่ได้อ่านลึกว่าทำได้ระดับเดียวกับ Chorus หรือไม่

---

## สิ่งที่ Chorus ทำให้ผู้ใช้ต้องคิดเกิน

ด้านล่างคือแนวคิดที่ผู้ใช้ต้องเข้าใจก่อนจะมั่นใจว่ากดส่งแล้วจะเกิดอะไร โดย T3 ไม่มีแนวคิดเทียบเท่าบนเส้นทางหลักเลย

1. **Auto route กับ router model** เป็นค่าเริ่มต้น ข้อความแรกจึงยังไม่รู้ว่าจะไปถึงโมเดลไหน ต้องอ่าน `routeStatus`
   ก่อน และ router ต้องใช้ Ollama กับโมเดลเฉพาะ (`ShellRouting.swift:44`) ถ้าไม่มีก็ถอยไปใช้ heuristic อย่างเงียบ ๆ
2. **ส่งไม้ / relay / brief / Verify** มีทั้งปุ่ม แถบ sheet และหน้า settings ที่เปิดเป็นหน้าแรก ทั้งที่สำหรับผู้ใช้ส่วนใหญ่
   การเปลี่ยนเจ้าก็คือ "เลือกโมเดลอื่น" เหมือนที่ T3 ทำ (Chorus ไปทางนี้แล้วใน 7.32 แต่ UI ยังเก็บของเดิมไว้)
3. **สามมุมมอง (สนทนา/โต๊ะงาน/Orchestra)** กับ **inspector 5 แท็บ** ผู้ใช้ต้องรู้ว่าแต่ละอย่างอยู่ที่ไหน
   เช่น diff อยู่ทั้งใน inspector › ที่แก้ และโต๊ะงาน › ที่แก้ไป
4. **เทียบ agent** เป็นโหมดแยกที่มี confirm sheet ส่วน T3 ทำแค่ Shift-click โมเดลในตัวเลือกเดิม
5. **ความหมายของสิทธิ์** "ถามก่อน" ไม่ได้แปลว่า agent จะถามเสมอ Codex อาจไม่ถามแล้วโดนย้อนไฟล์ (7.10)
   ส่วน Antigravity ในโหมดนี้เขียนไม่ได้เลย ผู้ใช้จึงต้องจำว่าโหมดไหนใช้กับเจ้าไหนได้
6. **ความจำที่ต้องอนุมัติ / บทเรียน / skill ที่ฉาย** ตอนนี้ดีฟอลต์เป็น Auto แล้ว (7.32) แต่ยังมีแท็บความจำ
   หน้า "ความจำที่เรียนรู้" และคิว `suspicious` ให้ดูแล
7. **โครงสร้างข้อมูลของ Chorus เอง** ได้แก่ ledger, shadow repo `.chorus/ckpt`, `.chorus/skills`, `.chorus/mcp.json` และ trust ต่อโปรเจกต์
   ล้วนเป็นสิ่งที่ผู้ใช้ต้องรู้ว่ามีอยู่ ถ้าอยากเข้าใจว่าทำไม agent เห็นหรือไม่เห็นอะไร
8. **ความไม่แน่นอนของรุ่น** เมื่อ changelog เขียนเองว่ายังไม่ได้เปิดบน Mac จริง ผู้ใช้ต้องคอยระวัง bug ทุกครั้งที่อัปเดต
   ซึ่งทำลายความรู้สึกที่ว่า "แค่เปิดแล้วทำงานได้" *(อนุมาน)*

---

## ข้อเสนอที่ทำได้จริง (เรียงตามผลต่อการใช้ทุกวัน)

1. **วัดก่อนว่าเทิร์นช้าแค่ไหน แล้วถือ bridge ไว้ข้ามเทิร์น** โดยวัด time-to-first-token ของ Chorus
   เทียบกับ `claude` / `codex` CLI บนเครื่องเดียวกัน ถ้าผลยืนยันว่าช้า ให้เก็บ `CodexAgent` ไว้ต่อ session
   (ใช้ `session/load` ได้แต่มี replay ตามสไปก์ 1 Q1) แทนการ spawn ใหม่ที่ `session.rs:3107`
   ledger ยังเป็น SoT เหมือนเดิม (2.2) เพราะแค่ไม่ต้องเริ่ม process ใหม่ ⚠️ ต้องตัดสินเรื่องอายุของ process
   กับการเปลี่ยน env/secret ระหว่างเทิร์น (ตอนนี้ฉีด secret ใหม่ได้เพราะ spawn ใหม่ทุกครั้ง)
2. **เปลี่ยนค่าเริ่มต้นจาก Auto route เป็น "โมเดลที่ใช้ล่าสุด"** และให้ router เป็น opt-in แก้แค่ค่าดีฟอลต์ที่
   `ShellModel.swift:126` ไม่ต้องแก้ logic ใน Rust
3. **ให้ git อยู่บนเส้นทางหลัก** มีปุ่ม Commit/Push/PR ในแถบ composer หรือ title bar ไม่ซ่อนในเมนู "เพิ่มเติม"
   และพิจารณาให้ "session ใหม่ใน worktree ใหม่" เป็นตัวเลือกตอนสร้าง session โดยใช้ worktree ที่มีอยู่แล้วของ Orchestra
4. **ยุบแนวคิดเข้าไปใน model picker** ให้ส่งไม้ = เลือกโมเดลของเจ้าอื่น (ต่อจาก 7.32) และเทียบ agent = เลือกหลายโมเดล
   แล้วถอดปุ่ม ส่งไม้/เทียบ agent ออกจาก toolbar ไปไว้ใน ⌘K
5. **ซ่อน Orchestra และโต๊ะงานจนกว่าจะถูกใช้** ให้ segmented control เหลือแค่สนทนา ส่วนโต๊ะงานเปิดจาก diff badge
   และ Orchestra เปิดเมื่อมีงานย่อยจริง ส่วน inspector ลดเหลือ ที่แก้ / คอนเท็กซ์ แล้วย้ายแท็บอื่นไปเป็นขั้นสูง
6. **ทำให้สิทธิ์ซื่อสัตย์ต่อ provider แบบที่ T3 ทำ** แสดงบนการ์ดเทิร์นว่าใครเป็นคนบังคับใช้ (provider หรือ Seatbelt)
   ถ้ามีการย้อนไฟล์ให้แสดงการ์ดว่าย้อนอะไรไปเพราะอะไร และซ่อนโหมดที่ agent ตัวนั้นใช้ไม่ได้ (เช่น "ถามก่อน" ของ Antigravity)
7. **กติกาออก release: ห้ามปล่อย UI ที่ยังไม่ได้เปิดบน Mac** ใช้ skill `run` กับ checklist ต่อหน้าจอ และเพิ่ม bench
   ด้าน latency (เวลาเปิดแอป, time-to-first-token, frame ตอน stream) คู่กับ bench token ที่มีอยู่
8. **settings เปิดที่ "ทั่วไป"** แล้วรวม Auto route, Orchestra, ความจำที่เรียนรู้, ภาษาโค้ด และค่าใช้จ่ายไว้ในกลุ่ม "ขั้นสูง"
9. **(ทางเลือกเชิงกลยุทธ์ ต้องคุยกัน)** ถ้าจุดขายที่เหลือคือความจำร่วม secret และ sandbox ลองพิจารณาทำของพวกนี้
   เป็น MCP server หรือ layer ที่ใช้ร่วมกับ T3 ได้ แทนการแข่งเรื่อง shell ทั้งตัว T3 ฉีด MCP ของตัวเองเข้าเธรด
   และมีหน้า "Connect outside agents over MCP" แต่ **ยังไม่ได้ตรวจว่า T3 ให้ผู้ใช้เพิ่ม MCP server เองได้แค่ไหน**

---

## แหล่งอ้างอิง

T3 Code (ทุกลิงก์ pin ที่ commit `9e385083d6255d4f4a94153ed25533f309f0da16`):
- README — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/README.md
- Architecture — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/internals/01_architecture.md
- Providers — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/internals/03_providers.md
- Web UI — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/internals/10_web-ui.md
- Performance regressions — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/internals/16_performance-regressions.md
- Permission modes — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/permission-modes.md
- Portable handoffs — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/portable-handoffs.md
- Thread sidebar — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/thread-sidebar.md
- Source control — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/source-control.md
- Keybindings — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/keybindings.md
- Composer — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/composer.md
- Welcome page — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/welcome-page.md
- FAQ — https://github.com/pingdotgg/t3code/blob/9e385083d6255d4f4a94153ed25533f309f0da16/docs/user/faq.md
- `apps/server/package.json`, `apps/desktop/package.json` ที่ commit เดียวกัน
- GitHub API: `repos/pingdotgg/t3code` (stars/license/pushed_at), `/releases` (25 พ.ย. 2026)

Chorus (HEAD `e0b40ea`):
- `apps/macos/Sources/Chorus/UI/RootView.swift:58-62, 69-77, 137-185`
- `apps/macos/Sources/Chorus/UI/ComposerView.swift:91-106, 341-372, 395-457`
- `apps/macos/Sources/Chorus/UI/SettingsWindow.swift:9-97, 120-122`
- `apps/macos/Sources/Chorus/UI/Sheets.swift:148-233 (WelcomeView), 243 (HandoffSheet), 507-650 (Compare), 663-698 (RouteReviewSheet)`
- `apps/macos/Sources/Chorus/Shell/ShellModel.swift:10-19, 45-46, 72-86, 125-126`
- `apps/macos/Sources/Chorus/Shell/ShellRouting.swift:31-44, 64-100`
- `apps/macos/Sources/Chorus/Engine.swift:769-788, 846-855`
- `crates/chorus-cli/src/session.rs:2993, 3107`
- `crates/chorus-acp/src/codex.rs:27, 32, 72-102, 378-391`
- `crates/chorus-core/src/router.rs:647-700`
- `CHANGELOG.md:6-95` · `CLAUDE.md` §3, §6, 7.10, 7.15, 7.29, 7.32
