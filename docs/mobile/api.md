# Chorus mobile: what it is, and the API both apps speak

The phone is a **window onto the Mac**, not a second Chorus. Agents, files,
memory and secrets stay on the Mac. The phone shows sessions, sends messages,
answers what agents ask, and stops a turn. No agent logic, no ledger copy, no
provider login on the phone (CLAUDE.md 2.2 and 2.3).

Two native apps: `apps/ios` (SwiftUI, iOS 17+) and `apps/android` (Kotlin,
Jetpack Compose, minSdk 28). Same screens, same names, each looking native.
No third-party dependency beyond what is listed per app below.

## Screens

1. **Pair** (first run): "เชื่อมกับ Mac". Macs on this network by name; tap one, compare
   six digits, allow it on the Mac. Otherwise scan the QR shown on the Mac, or paste
   the `chorus://pair?...` link. Errors: expired, wrong code, Mac not reachable.
2. **Sessions**: grouped by project; each row has title, agent, status
   (`running`, `waiting`, `idle`) and time. `waiting` rows come first, with a badge.
   Pull to refresh, search, empty state, "ติดต่อ Mac ไม่ได้" banner with retry.
3. **Thread**: messages (person right, agent left with agent name), tool steps
   folded in one row ("ทำ 6 ขั้นตอน"), live text while the agent answers, code
   blocks in monospace that scroll sideways. A composer at the bottom: text,
   send, and stop while running. Stays at the newest message unless scrolled up.
4. **Ask card**, above the composer, when the session waits for the person:
   `permission` (allow once, allow for session, deny), `question` (option buttons
   plus free text if `allow_other`). A `secret` ask says "ใส่ค่าที่ Mac" and has
   no input: a secret is never typed on the phone.
5. **Changes**: changed files with +/− counts; a file opens its diff, coloured.
6. **Settings**: Mac name, connection state, unpair.

Thai text, light and dark, Dynamic Type / font scale, VoiceOver / TalkBack
labels on every control, minimum target 44 pt / 48 dp. Colours: accent `#6C5CE7`,
otherwise the platform's own.

## Transport

HTTP/1.1 over TLS to `endpoint` from pairing, on the same Wi-Fi or cable as the
Mac: `https://<address>:47833#pin=<hex>&host=<name>.local`. What follows `#`
stays on the phone. `pin` is the SHA-256 of the Mac's own certificate (DER):
accept that one, whatever name or address it answers at, and no other. `host` is
for when the address changes; try both. Refuse `https` without a `pin`, and
`http` except on loopback, where the mock is. Every call except pairing and
`health` sends `Authorization: Bearer <auth_token>`. No `Origin` header. The token
lives in the Keychain / Android Keystore-encrypted storage; never log it.
A `401` means unpaired: forget the token and show Pair.
Errors are `{"error": "<sentence for a person>"}` with a 4xx/5xx status.
Unknown JSON fields must be ignored; unknown `kind`/`status` shown as plain text.

## Calls

QR: `chorus://pair?token=<pairing_token>&endpoint=<url, percent-encoded>`

`GET /health` → `{"status":"ok","version":"0.2.0"}`

`POST /api/pairing/complete` `{"pairing_token","device_name"}` →
`{"device_id","device_name","auth_token","paired_at","last_seen_at"}`

