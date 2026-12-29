//! macOS side of [`crate::app_control`]: the Accessibility API and
//! `screencapture -l`, declared by hand like `computer::mac` (no new
//! dependency). Every `Cf` owns one reference and releases it on drop.

use crate::app_control::{App, Apps, Elem, Handle, Rect, View};
use crate::computer::{mac::capture, permissions, Geometry, Scroll};
use std::collections::HashSet;
use std::ffi::{c_char, c_void, CStr};
use std::process::Command;
use std::sync::Arc;
use std::time::{Duration, Instant};

type Ref = *mut c_void;

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct Pair {
    a: f64,
    b: f64,
}

#[repr(C)]
#[derive(Clone, Copy, Default)]
struct CgRect {
    origin: Pair,
    size: Pair,
}

#[link(name = "ApplicationServices", kind = "framework")]
extern "C" {
    fn AXUIElementCreateApplication(pid: i32) -> Ref;
    fn AXUIElementGetTypeID() -> usize;
    fn AXUIElementGetPid(e: Ref, out: *mut i32) -> i32;
    fn AXUIElementCopyAttributeValue(e: Ref, name: Ref, out: *mut Ref) -> i32;
    fn AXUIElementSetAttributeValue(e: Ref, name: Ref, value: Ref) -> i32;
    fn AXUIElementIsAttributeSettable(e: Ref, name: Ref, out: *mut u8) -> i32;
    fn AXUIElementCopyActionNames(e: Ref, out: *mut Ref) -> i32;
    fn AXUIElementPerformAction(e: Ref, name: Ref) -> i32;
    fn AXUIElementCopyElementAtPosition(app: Ref, x: f32, y: f32, out: *mut Ref) -> i32;
    fn AXUIElementSetMessagingTimeout(e: Ref, seconds: f32) -> i32;
    fn AXValueGetTypeID() -> usize;
    fn AXValueGetValue(v: Ref, kind: u32, out: *mut c_void) -> u8;
}
#[link(name = "CoreGraphics", kind = "framework")]
extern "C" {
    fn CGWindowListCopyWindowInfo(options: u32, relative: u32) -> Ref;
    fn CGRectMakeWithDictionaryRepresentation(d: Ref, out: *mut CgRect) -> u8;
    fn CGEventCreateKeyboardEvent(source: Ref, key: u16, down: bool) -> Ref;
    fn CGEventSetFlags(event: Ref, flags: u64);
    fn CGEventPostToPid(pid: i32, event: Ref);
}
#[link(name = "CoreFoundation", kind = "framework")]
extern "C" {
    static kCFBooleanTrue: Ref;
    fn CFRetain(cf: Ref) -> Ref;
    fn CFRelease(cf: Ref);
    fn CFEqual(a: Ref, b: Ref) -> u8;
    fn CFGetTypeID(cf: Ref) -> usize;
    fn CFStringGetTypeID() -> usize;
    fn CFStringCreateWithBytes(a: Ref, bytes: *const u8, len: isize, enc: u32, ext: u8) -> Ref;
    fn CFStringGetLength(s: Ref) -> isize;
    fn CFStringGetMaximumSizeForEncoding(len: isize, enc: u32) -> isize;
    fn CFStringGetCString(s: Ref, buf: *mut c_char, cap: isize, enc: u32) -> u8;
    fn CFArrayGetTypeID() -> usize;
    fn CFArrayGetCount(a: Ref) -> isize;
    fn CFArrayGetValueAtIndex(a: Ref, i: isize) -> Ref;
    fn CFDictionaryGetValue(d: Ref, key: Ref) -> Ref;
    fn CFNumberGetTypeID() -> usize;
    fn CFNumberGetValue(n: Ref, kind: isize, out: *mut c_void) -> u8;
    fn CFNumberCreate(a: Ref, kind: isize, value: *const c_void) -> Ref;
    fn CFBooleanGetTypeID() -> usize;
    fn CFBooleanGetValue(b: Ref) -> u8;
    fn CFURLCreateFromFileSystemRepresentation(a: Ref, p: *const u8, len: isize, dir: u8) -> Ref;
    fn CFBundleCreate(a: Ref, url: Ref) -> Ref;
    fn CFBundleGetIdentifier(b: Ref) -> Ref;
}
extern "C" {
    fn proc_pidpath(pid: i32, buf: *mut c_void, size: u32) -> i32;
}

