#![windows_subsystem = "windows"]
use std::{
    mem::zeroed,
    ptr::{null, null_mut},
    time::Duration,
};
use windows_sys::{
    core::w,
    Win32::{
        Foundation::*,
        System::{DataExchange::*, Memory::*},
        UI::{Input::KeyboardAndMouse::*, Shell::*, WindowsAndMessaging::*},
    },
};
fn wait(ms: u64) {
    // Clipboard owners must process synchronous WM_DESTROYCLIPBOARD during Ctrl+C.
    unsafe {
        let mut msg = zeroed();
        let end = std::time::Instant::now() + Duration::from_millis(ms);
        while std::time::Instant::now() < end {
            PeekMessageW(&mut msg, null_mut(), 0, 0, PM_NOREMOVE);
            let remaining = end.saturating_duration_since(std::time::Instant::now());
            MsgWaitForMultipleObjectsEx(
                0,
                null(),
                remaining.as_millis() as u32 + 1,
                QS_SENDMESSAGE,
                MWMO_INPUTAVAILABLE,
            );
        }
    }
}
struct Layouts {
    en: HKL,
    fa: HKL,
    pairs: Vec<(u16, u16)>,
}
impl Layouts {
    unsafe fn new() -> Self {
        let en = LoadKeyboardLayoutW(w!("00000409"), 0);
        let fa = LoadKeyboardLayoutW(w!("00050429"), 0);
        let mut pairs = vec![('d' as u16, 'ي' as u16), (';' as u16, 'ك' as u16)];
        let mut state = [0u8; 256];
        for shift in [0, 128] {
            state[16] = shift;
            for k in (32..=222).filter(|k| matches!(k,32|48..=57|65..=90|186..=192|219..=222)) {
                let read = |h| {
                    let mut b = [0u16; 8];
                    if ToUnicodeEx(k, 0, state.as_ptr(), b.as_mut_ptr(), 8, 4, h) == 1 {
                        b[0]
                    } else {
                        0
                    }
                };
                let (a, b) = (read(en), read(fa));
                if a != 0 && b != 0 {
                    pairs.push((a, b));
                }
            }
        }
        pairs.rotate_left(2);
        Self { en, fa, pairs }
    }
    fn flip(&self, s: &[u16]) -> (Vec<u16>, HKL) {
        let score: i64 = s
            .iter()
            .map(|c| match c {
                65..=90 | 97..=122 => 1,
                0x600..=0x6ff => -1,
                _ => 0,
            })
            .sum();
        let reverse = score < 0
            || score == 0
                && s.iter().any(|c| {
                    self.pairs.iter().any(|p| p.1 == *c) && !self.pairs.iter().any(|p| p.0 == *c)
                });
        let result = s
            .iter()
            .map(|&c| {
                let key = if !reverse && (65..=90).contains(&c) {
                    c + 32
                } else {
                    c
                };
                self.pairs
                    .iter()
                    .find_map(|&(a, b)| {
                        if reverse {
                            (b == key).then_some(a)
                        } else {
                            (a == key).then_some(b)
                        }
                    })
                    .unwrap_or(c)
            })
            .collect();
        (result, if reverse { self.en } else { self.fa })
    }
}
#[test]
fn mapping() {
    let l = unsafe { Layouts::new() };
    for (s, t) in [
        ("sghl", "سلام"),
        ("سلام", "sghl"),
        ("Sghl lk", "سلام من"),
        ("۱۲۳", "123"),
        ("123", "۱۲۳"),
        ("خوبی؟", "o,fd?"),
        ("sghl🙂", "سلام🙂"),
    ] {
        assert_eq!(
            l.flip(&s.encode_utf16().collect::<Vec<_>>()).0,
            t.encode_utf16().collect::<Vec<_>>()
        );
    }
}
// Win32 transfers ownership of a memory block only when SetClipboardData succeeds.
struct Block(u32, HGLOBAL);
impl Drop for Block {
    fn drop(&mut self) {
        if !self.1.is_null() {
            unsafe {
                GlobalFree(self.1);
            }
        }
    }
}
impl Block {
    unsafe fn new(fmt: u32, bytes: &[u8]) -> Option<Self> {
        let h = GlobalAlloc(GMEM_MOVEABLE, bytes.len());
        if h.is_null() {
            return None;
        }
        let b = Block(fmt, h);
        let p = GlobalLock(h);
        if p.is_null() {
            return None;
        }
        std::ptr::copy_nonoverlapping(bytes.as_ptr(), p.cast(), bytes.len());
        GlobalUnlock(h);
        Some(b)
    }
    unsafe fn put(mut self) -> bool {
        if SetClipboardData(self.0, self.1).is_null() {
            return false;
        }
        self.1 = null_mut();
        true
    }
}
struct Clip;
impl Drop for Clip {
    fn drop(&mut self) {
        unsafe {
            CloseClipboard();
        }
    }
}
impl Clip {
    unsafe fn open(h: HWND) -> Option<Self> {
        for _ in 0..20 {
            if OpenClipboard(h) != 0 {
                return Some(Self);
            }
            wait(5)
        }
        None
    }
    unsafe fn read<T>(&self, f: u32, cb: impl FnOnce(&[u8]) -> T) -> Option<T> {
        let h = GetClipboardData(f);
        if h.is_null() {
            return None;
        }
        let n = GlobalSize(h);
        if n == 0 || n > 128 * 1024 * 1024 {
            return None;
        }
        let p = GlobalLock(h);
        if p.is_null() {
            return None;
        }
        let value = cb(std::slice::from_raw_parts(p.cast(), n));
        GlobalUnlock(h);
        Some(value)
    }
    unsafe fn save(&self) -> Option<Vec<Block>> {
        let mut blocks = Vec::new();
        let mut f = EnumClipboardFormats(0);
        let extra = [
            w!("HTML Format"),
            w!("Rich Text Format"),
            w!("PNG"),
            w!("Preferred DropEffect"),
            w!("CanIncludeInClipboardHistory"),
            w!("CanUploadToCloudClipboard"),
            w!("ExcludeClipboardContentFromMonitorProcessing"),
        ]
        .map(|s| RegisterClipboardFormatW(s));
        let empty = f == 0;
        while f != 0 {
            if matches!(f, 13 | 15 | 8 | 17) || extra.contains(&f) {
                blocks.push(self.read(f, |data| Block::new(f, data))??);
            }
            f = EnumClipboardFormats(f);
        }
        if !empty && !blocks.iter().any(|b| matches!(b.0, 13 | 15 | 8 | 17)) {
            return None;
        }
        Some(blocks)
    }
}
unsafe fn chord(m: u8, k: u8) {
    let ext = if k == 36 { 1 } else { 0 };
    keybd_event(m, 0, 0, 0);
    keybd_event(k, 0, ext, 0);
    keybd_event(k, 0, ext | 2, 0);
    keybd_event(m, 0, 2, 0);
}
unsafe fn ready(t: HWND) -> bool {
    !t.is_null()
        && GetForegroundWindow() == t
        && [16, 17, 18, 91, 92]
            .iter()
            .all(|&i| GetAsyncKeyState(i) >= 0)
}