Without a QR, the phone finds the Mac as Bonjour service `_chorus._tcp` (the
instance name is the Mac's name) and connects with TLS, accepting any certificate
on the first call and only that one afterwards. `pin` is its SHA-256. Then:

1. `number` = 32 random bytes as lowercase hex.
   `POST /api/pairing/hello` `{"promise": sha256(number), "device_name"}` → `{"id","nonce"}`
2. `POST /api/pairing/open` `{"id","number"}` → `{"ok":true}`. The Mac asks the person.
3. Both show six digits: the first 8 hex digits of
   `sha256("chorus-pair-1|" + pin + "|" + number + "|" + nonce)` as a number, mod
   1,000,000, padded with zeros. Hashes are of the ASCII text, in lowercase hex.
   Check: pin `a`×64, number `1`×64, nonce `2`×64 gives `541291`.
4. `POST /api/pairing/wait` `{"id"}` every second → `{"status":"waiting"}`, then
   `{"status":"allowed","endpoint", ...as from complete...}`. `endpoint` may be null,
   and is used only if its `pin` is the one seen. Keep the token only once the
   person also said on the phone that the digits match.
5. `POST /api/pairing/cancel` `{"id"}` when the phone gives up.

`400` bad request, `403` the person said no, `409` another phone is asking, `410`
over (2 minutes, or 15 s without `wait`), `429` right after a no. The order matters:
`crates/chorus-daemon/src/knock.rs` says why.

`GET /api/mobile/v1/sessions` →
```json
{"machine":"Perth's Mac","sessions":[
 {"id":"a1f3-12","project":"shop","title":"แก้หน้าตะกร้า","agent":"codex","model":"gpt-5.6",
  "status":"waiting","updated_at":1798600000000,"preview":"ขอรัน npm test"}]}
```
`id` is an opaque string. Times are ms since 1970.

`GET /api/mobile/v1/sessions/{id}?before=<seq>&limit=60` →
```json
{"session":{...as above...},
 "messages":[
  {"seq":10,"kind":"user","text":"...","at":1798600000000},
  {"seq":11,"kind":"tool","text":"รัน npm test","status":"completed","at":...},
  {"seq":12,"kind":"agent","agent":"codex","text":"markdown","at":...},
  {"seq":13,"kind":"note","text":"claude → codex (โควตาหมด)","at":...}],
 "more":true,
 "ask":null}
```
Oldest first. `ask` is `null` or:
```json
{"id":"q7","kind":"permission","agent":"codex","title":"npm test","detail":"...",
 "options":[],"allow_other":false}
```
`kind` is `permission`, `question` or `secret`. Anything else (`variants`, for
one) is answered on the Mac: show the title and say so.

`POST /api/mobile/v1/sessions/{id}/messages` `{"text","client_id"}` →
`{"accepted":true,"queued":false}`. `client_id` is a UUID: the same one sent
twice is one message, so a retry is safe. `queued` means the agent is busy and
gets it after this turn; it is not in the thread until then, so say so.

`POST /api/mobile/v1/sessions/{id}/stop` → `{"ok":true,"text":""}`. `text` holds
messages sent from a phone that were still queued: they were not sent, so put
them back in the message field.

`POST /api/mobile/v1/asks/{ask_id}` `{"answer":"once"|"session"|"deny"}` for a
permission, `{"answer":"<text>"}` for a question → `{"ok":true}`. `409` when it
was already answered (on the Mac, say): drop the card, no error shown.

`GET /api/mobile/v1/sessions/{id}/changes` →
`{"files":[{"path":"src/cart.ts","added":12,"removed":3,"status":"modified"}]}`

`GET /api/mobile/v1/sessions/{id}/changes/file?path=src%2Fcart.ts` →
`{"path":"...","diff":"<unified diff>"}`

`GET /api/mobile/v1/events` (SSE, `Accept: text/event-stream`), one stream for
all sessions. Comment lines are keep-alives every 10 s; no byte for 25 s means
reconnect (1, 2, 4 … 30 s). After a reconnect, refetch what is on screen: the
stream does not replay.
```
event: session   data: {<session as in the list>}
event: message   data: {"session":"a1f3-12","message":{<as above>}}
event: live      data: {"session":"a1f3-12","agent":"codex","text":"<whole reply so far>"}
event: ask       data: {"session":"a1f3-12","ask":{...}|null}
```
`live` replaces the earlier `live` text of that session and ends when the
`message` with that reply arrives.

## Not in v1

Push notifications when the app is closed (needs an Apple/Google push account
and a relay), attachments, new sessions, starting the Mac app from the phone.