const UTF8: u32 = 0x0800_0100;
const F64: isize = 13;
/// The app is in a menu or dialog it opened because of us: it did hear.
const CANNOT_COMPLETE: i32 = -25204;

struct Cf(Ref);
// SAFETY: CF reference counting is thread-safe, and AX elements are only
// tokens sent to the other process; calls are serialised by `computer::desk`.
unsafe impl Send for Cf {}
unsafe impl Sync for Cf {}

impl Drop for Cf {
    fn drop(&mut self) {
        unsafe { CFRelease(self.0) }
    }
}

impl Cf {
    fn own(r: Ref) -> Option<Cf> {
        // `then`, not `then_some`: that would build a null `Cf` and release it.
        (!r.is_null()).then(|| Cf(r))
    }
    fn borrow(r: Ref) -> Option<Cf> {
        (!r.is_null()).then(|| unsafe { Cf(CFRetain(r)) })
    }
    fn is(&self, id: usize) -> bool {
        unsafe { CFGetTypeID(self.0) == id }
    }
    fn string(&self) -> Option<String> {
        unsafe {
            if !self.is(CFStringGetTypeID()) {
                return None;
            }
            let cap = CFStringGetMaximumSizeForEncoding(CFStringGetLength(self.0), UTF8) + 1;
            let mut buf = vec![0u8; cap as usize];
            if CFStringGetCString(self.0, buf.as_mut_ptr() as *mut c_char, cap, UTF8) == 0 {
                return None;
            }
            Some(CStr::from_ptr(buf.as_ptr() as *const c_char).to_string_lossy().into_owned())
        }
    }
    fn number(&self) -> Option<f64> {
        let mut v = 0f64;
        unsafe {
            (self.is(CFNumberGetTypeID()) && CFNumberGetValue(self.0, F64, &mut v as *mut f64 as *mut c_void) != 0)
                .then_some(v)
        }
    }
    fn bool(&self) -> Option<bool> {
        unsafe { self.is(CFBooleanGetTypeID()).then(|| CFBooleanGetValue(self.0) != 0) }
    }
    fn items(&self) -> Vec<Cf> {
        unsafe {
            if !self.is(CFArrayGetTypeID()) {
                return Vec::new();
            }
            (0..CFArrayGetCount(self.0)).filter_map(|i| Cf::borrow(CFArrayGetValueAtIndex(self.0, i))).collect()
        }
    }
    fn same(&self, other: &Cf) -> bool {
        unsafe { CFEqual(self.0, other.0) != 0 }
    }
}

fn cfstr(s: &str) -> Cf {
    // A Rust string is valid UTF-8, so this only fails out of memory.
    Cf(unsafe { CFStringCreateWithBytes(std::ptr::null_mut(), s.as_ptr(), s.len() as isize, UTF8, 0) })
}

fn dict(d: &Cf, key: &str) -> Option<Cf> {
    Cf::borrow(unsafe { CFDictionaryGetValue(d.0, cfstr(key).0) })
}

// ---- accessibility elements ---------------------------------------------------

fn get(e: &Cf, attr: &str) -> Option<Cf> {
    let mut out: Ref = std::ptr::null_mut();
    let rc = unsafe { AXUIElementCopyAttributeValue(e.0, cfstr(attr).0, &mut out) };
    let v = Cf::own(out);
    if rc == 0 {
        v
    } else {
        None
    }
}

fn get_str(e: &Cf, attr: &str) -> String {
    get(e, attr).and_then(|v| v.string()).unwrap_or_default()
}

fn get_elem(e: &Cf, attr: &str) -> Option<Cf> {
    get(e, attr).filter(|v| v.is(unsafe { AXUIElementGetTypeID() }))
}

fn pair(e: &Cf, attr: &str, kind: u32) -> Option<Pair> {
    let v = get(e, attr)?;
    let mut p = Pair::default();
    unsafe {
        (v.is(AXValueGetTypeID()) && AXValueGetValue(v.0, kind, &mut p as *mut Pair as *mut c_void) != 0).then_some(p)
    }
}

