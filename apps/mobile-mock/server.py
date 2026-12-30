#!/usr/bin/env python3
"""A Mac that is not there: docs/mobile/api.md with made-up sessions.

    python3 apps/mobile-mock/server.py [port]     # prints the pairing link

Send "ask" in a thread to get a permission, "question" for a question; any
other text gets a streamed answer.
"""
import hashlib, json, queue, sys, threading, time, uuid
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
from urllib.parse import parse_qs, unquote, urlparse

PORT = int(sys.argv[1]) if len(sys.argv) > 1 else 47900
PAIR, TOKEN = "mock-pair", "mock-token"
KNOCK = {}
now = lambda: int(time.time() * 1000)
lock, streams, seen, seq = threading.RLock(), [], set(), [100]


def nxt():
    seq[0] += 1
    return seq[0]


def session(i, project, title, agent, status, ago, preview):
    return {"id": i, "project": project, "title": title, "agent": agent, "model": "", "status": status,
            "updated_at": now() - ago * 60_000, "preview": preview}


S = {s["id"]: s for s in [
    session("shop-1", "shop", "แก้หน้าตะกร้าให้คำนวณส่วนลด", "codex", "waiting", 1, "ขอรัน npm test"),
    session("shop-2", "shop", "เพิ่มหน้าค้นหาสินค้า", "claude", "idle", 42, "เสร็จแล้ว เทสต์ผ่าน 18 ตัว"),
    session("blog-1", "blog", "ย้ายบล็อกไป Astro", "antigravity", "idle", 900, "เหลือหน้า RSS"),
]}
M = {i: [] for i in S}
ASK = {i: None for i in S}
for i in S:
    for n in range(40):
        M[i] += [{"seq": nxt(), "kind": "user", "text": f"ข้อความเก่าที่ {n + 1}", "at": now() - 9_000_000},
                 {"seq": nxt(), "kind": "agent", "agent": S[i]["agent"], "text": "ทำแล้ว", "at": now() - 8_900_000}]
M["shop-1"] += [
    {"seq": nxt(), "kind": "user", "text": "ส่วนลดคำนวณผิดเวลามีสินค้าหลายชิ้น ช่วยแก้หน่อย", "at": now() - 300_000},
    {"seq": nxt(), "kind": "tool", "text": "อ่าน src/cart.ts", "status": "completed", "at": now() - 290_000},
    {"seq": nxt(), "kind": "tool", "text": "แก้ src/cart.ts", "status": "completed", "at": now() - 280_000},
    {"seq": nxt(), "kind": "agent", "agent": "codex", "at": now() - 270_000,
     "text": "เจอแล้ว: คูณจำนวนหลังหักส่วนลด\n\n```ts\nconst total = items.reduce((sum, item) => sum + item.price * item.quantity * (1 - item.discount), 0)\n```\n\nขอรันเทสต์ก่อนสรุป"}]
ASK["shop-1"] = {"id": "q1", "kind": "permission", "agent": "codex", "title": "npm test", "detail": "รันใน ~/shop",
                 "options": [], "allow_other": False}
FILES = [{"path": "src/cart.ts", "added": 3, "removed": 1, "status": "modified"},
         {"path": "src/cart.test.ts", "added": 24, "removed": 0, "status": "added"}]
DIFF = """--- a/src/cart.ts
+++ b/src/cart.ts
@@ -10,5 +10,7 @@ export function total(items: Item[]) {
   if (!items.length) return 0
-  return items.reduce((sum, i) => sum + i.price - i.discount, 0) * items.length
+  return items.reduce(
+    (sum, i) => sum + i.price * i.quantity * (1 - i.discount), 0,
+  )
 }
"""


def push(event, data):
    with lock:
        for q in streams:
            q.put((event, data))


def status(i, s, preview=None):
    S[i].update(status=s, updated_at=now(), **({"preview": preview} if preview else {}))
    push("session", S[i])


def say(i, kind, text, **more):
    m = {"seq": nxt(), "kind": kind, "text": text, "at": now(), **more}
    M[i].append(m)
    push("message", {"session": i, "message": m})


def ask(i, **a):
    ASK[i] = {"id": uuid.uuid4().hex[:6], "agent": S[i]["agent"], "options": [], "allow_other": False, "detail": "", **a}
    push("ask", {"session": i, "ask": ASK[i]})
    status(i, "waiting", a["title"])


def turn(i, text):
    status(i, "running")
    if text.strip() == "ask":
        return ask(i, kind="permission", title="git push origin main", detail="ส่งขึ้น GitHub")
    if text.strip() == "question":
        return ask(i, kind="question", title="ใช้ฐานข้อมูลตัวไหน", options=["Postgres", "SQLite"], allow_other=True)
    say(i, "tool", "อ่าน README.md", status="completed")
    full = f"ได้รับแล้ว: **{text}**\n\n" + "นี่คือคำตอบที่ค่อยๆ มาทีละคำจากเซิร์ฟเวอร์จำลอง " * 6
    for n in range(10, len(full) + 10, 10):
        if S[i]["status"] != "running":
            return
        push("live", {"session": i, "agent": S[i]["agent"], "text": full[:n]})
        time.sleep(0.08)
    say(i, "agent", full, agent=S[i]["agent"])
    status(i, "idle", full[:60])