// Standard edit controls can replace the selection synchronously with undo support.
// This avoids racing a clipboard viewer while the destination is trying to paste.
unsafe fn edit_control(t: HWND) -> Option<HWND> {
    let mut g: GUITHREADINFO = zeroed();
    g.cbSize = std::mem::size_of_val(&g) as u32;
    if GetGUIThreadInfo(GetWindowThreadProcessId(t, null_mut()), &mut g) == 0 {
        return None;
    }
    let mut buf = [0u16; 128];
    let n = GetClassNameW(g.hwndFocus, buf.as_mut_ptr(), 128);
    let name = String::from_utf16_lossy(&buf[..n as usize]).to_ascii_lowercase();
    (name == "edit" || name.starts_with("windowsforms10.edit.") || name.starts_with("richedit"))
        .then_some(g.hwndFocus)
}
unsafe fn convert(h: HWND, l: &Layouts, trigger: i32) {
    let t = GetForegroundWindow();
    for _ in 0..100 {
        if GetAsyncKeyState(trigger) >= 0 {
            break;
        }
        wait(10)
    }
    if !ready(t) || GetAsyncKeyState(trigger) < 0 {
        return;
    }
    let edit = edit_control(t);
    if let Some(e) = edit {
        if GetWindowLongW(e, GWL_STYLE) & 0x20 != 0 {
            return;
        }
    }
    let Some(saved) = Clip::open(h).and_then(|c| c.save()) else {
        return;
    };
    let mut owned = None;
    let attempt = || -> Option<()> {
        let initial = GetClipboardSequenceNumber();
        for fallback in [false, true] {
            if !ready(t) {
                return None;
            }
            if fallback {
                chord(16, 36);
                wait(55)
            }
            if !ready(t) || GetClipboardSequenceNumber() != initial {
                return None;
            }
            chord(17, 67);
            for _ in 0..20 {
                wait(10);
                if GetClipboardSequenceNumber() != initial {
                    break;
                }
            }
            if GetClipboardSequenceNumber() != initial {
                break;
            }
        }
        if GetClipboardSequenceNumber() == initial || !ready(t) {
            return None;
        }
        let c = Clip::open(h)?;
        owned = Some(GetClipboardSequenceNumber());
        let s = c.read(13, |b| {
            b.chunks_exact(2)
                .map(|v| u16::from_le_bytes([v[0], v[1]]))
                .take_while(|&v| v != 0)
                .collect::<Vec<_>>()
        })?;
        owned = Some(GetClipboardSequenceNumber());
        drop(c);
        if s.is_empty() {
            return None;
        }
        let (mut result, dest) = l.flip(&s);
        if s == result {
            return None;
        }
        result.push(0);
        if let Some(e) = edit {
            if ready(t) && edit_control(t) == Some(e) && owned == Some(GetClipboardSequenceNumber())
            {
                if SendMessageTimeoutW(
                    e,
                    0x00c2,
                    1,
                    result.as_ptr() as isize,
                    SMTO_ABORTIFHUNG,
                    500,
                    null_mut(),
                ) != 0
                {
                    PostMessageW(t, WM_INPUTLANGCHANGEREQUEST, 0, dest as isize);
                }
            }
            return Some(());
        }
        let text = Block::new(
            13,
            std::slice::from_raw_parts(result.as_ptr().cast(), result.len() * 2),
        )?;
        let c = Clip::open(h)?;
        if !ready(t) || owned != Some(GetClipboardSequenceNumber()) || EmptyClipboard() == 0 {
            return None;
        }
        let ok = text.put();
        for name in [
            w!("CanIncludeInClipboardHistory"),
            w!("CanUploadToCloudClipboard"),
        ] {
            if let Some(b) = Block::new(RegisterClipboardFormatW(name), &[0; 4]) {
                b.put();
            }
        }
        drop(c);
        owned = Some(GetClipboardSequenceNumber());
        wait(70);
        if ok && ready(t) && owned == Some(GetClipboardSequenceNumber()) {
            chord(17, 86);
            wait(250);
            if ready(t) {
                PostMessageW(t, WM_INPUTLANGCHANGEREQUEST, 0, dest as isize);
            }
        }
        Some(())
    };
    let mut run = attempt;
    run();
    // Never overwrite a newer copy made by the user.
    if owned.is_some() {
        if let Some(_c) = Clip::open(h) {
            if owned == Some(GetClipboardSequenceNumber()) && EmptyClipboard() != 0 {
                for b in saved {
                    b.put();
                }
            }
        }
    }
}
const TRAY: u32 = WM_APP + 1;
unsafe fn tray(h: HWND, action: u32) {
    let mut n: NOTIFYICONDATAW = zeroed();
    n.cbSize = std::mem::size_of_val(&n) as u32;
    n.hWnd = h;
    n.uID = 1;
    n.uFlags = NIF_MESSAGE | NIF_ICON | NIF_TIP;
    n.uCallbackMessage = TRAY;
    n.hIcon = LoadIconW(null_mut(), IDI_APPLICATION);
    for (d, v) in n
        .szTip
        .iter_mut()
        .zip("BarGard | فارسی ↔ English | F10 / Menu".encode_utf16())
    {
        *d = v
    }
    Shell_NotifyIconW(action, &n);
}
unsafe extern "system" fn wnd(h: HWND, m: u32, a: usize, b: isize) -> isize {
    if m == TRAY && b as u32 == WM_RBUTTONUP {
        let menu = CreatePopupMenu();
        AppendMenuW(
            menu,
            MF_STRING,
            1,
            w!("برگرد | فارسی ↔ English   F10 / Menu"),
        );
        AppendMenuW(menu, MF_STRING, 2, w!("خروج"));
        let mut pt = zeroed();
        GetCursorPos(&mut pt);
        SetForegroundWindow(h);
        let id = TrackPopupMenu(
            menu,
            TPM_RETURNCMD | TPM_RIGHTBUTTON,
            pt.x,
            pt.y,
            0,
            h,
            null(),
        );
        DestroyMenu(menu);
        if id == 2 {
            PostQuitMessage(0);
        }
        if id == 1 {
            MessageBoxW(h,w!("متن را انتخاب کن و F10 / Menu بزن. بدون انتخاب، متن از ابتدای خط تا مکان‌نما تبدیل می‌شود."),w!("BarGard"),MB_RTLREADING);
        }
        return 0;
    }
    if m >= 0xc000 && m == RegisterWindowMessageW(w!("TaskbarCreated")) {
        tray(h, NIM_ADD);
    }
    if m == WM_DESTROY {
        PostQuitMessage(0);
    }
    DefWindowProcW(h, m, a, b)
}
const MENU_RELEASE: u32 = WM_APP + 2;
thread_local! {
    static TARGET: std::cell::Cell<HWND> = const {std::cell::Cell::new(null_mut())};
    static HELD: std::cell::Cell<bool> = const {std::cell::Cell::new(false)};
}
// Filter only the unmodified Apps key. Windows otherwise opens a menu on key-up.
unsafe extern "system" fn menu_key(code: i32, w: usize, l: isize) -> isize {
    if code == HC_ACTION as i32 && (*(l as *const KBDLLHOOKSTRUCT)).vkCode == VK_APPS as u32 {
        match w as u32 {
            WM_KEYDOWN | WM_SYSKEYDOWN
                if HELD.get()
                    || [16, 17, 18, 91, 92]
                        .iter()
                        .all(|&k| GetAsyncKeyState(k) >= 0) =>
            {
                HELD.set(true);
                return 1;
            }
            WM_KEYUP | WM_SYSKEYUP if HELD.replace(false) => {
                PostMessageW(TARGET.get(), MENU_RELEASE, 0, 0);
                return 1;
            }
            _ => {}
        }
    }
    CallNextHookEx(null_mut(), code, w, l)
}
fn start_menu(h: HWND) {
    let window = h as usize;
    // The callback needs its own message loop so clipboard work never delays typing.
    std::thread::spawn(move || unsafe {
        TARGET.set(window as HWND);
        let hook = SetWindowsHookExW(WH_KEYBOARD_LL, Some(menu_key), null_mut(), 0);
        if hook.is_null() {
            MessageBoxW(
                TARGET.get(),
                w!("کلید Menu در دسترس نیست. F10 همچنان فعال است."),
                w!("BarGard"),
                MB_RTLREADING,
            );
            return;
        }
        let mut msg = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            DispatchMessageW(&msg);
        }
        UnhookWindowsHookEx(hook);
    });
}
fn main() {
    unsafe {
        let mut class: WNDCLASSW = zeroed();
        class.lpszClassName = w!("BarGardRustWindow");
        class.lpfnWndProc = Some(wnd);
        if RegisterClassW(&class) == 0 {
            return;
        }
        let h = CreateWindowExW(
            0,
            class.lpszClassName,
            w!("BarGard"),
            0,
            0,
            0,
            0,
            0,
            null_mut(),
            null_mut(),
            null_mut(),
            null(),
        );
        if h.is_null() || RegisterHotKey(h, 1, MOD_NOREPEAT, VK_F10 as u32) == 0 {
            return;
        }
        start_menu(h);
        let l = Layouts::new();
        tray(h, NIM_ADD);
        let mut msg = zeroed();
        while GetMessageW(&mut msg, null_mut(), 0, 0) > 0 {
            if msg.message == MENU_RELEASE {
                convert(h, &l, VK_APPS as i32)
            } else if msg.message == WM_HOTKEY {
                convert(h, &l, VK_F10 as i32)
            } else {
                TranslateMessage(&msg);
                DispatchMessageW(&msg);
            }
        }
        tray(h, NIM_DELETE);
        UnregisterHotKey(h, 1);

        DestroyWindow(h);
    }
}