fn rect(e: &Cf) -> Option<Rect> {
    let (p, s) = (pair(e, "AXPosition", 1)?, pair(e, "AXSize", 2)?);
    Some((p.a, p.b, s.a, s.b))
}

fn settable(e: &Cf, attr: &str) -> bool {
    let mut b = 0u8;
    unsafe { AXUIElementIsAttributeSettable(e.0, cfstr(attr).0, &mut b) == 0 && b != 0 }
}

fn actions(e: &Cf) -> Vec<String> {
    let mut out: Ref = std::ptr::null_mut();
    let rc = unsafe { AXUIElementCopyActionNames(e.0, &mut out) };
    match Cf::own(out) {
        Some(a) if rc == 0 => a.items().iter().filter_map(Cf::string).collect(),
        _ => Vec::new(),
    }
}

fn check(rc: i32, what: &str) -> Result<(), String> {
    match rc {
        0 | CANNOT_COMPLETE => Ok(()),
        -25202 => Err("that element is gone: look again".into()),
        -25211 => Err("macOS has not allowed Chorus to use Accessibility".into()),
        rc => Err(format!("the app refused to {what} (accessibility error {rc}); try another element, or `computer`")),
    }
}

fn act(e: &Cf, action: &str) -> Result<(), String> {
    check(unsafe { AXUIElementPerformAction(e.0, cfstr(action).0) }, "do that")
}

fn set(e: &Cf, attr: &str, v: &Cf) -> Result<(), String> {
    check(unsafe { AXUIElementSetAttributeValue(e.0, cfstr(attr).0, v.0) }, "change that")
}

fn yes() -> Cf {
    Cf(unsafe { CFRetain(kCFBooleanTrue) })
}

fn is_secure(e: &Cf) -> bool {
    get_str(e, "AXSubrole") == "AXSecureTextField"
}

fn press_element(e: &Cf) -> Result<(), String> {
    let acts = actions(e);
    if acts.iter().any(|a| a == "AXPress") {
        return act(e, "AXPress");
    }
    // Rows are selected, fields take the cursor.
    for attr in ["AXSelected", "AXFocused"] {
        if settable(e, attr) {
            return set(e, attr, &yes());
        }
    }
    Err("this element cannot be pressed; try the one around or inside it, or `computer`".into())
}

fn app_element(pid: i32) -> Result<Cf, String> {
    let app = Cf::own(unsafe { AXUIElementCreateApplication(pid) }).ok_or("no such app")?;
    unsafe { AXUIElementSetMessagingTimeout(app.0, 3.0) };
    Ok(app)
}

const MAX_ELEMS: usize = 300;
const MAX_VISITED: usize = 6000;
const WALK: Duration = Duration::from_secs(8);

struct Walk {
    out: Vec<Elem>,
    visited: usize,
    started: Instant,
    frame: Rect,
    /// Saw a web page with something in it.
    page: bool,
}

fn readable(role: &str) -> String {
    let mut s = String::new();
    for c in role.trim_start_matches("AX").chars() {
        if c.is_uppercase() && !s.is_empty() {
            s.push(' ');
        }
        s.extend(c.to_lowercase());
    }
    s
}

impl Walk {
    fn full(&self) -> bool {
        self.out.len() >= MAX_ELEMS || self.visited >= MAX_VISITED || self.started.elapsed() > WALK
    }