class H(BaseHTTPRequestHandler):
    protocol_version = "HTTP/1.1"

    def out(self, v, code=200):
        b = json.dumps(v, ensure_ascii=False).encode()
        self.send_response(code)
        self.send_header("Content-Type", "application/json")
        self.send_header("Content-Length", str(len(b)))
        self.end_headers()
        self.wfile.write(b)

    def body(self):
        n = int(self.headers.get("Content-Length") or 0)
        return json.loads(self.rfile.read(n) or b"{}")

    def gone(self):
        self.out({"error": "ยังไม่ได้เชื่อมกับเครื่องนี้"}, 401)

    def ok(self):
        return self.headers.get("Authorization") == f"Bearer {TOKEN}"

    def do_GET(self):
        u = urlparse(self.path)
        q, p = parse_qs(u.query), [unquote(x) for x in u.path.strip("/").split("/")]
        if u.path in ("/health", "/ping"):
            return self.out({"status": "ok", "version": "mock"})
        if not self.ok():
            return self.gone()
        if p[:3] != ["api", "mobile", "v1"]:
            return self.out({"error": "ไม่มีที่อยู่นี้"}, 404)
        p = p[3:]
        if p == ["events"]:
            return self.stream()
        if p == ["sessions"]:
            return self.out({"machine": "Mac จำลอง", "sessions": sorted(S.values(), key=lambda s: -s["updated_at"])})
        if len(p) < 2 or p[0] != "sessions" or p[1] not in S:
            return self.out({"error": "ไม่พบ session"}, 404)
        i, rest = p[1], p[2:]
        if rest == ["changes"]:
            return self.out({"files": FILES if i == "shop-1" else []})
        if rest == ["changes", "file"]:
            return self.out({"path": q.get("path", [""])[0], "diff": DIFF})
        before, limit = int(q.get("before", ["999999999"])[0]), int(q.get("limit", ["60"])[0])
        old = [m for m in M[i] if m["seq"] < before]
        self.out({"session": S[i], "messages": old[-limit:], "more": len(old) > limit, "ask": ASK[i]})

    def do_POST(self):
        p, b = [unquote(x) for x in urlparse(self.path).path.strip("/").split("/")], self.body()
        if p == ["api", "pairing", "hello"]:
            KNOCK.update(id="k%d" % now(), promise=b.get("promise"), waits=0)
            return self.out({"id": KNOCK["id"], "nonce": "2" * 64})
        if p[:2] == ["api", "pairing"] and p[2] in ("open", "wait", "cancel"):
            if b.get("id") != KNOCK.get("id"):
                return self.out({"error": "คำขอจับคู่หมดเวลาแล้ว ลองใหม่อีกครั้ง"}, 410)
            if p[2] == "open" and hashlib.sha256(b["number"].encode()).hexdigest() != KNOCK["promise"]:
                return self.out({"error": "คำขอจับคู่ไม่ถูกต้อง"}, 400)
            if p[2] == "cancel":
                KNOCK.clear()
            if p[2] != "wait":
                return self.out({"ok": True})
            # Someone at the Mac takes a moment, then allows it.
            KNOCK["waits"] += 1
            if KNOCK["waits"] < 2:
                return self.out({"status": "waiting"})
            return self.out({"status": "allowed", "device_id": "d1", "device_name": "", "auth_token": TOKEN,
                             "paired_at": now(), "last_seen_at": now(), "endpoint": None})
        if p == ["api", "pairing", "complete"]:
            if b.get("pairing_token") != PAIR:
                return self.out({"error": "รหัสเชื่อมไม่ถูกต้องหรือหมดอายุ"}, 400)
            return self.out({"device_id": "d1", "device_name": b.get("device_name", ""), "auth_token": TOKEN,
                             "paired_at": now(), "last_seen_at": now()})
        if not self.ok():
            return self.gone()
        p = p[3:]
        if len(p) == 3 and p[0] == "sessions" and p[1] in S:
            i = p[1]
            if p[2] == "stop":
                ASK[i] = None
                push("ask", {"session": i, "ask": None})
                say(i, "note", "หยุดแล้ว")
                status(i, "idle", "หยุดแล้ว")
                return self.out({"ok": True, "text": ""})
            if p[2] == "messages":
                with lock:
                    fresh = b["client_id"] not in seen
                    seen.add(b["client_id"])
                if fresh:
                    say(i, "user", b["text"])
                    threading.Thread(target=turn, args=(i, b["text"]), daemon=True).start()
                return self.out({"accepted": True, "queued": False})
        if len(p) == 2 and p[0] == "asks":
            for i, a in ASK.items():
                if a and a["id"] == p[1]:
                    ASK[i] = None
                    push("ask", {"session": i, "ask": None})
                    threading.Thread(target=turn, args=(i, f"คำตอบ {b['answer']}"), daemon=True).start()
                    return self.out({"ok": True})
            return self.out({"error": "ตอบไปแล้ว"}, 409)
        self.out({"error": "ไม่มีที่อยู่นี้"}, 404)

    def stream(self):
        self.send_response(200)
        self.send_header("Content-Type", "text/event-stream")
        self.send_header("Connection", "close")
        self.end_headers()
        self.close_connection = True
        q = queue.Queue()
        with lock:
            streams.append(q)
        try:
            while True:
                try:
                    e, d = q.get(timeout=10)
                    self.wfile.write(f"event: {e}\ndata: {json.dumps(d, ensure_ascii=False)}\n\n".encode())
                except queue.Empty:
                    self.wfile.write(b": keepalive\n\n")
                self.wfile.flush()
        except OSError:
            pass
        finally:
            with lock:
                streams.remove(q)

    def log_message(self, *a):
        pass


if __name__ == "__main__":
    print(f"chorus://pair?token={PAIR}&endpoint=http://127.0.0.1:{PORT}", flush=True)
    ThreadingHTTPServer(("0.0.0.0" if "--lan" in sys.argv else "127.0.0.1", PORT), H).serve_forever()
