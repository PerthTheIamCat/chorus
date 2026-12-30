# Chorus สำหรับ iOS

เปิด `Chorus.xcodeproj` แล้วเลือก scheme `Chorus` รองรับ iOS 17 ขึ้นไป
โฟลเดอร์ `Chorus/` ซิงก์กับ Xcode อัตโนมัติ ส่วน `Tests/` ใช้บน macOS เท่านั้น
หากติดตั้งบน iPhone ให้เลือกทีมลงนามของตัวเองและตรวจ Bundle Identifier ก่อน

## ตรวจจากโฟลเดอร์ apps/ios

```sh
xcodebuild -project Chorus.xcodeproj -scheme Chorus -configuration Debug \
  -sdk iphonesimulator -destination 'generic/platform=iOS Simulator' \
  -derivedDataPath /tmp/chorus-ios-dd build
python3 Tests/run.py
```

ชุดทดสอบคอมไพล์ Swift 6 บน macOS ใช้พอร์ต 47901 เปิดและปิด
`python3 apps/mobile-mock/server.py 47901` เอง โดยอ่านลิงก์จับคู่จาก stdout
ของเซิร์ฟเวอร์จำลองโดยตรง จึงไม่ต้องคัดลอกลิงก์หรือเปิด mock ค้างไว้

เมื่อรันใน sandbox ที่ขึ้น `sandbox-exec: sandbox_apply: Operation not permitted`
พร้อมกับ `swift-plugin-server` ให้ใช้เฉพาะกับซอร์สและ compiler plugin ที่เชื่อถือได้
โดยเติม `'OTHER_SWIFT_FLAGS=$(inherited) -Xfrontend -disable-sandbox'` ก่อน `build`
แล้วรัน `python3 Tests/run.py -Xfrontend -disable-sandbox`
ตัวเลือกนี้ใช้เฉพาะคำสั่งนั้น ไม่มีการเปลี่ยนการตั้งค่า sandbox ของแอป

## ตรวจหน้าจอเมื่อมี runtime

จาก root เปิด `python3 apps/mobile-mock/server.py 47901` และวางลิงก์ใน Simulator
ส่ง `ask` เพื่อดูคำขออนุญาต ส่ง `question` เพื่อดูตัวเลือกและช่องตอบเอง
ข้อความอื่นจะได้คำตอบแบบสตรีม ลองเลื่อนขึ้นอ่านประวัติระหว่างที่ข้อความเข้ามา
และตรวจหน้าไฟล์ที่เปลี่ยนในเซสชันตะกร้า ทดสอบซ้ำในโหมดมืดและขนาดข้อความใหญ่พร้อม VoiceOver

## ใช้กับ Chorus จริง

เปิด ตั้งค่า › มือถือ ใน Chorus บน Mac แล้วเปิดสวิตช์
มือถือต้องต่อ Wi-Fi เดียวกับ Mac แล้วแตะชื่อ Mac ในแอป เลข 6 หลักต้องตรงกัน กดอนุญาตบน Mac (หาไม่เจอให้กด "สร้าง QR" แล้วสแกน) · สำหรับ Simulator กด
"คัดลอกลิงก์แทนการสแกน" แล้ววางในแอป (หรือ `xcrun simctl openurl booted "<ลิงก์>"`)
การเลิกจับคู่ในแอปลบข้อมูลใน Keychain ของเครื่องนี้ ส่วนการถอนสิทธิ์ทำที่หน้าเดียวกันบน Mac