    fn visit(&mut self, e: Cf, depth: usize, inside: &str) {
        if depth > 60 || self.full() {
            return;
        }
        self.visited += 1;
        let role = get_str(&e, "AXRole");
        let r = rect(&e);
        let in_menu = matches!(role.as_str(), "AXMenu" | "AXMenuItem");
        if let (Some(r), false) = (r, in_menu) {
            // Scrolled away or on a hidden tab. Sizes of zero still have
            // children worth seeing (web groups).
            let f = self.frame;
            let away = r.0 + r.2 <= f.0 || r.1 + r.3 <= f.1 || r.0 >= f.0 + f.2 || r.1 >= f.1 + f.3;
            if away && r.2 > 0.0 && r.3 > 0.0 {
                return;
            }
        }
        let secure = is_secure(&e);
        let mut label = String::new();
        for a in ["AXTitle", "AXDescription", "AXPlaceholderValue", "AXHelp"] {
            label = get_str(&e, a);
            if !label.trim().is_empty() {
                break;
            }
        }
        if label.trim().is_empty() {
            label = get_elem(&e, "AXTitleUIElement").map(|t| get_str(&t, "AXValue")).unwrap_or_default();
        }
        if label.trim().is_empty() && role == "AXButton" {
            // Close, minimise, zoom: "close button" beats a nameless one.
            label = get_str(&e, "AXRoleDescription");
        }
        let value = if secure {
            String::new()
        } else {
            get(&e, "AXValue")
                .and_then(|v| v.string().or_else(|| v.number().map(|n| n.to_string())).or_else(|| v.bool().map(|b| b.to_string())))
                .unwrap_or_default()
        };
        let control = matches!(
            role.as_str(),
            "AXButton" | "AXCheckBox" | "AXRadioButton" | "AXPopUpButton" | "AXMenuButton" | "AXComboBox" | "AXTextField"
                | "AXTextArea" | "AXLink" | "AXSlider" | "AXIncrementor" | "AXDisclosureTriangle" | "AXMenuItem"
                | "AXTab" | "AXColorWell" | "AXDateField" | "AXTimeField"
        );
        let holder = matches!(role.as_str(), "AXRow" | "AXCell" | "AXScrollArea" | "AXOutline" | "AXTable" | "AXList");
        let words = matches!(role.as_str(), "AXStaticText" | "AXHeading") && !(value.trim().is_empty() && label.trim().is_empty());
        // A button's own caption says nothing new.
        let echo = words && matches!(inside, "AXButton" | "AXLink" | "AXMenuItem");
        let pressable = !control
            && !holder
            && !words
            && matches!(role.as_str(), "AXGroup" | "AXImage")
            && !label.trim().is_empty()
            && actions(&e).iter().any(|a| a == "AXPress");
        let kids = get(&e, "AXChildren").map(|c| c.items()).unwrap_or_default();
        self.page |= role == "AXWebArea" && !kids.is_empty();
        if (control || holder || words || pressable) && !echo && self.out.len() < MAX_ELEMS {
            self.out.push(Elem {
                role: readable(&role),
                label,
                value,
                rect: r.unwrap_or_default(),
                secure,
                enabled: get(&e, "AXEnabled").and_then(|v| v.bool()).unwrap_or(true),
                handle: Arc::new(e),
            });
        }
        for k in kids {
            if self.full() {
                break;
            }
            self.visit(k, depth + 1, &role);
        }
    }
}

fn walk(win: &Cf, frame: Rect) -> Walk {
    let mut w = Walk { out: Vec::new(), visited: 0, started: Instant::now(), frame, page: false };
    if let Some(e) = Cf::borrow(win.0) {
        w.visit(e, 0, "");
    }
    w
}

/// The window server's number for a window of `pid` at `r`: accessibility has
/// no public way to say it, but position and size identify it.
fn window_id(pid: i32, r: Rect) -> Option<i64> {
    let all = Cf::own(unsafe { CGWindowListCopyWindowInfo(0, 0) })?;
    all.items().iter().find_map(|w| {
        let n = |k: &str| dict(w, k).and_then(|v| v.number());
        if n("kCGWindowOwnerPID")? as i32 != pid || n("kCGWindowLayer")? != 0.0 {
            return None;
        }
        let b = dict(w, "kCGWindowBounds")?;
        let mut c = CgRect::default();
        if unsafe { CGRectMakeWithDictionaryRepresentation(b.0, &mut c) } == 0 {
            return None;
        }
        let near = |a: f64, b: f64| (a - b).abs() < 2.0;
        (near(c.origin.a, r.0) && near(c.origin.b, r.1) && near(c.size.a, r.2) && near(c.size.b, r.3))
            .then(|| n("kCGWindowNumber").map(|v| v as i64))
            .flatten()
    })
}

/// `/Applications/X.app/Contents/…` → (X, its bundle id).
fn app_of(pid: i32) -> Option<(String, String)> {
    let mut buf = [0u8; 4096];
    let n = unsafe { proc_pidpath(pid, buf.as_mut_ptr() as *mut c_void, buf.len() as u32) };
    let path = std::str::from_utf8(buf.get(..usize::try_from(n).ok()?)?).ok()?;
    let app = &path[..path.find(".app/")? + 4];
    let name = std::path::Path::new(app).file_stem()?.to_string_lossy().into_owned();
    unsafe {
        let url = Cf::own(CFURLCreateFromFileSystemRepresentation(std::ptr::null_mut(), app.as_ptr(), app.len() as isize, 1))?;
        let bundle = Cf::own(CFBundleCreate(std::ptr::null_mut(), url.0))?;
        let id = Cf::borrow(CFBundleGetIdentifier(bundle.0))?.string()?;
        Some((name, id))
    }
}

fn is_chromium(bundle: &str) -> bool {
    let id = bundle.to_lowercase();
    ["com.google.chrome", "org.chromium", "com.microsoft.edgemac", "com.brave.browser", "com.vivaldi", "company.thebrowser", "com.operasoftware"]
        .iter()
        .any(|p| id.starts_with(p))
}

fn cf(h: &Handle) -> Result<&Cf, String> {
    h.downcast_ref::<Cf>().ok_or_else(|| "that element is gone: look again".into())
}

pub struct Mac;

impl Apps for Mac {
    fn list(&self) -> Result<Vec<App>, String> {
        let all = Cf::own(unsafe { CGWindowListCopyWindowInfo(0, 0) }).ok_or("cannot list windows")?;
        let mut seen = HashSet::new();
        let mut out = Vec::new();
        for w in all.items() {
            let n = |k: &str| dict(&w, k).and_then(|v| v.number());
            let Some(pid) = n("kCGWindowOwnerPID").map(|p| p as i32) else { continue };
            if n("kCGWindowLayer") != Some(0.0) || !seen.insert(pid) {
                continue;
            }
            if let Some((name, bundle)) = app_of(pid) {
                // Only apps with a window accessibility can reach.
                out.push(App { name, bundle, pid });
            }
        }
        // Background helpers own invisible windows too; a real app answers
        // with a menu bar.
        out.retain(|a| app_element(a.pid).is_ok_and(|e| get(&e, "AXMenuBar").is_some() || get(&e, "AXWindows").is_some_and(|w| !w.items().is_empty())));
        out.sort_by_key(|a| a.name.to_lowercase());
        Ok(out)
    }

    fn look(&self, pid: i32, window: Option<&str>) -> Result<View, String> {
        let app = app_element(pid)?;
        // Electron and Chrome build a page's tree only when asked, each by its
        // own switch. The second one also slows window animations in ordinary
        // apps, so only browsers get it.
        let _ = unsafe { AXUIElementSetAttributeValue(app.0, cfstr("AXManualAccessibility").0, kCFBooleanTrue) };
        let web = app_of(pid).is_some_and(|(_, id)| is_chromium(&id));
        if web && get(&app, "AXEnhancedUserInterface").and_then(|v| v.bool()) != Some(true) {
            let _ = unsafe { AXUIElementSetAttributeValue(app.0, cfstr("AXEnhancedUserInterface").0, kCFBooleanTrue) };
        }
        let windows = get(&app, "AXWindows").map(|w| w.items()).unwrap_or_default();
        let title = |w: &Cf| get_str(w, "AXTitle");
        let win = match window.map(|w| w.to_lowercase()) {
            Some(want) => windows.iter().find(|w| title(w).to_lowercase().contains(&want)).ok_or_else(|| {
                format!("no window titled like {want:?}; there are: {}", windows.iter().map(title).collect::<Vec<_>>().join(" | "))
            })?,
            None => {
                let main = get_elem(&app, "AXFocusedWindow").or_else(|| get_elem(&app, "AXMainWindow"));
                main.and_then(|m| windows.iter().find(|w| w.same(&m)))
                    .or(windows.first())
                    .ok_or("this app has no window here (closed, or on another Space): use menu to open one, or ask the person")?
            }
        };
        if get(win, "AXMinimized").and_then(|v| v.bool()) == Some(true) {
            return Err("the window is minimized: ask the person to open it".into());
        }
        let frame = rect(win).ok_or("the window has no size")?;
        let mut w = walk(win, frame);
        // A web page's tree appears a moment after it is first asked for.
        let waits = if web { 8 } else { 1 };
        for _ in 0..waits {
            if w.page || (!web && w.out.len() >= 12) {
                break;
            }
            std::thread::sleep(Duration::from_millis(500));
            w = walk(win, frame);
        }
        let g = Geometry::for_points(frame.2, frame.3);
        let image = if !permissions().screen_recording {
            Err("Chorus needs Screen Recording permission".to_string())
        } else {
            window_id(pid, frame)
                .ok_or_else(|| "window not found".to_string())
                .and_then(|id| capture(&["-o", &format!("-l{id}")], &g))
        };
        Ok(View {
            title: title(win),
            others: windows.iter().filter(|o| !o.same(win)).map(title).filter(|t| !t.is_empty()).collect(),
            frame,
            elems: w.out,
            image,
            shot: (g.shot_w, g.shot_h),
        })
    }

    fn press(&self, e: &Handle) -> Result<(), String> {
        press_element(cf(e)?)
    }

    fn press_at(&self, pid: i32, at: (f64, f64)) -> Result<(), String> {
        let app = app_element(pid)?;
        let mut out: Ref = std::ptr::null_mut();
        let rc = unsafe { AXUIElementCopyElementAtPosition(app.0, at.0 as f32, at.1 as f32, &mut out) };
        let mut e = Cf::own(out).filter(|_| rc == 0).ok_or("nothing there: use an element number, or `computer`")?;
        // The deepest element is often a caption; what reacts is around it.
        for _ in 0..6 {
            if actions(&e).iter().any(|a| a == "AXPress") || matches!(get_str(&e, "AXRole").as_str(), "AXTextField" | "AXTextArea" | "AXRow") {
                return press_element(&e);
            }
            match get_elem(&e, "AXParent") {
                Some(p) => e = p,
                None => break,
            }
        }
        Err("nothing there reacts to a press (a canvas or drawing area): use `computer`".into())
    }

    fn set_text(&self, e: &Handle, text: &str) -> Result<(), String> {
        let e = cf(e)?;
        if is_secure(e) {
            return Err("this is a password field: ask the person to fill it themselves".into());
        }
        if !settable(e, "AXValue") {
            return Err("this element does not take text".into());
        }
        let _ = set(e, "AXFocused", &yes());
        set(e, "AXValue", &cfstr(text))
    }

    fn insert(&self, e: &Handle, text: &str) -> Result<(), String> {
        let e = cf(e)?;
        if is_secure(e) {
            return Err("this is a password field: ask the person to fill it themselves".into());
        }
        let _ = set(e, "AXFocused", &yes());
        set(e, "AXSelectedText", &cfstr(text))
    }

    fn key(&self, pid: i32, code: u16, mods: u64) -> Result<(), String> {
        let app = app_element(pid)?;
        if get_elem(&app, "AXFocusedUIElement").is_some_and(|f| is_secure(&f)) {
            return Err("the cursor is in a password field: ask the person to fill it themselves".into());
        }
        for down in [true, false] {
            let ev = Cf::own(unsafe { CGEventCreateKeyboardEvent(std::ptr::null_mut(), code, down) }).ok_or("cannot create the key event")?;
            unsafe {
                // Always set: otherwise the event carries whatever the person
                // is holding down right now.
                CGEventSetFlags(ev.0, mods);
                CGEventPostToPid(pid, ev.0);
            }
            std::thread::sleep(Duration::from_millis(12));
        }
        Ok(())
    }

    fn menu(&self, pid: i32, path: &[String]) -> Result<(), String> {
        let app = app_element(pid)?;
        let mut at = get_elem(&app, "AXMenuBar").ok_or("this app has no menu bar")?;
        let clean = |s: &str| s.trim().trim_end_matches(['…', '.']).to_lowercase();
        for (depth, want) in path.iter().enumerate() {
            let mut items = get(&at, "AXChildren").map(|c| c.items()).unwrap_or_default();
            if depth == 0 {
                // The Apple menu, whatever it is called: shut down, log out.
                if !items.is_empty() {
                    items.remove(0);
                }
            } else {
                // A menu item holds one AXMenu, which holds the items.
                items = items.iter().flat_map(|m| get(m, "AXChildren").map(|c| c.items()).unwrap_or_default()).collect();
            }
            let names: Vec<String> = items.iter().map(|i| get_str(i, "AXTitle")).collect();
            let i = names.iter().position(|n| clean(n) == clean(want)).ok_or_else(|| {
                format!("no menu item {want:?}; there are: {}", names.iter().filter(|n| !n.is_empty()).cloned().collect::<Vec<_>>().join(" | "))
            })?;
            at = items.swap_remove(i);
        }
        // Its enabled state is not checked: an app updates that only when the
        // menu is opened, so "Select All" can read as disabled when it is not.
        act(&at, "AXPress")
    }

    fn scroll(&self, e: &Handle, dir: Scroll) -> Result<(), String> {
        let mut e = Cf::borrow(cf(e)?.0).ok_or("that element is gone: look again")?;
        for _ in 0..60 {
            let role = get_str(&e, "AXRole");
            if role == "AXWebArea" {
                // A page has no scroll bars to set; it takes the page keys.
                let code = match dir {
                    Scroll::Up => 116,
                    Scroll::Down => 121,
                    _ => return Err("web pages scroll only up and down here".into()),
                };
                let mut pid = 0;
                check(unsafe { AXUIElementGetPid(e.0, &mut pid) }, "scroll")?;
                let _ = set(&e, "AXFocused", &yes());
                return self.key(pid, code, 0);
            }
            if role == "AXScrollArea" && get_elem(&e, "AXVerticalScrollBar").or_else(|| get_elem(&e, "AXHorizontalScrollBar")).is_some() {
                break;
            }
            let Some(p) = get_elem(&e, "AXParent") else { break };
            e = p;
        }
        let (bar, back, size) = match dir {
            Scroll::Up => ("AXVerticalScrollBar", true, 3),
            Scroll::Down => ("AXVerticalScrollBar", false, 3),
            Scroll::Left => ("AXHorizontalScrollBar", true, 2),
            Scroll::Right => ("AXHorizontalScrollBar", false, 2),
        };
        let bar = get_elem(&e, bar).ok_or("nothing to scroll that way here")?;
        let now = get(&bar, "AXValue").and_then(|v| v.number()).ok_or("cannot read the scroll position")?;
        // One page: how much of the content the area shows.
        let content = get(&e, "AXContents").map(|c| c.items()).and_then(|c| c.first().and_then(rect));
        let page = match (rect(&e), content) {
            (Some(a), Some(c)) if size == 3 && c.3 > a.3 => a.3 / (c.3 - a.3),
            (Some(a), Some(c)) if size == 2 && c.2 > a.2 => a.2 / (c.2 - a.2),
            _ => 0.2,
        } * 0.85;
        let next = if back { now - page } else { now + page }.clamp(0.0, 1.0);
        let n = Cf::own(unsafe { CFNumberCreate(std::ptr::null_mut(), F64, &next as *const f64 as *const c_void) }).ok_or("cannot scroll")?;
        set(&bar, "AXValue", &n)
    }

    fn open(&self, name: &str) -> Result<(), String> {
        // -g: do not bring it to the front.
        let o = Command::new("/usr/bin/open").args(["-g", "-a", name]).output().map_err(|e| format!("open: {e}"))?;
        if !o.status.success() {
            return Err(format!("open {name:?} failed: {}", String::from_utf8_lossy(&o.stderr).trim()));
        }
        let until = Instant::now() + Duration::from_secs(8);
        while Instant::now() < until {
            if self.list()?.iter().any(|a| a.name.eq_ignore_ascii_case(name)) {
                break;
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        Ok(())
    }

    fn permitted(&self) -> Result<(), String> {
        if permissions().accessibility {
            Ok(())
        } else {
            Err("Chorus needs Accessibility permission: System Settings › Privacy & Security › Accessibility › \
                 turn on Chorus. Tell the user."
                .into())
        }
    }
}
