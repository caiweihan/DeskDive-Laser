use std::cell::{Cell, OnceCell};
use std::collections::VecDeque;
use std::sync::atomic::{AtomicU8, AtomicU32, Ordering};
use std::sync::mpsc;

use crate::laser;
use tokio::sync::broadcast;
use windows_sys::Win32::{
    Foundation::{LRESULT, POINT, WAIT_FAILED, WPARAM},
    System::LibraryLoader::GetModuleHandleW,
    UI::Input::{
        GetRawInputData, KeyboardAndMouse::*, MOUSE_MOVE_ABSOLUTE, RAWINPUT, RAWINPUTDEVICE,
        RAWINPUTHEADER, RID_INPUT, RIDEV_INPUTSINK, RIDEV_REMOVE, RIM_TYPEMOUSE,
        RegisterRawInputDevices,
    },
};
use windows_sys::core::w;

use super::*;
use win32_plan::{
    absolute, is_extended_key,
    overlay_presses::{self, OverlayPress},
    symbol_keys,
};

const MARKER: usize = 0x4444_5645;

// A later mouse-down must not overwrite an earlier Stop or Cancel
// while the HUD thread is still waiting to dispatch its messages.
static OVERLAY_PRESSES: Mutex<VecDeque<OverlayPress>> = Mutex::new(VecDeque::new());

pub(crate) fn take_overlay_press(hwnd: HWND, x: i32, y: i32) -> Option<Instant> {
    let mut point = POINT { x, y };
    unsafe {
        if InSendMessageEx(null()) != ISMEX_NOSEND
            || windows_sys::Win32::Graphics::Gdi::ClientToScreen(hwnd, &mut point) == 0
        {
            return None;
        }
        overlay_presses::take(
            &mut OVERLAY_PRESSES.lock().unwrap(),
            hwnd as usize,
            GetMessageTime() as u32,
            point.x,
            point.y,
        )
    }
}

// Clicks of a multi-click carry timestamps measured from the first press. Windows
// recognises a double-click by the time between presses, and other programs' mouse
// hooks can delay each SendInput by hundreds of milliseconds; without these stamps
// a double-click can arrive as two single clicks.
static CLICK_INDEX: AtomicU8 = AtomicU8::new(0);
static CLICK_BASE: AtomicU32 = AtomicU32::new(0);
const CLICK_STEP_MS: u32 = 60;
const RELEASE_AFTER_MS: u32 = 10;

pub(super) fn click_count(index: u8) {
    if index == 1 {
        let now = unsafe { windows_sys::Win32::System::SystemInformation::GetTickCount() };
        CLICK_BASE.store(now, Ordering::SeqCst);
    }
    CLICK_INDEX.store(index, Ordering::SeqCst);
}

fn click_time(pressed: bool) -> u32 {
    match CLICK_INDEX.load(Ordering::SeqCst) {
        0 => 0,
        index => CLICK_BASE
            .load(Ordering::SeqCst)
            .wrapping_add(u32::from(index - 1) * CLICK_STEP_MS)
            .wrapping_add(if pressed { 0 } else { RELEASE_AFTER_MS }),
    }
}

pub(crate) fn is_own_input() -> bool {
    unsafe { GetMessageExtraInfo() as usize == MARKER }
}

fn send(inputs: &[INPUT]) -> Result<(), DesktopError> {
    let sent = unsafe {
        SendInput(
            inputs.len() as u32,
            inputs.as_ptr(),
            size_of::<INPUT>() as i32,
        )
    } as usize;
    if sent != inputs.len() {
        let error = io::Error::last_os_error();
        // The only batches are Unicode down/up pairs. Release a partial pair
        // here, since the outer driver cannot track individual UTF-16 units.
        if sent % 2 == 1 {
            unsafe { SendInput(1, &inputs[sent], size_of::<INPUT>() as i32) };
        }
        let operation = format!("SendInput ({sent}/{})", inputs.len());
        return Err(DesktopError::Backend(if error.raw_os_error() == Some(0) {
            operation
        } else {
            format!("{operation}: {error}")
        }));
    }
    Ok(())
}

fn mouse(dx: i32, dy: i32, data: u32, flags: MOUSE_EVENT_FLAGS) -> Result<(), DesktopError> {
    mouse_at(dx, dy, data, flags, 0)
}

fn mouse_at(
    dx: i32,
    dy: i32,
    data: u32,
    flags: MOUSE_EVENT_FLAGS,
    time: u32,
) -> Result<(), DesktopError> {
    send(&[INPUT {
        r#type: INPUT_MOUSE,
        Anonymous: INPUT_0 {
            mi: MOUSEINPUT {
                dx,
                dy,
                mouseData: data,
                dwFlags: flags,
                time,
                dwExtraInfo: MARKER,
            },
        },
    }])
}

pub(super) fn move_to(x: i32, y: i32) -> Result<(), DesktopError> {
    // Keep the thread in the same physical coordinate space for the metrics
    // lookup and SendInput, including when a Tokio worker changes between moves.
    let pixels = PhysicalPixels::enter().map_err(backend)?;
    let bounds = pixels.workspace().map_err(backend)?;
    mouse(
        absolute(x, bounds.x, bounds.width)?,
        absolute(y, bounds.y, bounds.height)?,
        0,
        MOUSEEVENTF_ABSOLUTE | MOUSEEVENTF_VIRTUALDESK | MOUSEEVENTF_MOVE,
    )
}

pub(super) fn button(button: MouseButton, pressed: bool) -> Result<(), DesktopError> {
    let flags = match (button, pressed) {
        (MouseButton::Left, true) => MOUSEEVENTF_LEFTDOWN,
        (MouseButton::Left, false) => MOUSEEVENTF_LEFTUP,
        (MouseButton::Right, true) => MOUSEEVENTF_RIGHTDOWN,
        (MouseButton::Right, false) => MOUSEEVENTF_RIGHTUP,
        (MouseButton::Middle, true) => MOUSEEVENTF_MIDDLEDOWN,
        (MouseButton::Middle, false) => MOUSEEVENTF_MIDDLEUP,
    };
    mouse_at(0, 0, 0, flags, click_time(pressed))
}

pub(super) fn wheel(delta: i32) -> Result<(), DesktopError> {
    mouse(0, 0, (delta * WHEEL_DELTA as i32) as u32, MOUSEEVENTF_WHEEL)
}

fn keyboard(vk: u16, scan: u16, flags: KEYBD_EVENT_FLAGS) -> INPUT {
    INPUT {
        r#type: INPUT_KEYBOARD,
        Anonymous: INPUT_0 {
            ki: KEYBDINPUT {
                wVk: vk,
                wScan: scan,
                dwFlags: flags,
                time: 0,
                dwExtraInfo: MARKER,
            },
        },
    }
}

fn named_key(key: &str) -> Option<u16> {
    Some(match key.to_ascii_lowercase().as_str() {
        "ctrl" | "control" => VK_CONTROL,
        "alt" => VK_MENU,
        "shift" => VK_SHIFT,
        "super" | "meta" | "win" | "windows" => VK_LWIN,
        "esc" | "escape" => VK_ESCAPE,
        "return" | "enter" => VK_RETURN,
        "tab" => VK_TAB,
        "backspace" => VK_BACK,
        "space" => VK_SPACE,
        "home" => VK_HOME,
        "end" => VK_END,
        "insert" => VK_INSERT,
        "delete" | "del" => VK_DELETE,
        "left" | "arrowleft" => VK_LEFT,
        "right" | "arrowright" => VK_RIGHT,
        "up" | "arrowup" => VK_UP,
        "down" | "arrowdown" => VK_DOWN,
        "pageup" => VK_PRIOR,
        "pagedown" => VK_NEXT,
        "capslock" => VK_CAPITAL,
        // Key names such as Ctrl+C are case insensitive.
        name if name.len() == 1 && name.as_bytes()[0].is_ascii_alphabetic() => {
            u16::from(name.as_bytes()[0].to_ascii_uppercase())
        }
        name => {
            let number = name.strip_prefix('f')?.parse::<u16>().ok()?;
            if !(1..=24).contains(&number) {
                return None;
            }
            VK_F1 + number - 1
        }
    })
}

#[derive(Default, Clone, Copy)]
struct Stroke {
    vk: u16,
    scan: u32,
}

impl Stroke {
    fn send(self, pressed: bool) -> Result<(), DesktopError> {
        let mut flags = if pressed { 0 } else { KEYEVENTF_KEYUP };
        if is_extended_key(self.vk, self.scan) {
            flags |= KEYEVENTF_EXTENDEDKEY;
        }
        send(&[keyboard(self.vk, self.scan as u16 & 0xff, flags)])
    }
}

// One driver "key" may include layout-dependent modifiers. Keep the exact
// strokes until release, even if focus or keyboard layout changes mid-chord.
#[derive(Default)]
pub(super) struct Keys(win32_plan::Keys<Stroke>);

impl Keys {
    pub(super) fn held(&self, key: &str) -> bool {
        self.0.held(key)
    }

    fn resolve(&self, key: &str, layout: HKL) -> Option<Vec<u16>> {
        if let Some(vk) = named_key(key) {
            return Some(vec![vk]);
        }
        let mut units = key.encode_utf16();
        let ch = units.next()?;
        if units.next().is_some() || ch < 0x20 {
            return None;
        }
        let code = unsafe {
            if layout.is_null() {
                VkKeyScanW(ch)
            } else {
                VkKeyScanExW(ch, layout)
            }
        };
        symbol_keys(code, |vk| {
            self.0.strokes().any(|stroke| stroke.vk == vk)
                || unsafe { GetAsyncKeyState(vk.into()) < 0 }
        })
    }

    pub(super) fn set(&mut self, key: &str, pressed: bool) -> Result<(), DesktopError> {
        let invalid = || DesktopError::InvalidInput(key.to_owned());
        if !pressed {
            if !self.held(key) {
                return Err(invalid());
            }
            return self.0.release(key, |stroke| stroke.send(false));
        }
        let layout = unsafe {
            let thread = GetWindowThreadProcessId(GetForegroundWindow(), null_mut());
            GetKeyboardLayout(thread)
        };
        let keys = self.resolve(key, layout).ok_or_else(invalid)?;
        let strokes = keys.into_iter().map(|vk| Stroke {
            vk,
            scan: unsafe { MapVirtualKeyExW(vk.into(), MAPVK_VK_TO_VSC_EX, layout) },
        });
        self.0.press(key, strokes, Stroke::send)
    }
}

pub(super) fn type_char(ch: char) -> Result<(), DesktopError> {
    send(unicode_pairs(ch, &mut [INPUT::default(); 4]))
}

fn unicode_pairs(ch: char, inputs: &mut [INPUT; 4]) -> &[INPUT] {
    let mut written = 0;
    for &unit in ch.encode_utf16(&mut [0; 2]).iter() {
        inputs[written] = keyboard(0, unit, KEYEVENTF_UNICODE);
        inputs[written + 1] = keyboard(0, unit, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP);
        written += 2;
    }
    &inputs[..written]
}

struct Watch {
    tx: broadcast::Sender<Result<InputEvent, String>>,
    cursor: Cell<POINT>,
    escape_down: Cell<bool>,
    pointing: Option<Pointing>,
}

// Both low-level hooks execute on the thread which installed them. Keep
// callbacks short and never wait for the controller to consume an event.
thread_local! {
    static WATCH: OnceCell<Watch> = const { OnceCell::new() };
}

fn source(flags: u32, injected: u32, marker: usize) -> InputSource {
    if flags & injected != 0 || marker == MARKER {
        InputSource::Synthetic
    } else {
        InputSource::Physical
    }
}

// WM_INPUT supplies independent physical travel even if the agent
// changes its cursor position during a stroke.
struct RawMouse(HWND);
impl RawMouse {
    fn register() -> io::Result<Self> {
        let hwnd = unsafe {
            CreateWindowExW(
                0,
                w!("STATIC"),
                null(),
                0,
                0,
                0,
                0,
                0,
                HWND_MESSAGE,
                null_mut(),
                GetModuleHandleW(null()),
                null(),
            )
        };
        if hwnd.is_null() {
            return Err(io::Error::last_os_error());
        }
        if !Self::set(hwnd, RIDEV_INPUTSINK) {
            let error = io::Error::last_os_error();
            unsafe {
                DestroyWindow(hwnd);
            }
            return Err(error);
        }
        Ok(Self(hwnd))
    }
    fn set(hwnd: HWND, flags: u32) -> bool {
        let device = RAWINPUTDEVICE {
            usUsagePage: 1,
            usUsage: 2,
            dwFlags: flags,
            hwndTarget: hwnd,
        };
        unsafe { RegisterRawInputDevices(&device, 1, size_of::<RAWINPUTDEVICE>() as u32) != 0 }
    }
    fn handle(lp: LPARAM, p: &Pointing) {
        let mut input = RAWINPUT::default();
        let mut size = size_of::<RAWINPUT>() as u32;
        let len = unsafe {
            GetRawInputData(
                lp as _,
                RID_INPUT,
                (&mut input as *mut RAWINPUT).cast(),
                &mut size,
                size_of::<RAWINPUTHEADER>() as u32,
            )
        };
        if len != size_of::<RAWINPUT>() as u32
            || input.header.dwType != RIM_TYPEMOUSE
            || input.header.hDevice.is_null()
        {
            return;
        }
        let mouse = unsafe { input.data.mouse };
        if mouse.usFlags & MOUSE_MOVE_ABSOLUTE != 0
            || mouse.ulExtraInformation == MARKER as u32
            || (mouse.lLastX == 0 && mouse.lLastY == 0)
        {
            return;
        }
        p.travel.borrow_mut().raw = true;
        p.pointer.motion(mouse.lLastX, mouse.lLastY);
    }
}
impl Drop for RawMouse {
    fn drop(&mut self) {
        Self::set(null_mut(), RIDEV_REMOVE);
        unsafe {
            DestroyWindow(self.0);
        }
    }
}

// If suppression also blocks WM_INPUT, each rejected proposal starts
// at the stationary cursor, not at the previous rejected proposal.
#[derive(Default)]
struct Travel {
    raw: bool,
    first: Option<std::time::Instant>,
    pending: (i32, i32),
}
impl Travel {
    fn fallback(
        &mut self,
        origin: POINT,
        proposed: POINT,
        now: std::time::Instant,
    ) -> Option<(i32, i32)> {
        if self.raw {
            return None;
        }
        let (x, y) = laser::pixel_delta((origin.x, origin.y), (proposed.x, proposed.y));
        self.pending.0 = self.pending.0.saturating_add(x);
        self.pending.1 = self.pending.1.saturating_add(y);
        self.first.get_or_insert(now);
        self.take_pending(now)
    }
    fn take_pending(&mut self, now: std::time::Instant) -> Option<(i32, i32)> {
        if self.raw
            || self.pending == (0, 0)
            || now.duration_since(self.first?) < std::time::Duration::from_millis(40)
        {
            return None;
        }
        Some(std::mem::take(&mut self.pending))
    }
}

impl Watch {
    fn emit(&self, source: InputSource, kind: InputKind) {
        let _ = self.tx.send(Ok(InputEvent {
            server_time_ms: None,
            source,
            at: Instant::now(),
            kind,
        }));
    }

    fn on_mouse(&self, message: u32, event: &MSLLHOOKSTRUCT) {
        // Track both sources so the next hardware delta never includes a
        // preceding SendInput jump.
        let previous = self.cursor.replace(event.pt);
        let origin = source(
            event.flags,
            LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED,
            event.dwExtraInfo,
        );
        let kind = match message {
            WM_MOUSEMOVE => InputKind::Motion {
                dx: f64::from(event.pt.x) - f64::from(previous.x),
                dy: f64::from(event.pt.y) - f64::from(previous.y),
            },
            WM_MOUSEWHEEL | WM_MOUSEHWHEEL => {
                let raw = i32::from((event.mouseData >> 16) as i16);
                let steps = raw / WHEEL_DELTA as i32;
                InputKind::Scroll {
                    delta: if steps == 0 { raw.signum() } else { steps },
                }
            }
            _ => {
                let button = match message {
                    WM_LBUTTONDOWN | WM_LBUTTONUP => MouseButton::Left,
                    WM_RBUTTONDOWN | WM_RBUTTONUP => MouseButton::Right,
                    WM_MBUTTONDOWN | WM_MBUTTONUP => MouseButton::Middle,
                    _ => return,
                };
                let at = Instant::now();
                // Windows may dispatch the hook in a virtualized DPI context,
                // even though the watcher entered per-monitor mode at startup.
                let window = PhysicalPixels::enter()
                    .map(|_pixels| unsafe { WindowFromPoint(event.pt) })
                    .unwrap_or(null_mut());
                let on_overlay = unsafe { !GetPropW(window, PILL_PROPERTY).is_null() };
                if message == WM_LBUTTONDOWN && on_overlay && origin == InputSource::Physical {
                    overlay_presses::record(
                        &mut OVERLAY_PRESSES.lock().unwrap(),
                        OverlayPress {
                            window: window as usize,
                            time: event.time,
                            x: event.pt.x,
                            y: event.pt.y,
                            at,
                        },
                    );
                }
                InputKind::Button {
                    button,
                    pressed: matches!(message, WM_LBUTTONDOWN | WM_RBUTTONDOWN | WM_MBUTTONDOWN),
                    on_overlay,
                }
            }
        };
        self.emit(origin, kind);
    }

    fn on_key(&self, event: &KBDLLHOOKSTRUCT) {
        let src = source(event.flags, LLKHF_INJECTED, event.dwExtraInfo);
        let pressed = event.flags & LLKHF_UP == 0;
        let escape = event.vkCode == u32::from(VK_ESCAPE);
        // Auto-repeat from one held Escape must not count as a second tap.
        if escape && src == InputSource::Physical && self.escape_down.replace(pressed) && pressed {
            return;
        }
        // Only Escape carries meaning for takeover. Don't collect typed text.
        let key = if escape { "Escape" } else { "Key" };
        self.emit(
            src,
            InputKind::Key {
                key: key.into(),
                pressed,
            },
        );
    }
}

// Check the foreground process on key-down. A focus change invalidates the
// gesture even if the new window would also be safe.
fn ordinary_foreground() -> Option<HWND> {
    use windows_sys::Win32::{
        Foundation::CloseHandle,
        Security::{GetTokenInformation, TOKEN_ELEVATION, TOKEN_QUERY, TokenElevation},
        System::Threading::{OpenProcess, OpenProcessToken, PROCESS_QUERY_LIMITED_INFORMATION},
    };
    unsafe {
        let hwnd = GetForegroundWindow();
        let mut pid = 0;
        if hwnd.is_null() || GetWindowThreadProcessId(hwnd, &mut pid) == 0 || pid == 0 {
            return None;
        }
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid);
        if process.is_null() {
            return None;
        }
        let mut token = null_mut();
        let opened = OpenProcessToken(process, TOKEN_QUERY, &mut token);
        CloseHandle(process);
        if opened == 0 {
            return None;
        }
        let mut elevation = TOKEN_ELEVATION::default();
        let mut size = 0;
        let ok = GetTokenInformation(
            token,
            TokenElevation,
            (&raw mut elevation).cast(),
            size_of::<TOKEN_ELEVATION>() as u32,
            &mut size,
        );
        CloseHandle(token);
        (ok != 0 && elevation.TokenIsElevated == 0 && hwnd == GetForegroundWindow()).then_some(hwnd)
    }
}

struct Pointing {
    pointer: Arc<laser::Pointer>,
    foreground: Cell<HWND>,
    down: Cell<bool>,
    travel: std::cell::RefCell<Travel>,
}

impl Pointing {
    fn new(pointer: Arc<laser::Pointer>) -> Option<Self> {
        // Reserve the shortcut without swallowing the low-level key events.
        // This lets GetAsyncKeyState independently detect a lost key-up.
        if unsafe { RegisterHotKey(null_mut(), 8, MOD_NOREPEAT, VK_F8.into()) } == 0 {
            eprintln!(
                "Laser pointer unavailable: cannot reserve F8 ({})",
                io::Error::last_os_error()
            );
            return None;
        }
        Some(Self {
            pointer,
            foreground: Cell::default(),
            down: Cell::default(),
            travel: Default::default(),
        })
    }

    fn valid(&self) -> bool {
        if !self.down.get() {
            return false;
        }
        self.check_hold(
            unsafe { GetForegroundWindow() },
            unsafe { GetAsyncKeyState(VK_F8.into()) } < 0,
        )
    }

    fn check_hold(&self, foreground: HWND, held: bool) -> bool {
        if foreground.is_null() || foreground != self.foreground.get() {
            self.pointer.cancel();
            return false;
        }
        self.pointer.confirm_hold(held)
    }

    fn key(&self, event: &KBDLLHOOKSTRUCT) -> bool {
        if source(event.flags, LLKHF_INJECTED, event.dwExtraInfo) != InputSource::Physical {
            return false;
        }
        let down = event.flags & LLKHF_UP == 0;
        if event.vkCode != u32::from(VK_F8) {
            if down {
                self.pointer.cancel();
            }
            return false;
        }
        if self.down.replace(down) == down {
            return true;
        }
        if !down {
            if sync_cursor().is_some() && unsafe { GetForegroundWindow() } == self.foreground.get()
            {
                self.pointer.release();
            } else {
                self.pointer.cancel();
            }
            return true;
        }
        let busy = [
            VK_LBUTTON,
            VK_RBUTTON,
            VK_MBUTTON,
            VK_XBUTTON1,
            VK_XBUTTON2,
            VK_SHIFT,
            VK_CONTROL,
            VK_MENU,
            VK_LWIN,
            VK_RWIN,
        ]
        .iter()
        .any(|&k| unsafe { GetAsyncKeyState(k.into()) } < 0);
        if !busy
            && let Some(hwnd) = ordinary_foreground()
            && let Ok(pixels) = PhysicalPixels::enter()
            && let Ok(bounds) = pixels.workspace()
            && let Some(p) = sync_cursor()
        {
            self.foreground.set(hwnd);
            self.travel.replace(Travel::default());
            return self.pointer.arm(p.x, p.y, bounds);
        }
        false
    }

    fn redirect(&self, watch: &Watch, message: u32, event: &MSLLHOOKSTRUCT) -> bool {
        if source(
            event.flags,
            LLMHF_INJECTED | LLMHF_LOWER_IL_INJECTED,
            event.dwExtraInfo,
        ) != InputSource::Physical
        {
            return false;
        }
        if message != WM_MOUSEMOVE {
            self.pointer.cancel();
            return false;
        }
        if !self.valid() || watch.tx.receiver_count() == 0 {
            return false;
        }
        if let Some((dx, dy)) = self.travel.borrow_mut().fallback(
            watch.cursor.get(),
            event.pt,
            std::time::Instant::now(),
        ) {
            return self.pointer.motion(dx, dy);
        }
        self.pointer.active()
    }
}

impl Drop for Pointing {
    fn drop(&mut self) {
        self.pointer.cancel();
        unsafe {
            UnregisterHotKey(null_mut(), 8);
        }
    }
}

unsafe extern "system" fn mouse_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let event = unsafe { &*(lp as *const MSLLHOOKSTRUCT) };
        if WATCH.with(|slot| {
            let Some(watch) = slot.get() else {
                return false;
            };
            if watch
                .pointing
                .as_ref()
                .is_some_and(|p| p.redirect(watch, wp as u32, event))
            {
                return true;
            }
            watch.on_mouse(wp as u32, event);
            false
        }) {
            return 1;
        }
    }
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}

unsafe extern "system" fn key_hook(code: i32, wp: WPARAM, lp: LPARAM) -> LRESULT {
    if code == HC_ACTION as i32 {
        let event = unsafe { &*(lp as *const KBDLLHOOKSTRUCT) };
        WATCH.with(|slot| {
            if let Some(watch) = slot.get()
                && !watch.pointing.as_ref().is_some_and(|p| p.key(event))
            {
                watch.on_key(event);
            }
        });
    }
    unsafe { CallNextHookEx(null_mut(), code, wp, lp) }
}

fn sync_cursor() -> Option<POINT> {
    let p = PhysicalPixels::enter().ok()?.cursor().ok()?;
    WATCH.with(|watch| {
        if let Some(watch) = watch.get() {
            watch.cursor.set(p);
        }
    });
    Some(p)
}

pub(super) struct Hooks([HHOOK; 2]);

impl Hooks {
    pub(super) fn install() -> io::Result<Self> {
        let mut hooks = Self([null_mut(); 2]);
        let module = unsafe { GetModuleHandleW(null()) };
        let callbacks: [(WINDOWS_HOOK_ID, HOOKPROC); 2] = [
            (WH_MOUSE_LL, Some(mouse_hook)),
            (WH_KEYBOARD_LL, Some(key_hook)),
        ];
        for (handle, (id, callback)) in hooks.0.iter_mut().zip(callbacks) {
            *handle = unsafe { SetWindowsHookExW(id, callback, module, 0) };
            if handle.is_null() {
                return Err(io::Error::last_os_error());
            }
        }
        Ok(hooks)
    }
}

impl Drop for Hooks {
    fn drop(&mut self) {
        for handle in self.0 {
            if !handle.is_null() {
                unsafe { UnhookWindowsHookEx(handle) };
            }
        }
    }
}

fn watch(
    tx: &broadcast::Sender<Result<InputEvent, String>>,
    ready: mpsc::SyncSender<()>,
    pointer: Option<Arc<laser::Pointer>>,
) -> io::Result<()> {
    let pixels = PhysicalPixels::enter()?;
    let cursor = pixels.cursor()?;
    WATCH.with(|state| {
        let _ = state.set(Watch {
            tx: tx.clone(),
            cursor: Cell::new(cursor),
            escape_down: Cell::new(false),
            pointing: pointer.and_then(Pointing::new),
        });
    });
    let _raw = if WATCH.with(|s| s.get().is_some_and(|w| w.pointing.is_some())) {
        RawMouse::register()
            .map_err(|e| eprintln!("[Laser] Raw mouse unavailable: {e}"))
            .ok()
    } else {
        None
    };
    let _hooks = Hooks::install()?;
    let _ = ready.send(());
    let mut msg = MSG::default();
    while tx.receiver_count() != 0 {
        // Low-level events wake the thread immediately. The timeout only
        // bounds teardown after the stream has been dropped.
        unsafe {
            if MsgWaitForMultipleObjectsEx(0, null(), 50, QS_ALLINPUT, MWMO_INPUTAVAILABLE)
                == WAIT_FAILED
            {
                return Err(io::Error::last_os_error());
            }
            while PeekMessageW(&mut msg, null_mut(), 0, 0, PM_REMOVE) != 0 {
                if msg.message == WM_QUIT {
                    return Ok(());
                }
                if msg.message == WM_INPUT {
                    WATCH.with(|s| {
                        if let Some(p) = s.get().and_then(|w| w.pointing.as_ref())
                            && p.valid()
                        {
                            RawMouse::handle(msg.lParam, p);
                        }
                    });
                }
                DispatchMessageW(&msg);
            }
        }
        WATCH.with(|s| {
            if let Some(p) = s.get().and_then(|w| w.pointing.as_ref())
                && p.valid()
                && let Some((dx, dy)) = p
                    .travel
                    .borrow_mut()
                    .take_pending(std::time::Instant::now())
            {
                p.pointer.motion(dx, dy);
            }
        });
    }
    Ok(())
}

pub(super) fn events(
    pointer: Option<Arc<laser::Pointer>>,
) -> BoxStream<'static, Result<InputEvent, DesktopError>> {
    let (tx, rx) = broadcast::channel(512);
    let (ready, installed) = mpsc::sync_channel(1);
    let thread = std::thread::Builder::new()
        .name("deskdive-input".into())
        .spawn(move || {
            let result = watch(&tx, ready, pointer);
            if let Err(error) = result {
                let _ = tx.send(Err(error.to_string()));
            }
        });
    if let Err(error) = thread {
        return Box::pin(futures::stream::once(async move { Err(backend(error)) }));
    }
    // events() must return only after the hooks can observe the first action.
    let _ = installed.recv();
    Box::pin(futures::stream::unfold(rx, |mut rx| async move {
        let event = match rx.recv().await {
            Ok(event) => event.map_err(DesktopError::Backend),
            Err(broadcast::error::RecvError::Closed) => return None,
            Err(error) => Err(DesktopError::Backend(error.to_string())),
        };
        Some((event, rx))
    }))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pointing_fails_closed_and_never_consumes_takeover_events() {
        let pointer = crate::desktop::LaserPointer::default().bind();
        pointer.set_wake(Some(Arc::new(|| {})));
        let bounds = Rect {
            x: 0,
            y: 0,
            width: 100,
            height: 100,
        };
        let hwnd = std::ptr::dangling_mut();
        let pointing = Pointing {
            pointer: pointer.clone(),
            down: Cell::new(false),
            foreground: Cell::new(hwnd),
            travel: Default::default(),
        };
        let watch = Watch {
            tx: broadcast::channel(1).0,
            cursor: Cell::default(),
            escape_down: Cell::default(),
            pointing: None,
        };
        for (focus, held) in [(null_mut(), true), (hwnd, false)] {
            assert!(pointer.begin(10, 10, bounds));
            assert!(!pointing.check_hold(focus, held));
            assert!(pointer.video().is_none());
        }
        for msg in [
            WM_LBUTTONDOWN,
            WM_RBUTTONDOWN,
            WM_MOUSEWHEEL,
            WM_MOUSEHWHEEL,
        ] {
            assert!(pointer.begin(10, 10, bounds));
            assert!(!pointing.redirect(&watch, msg, &MSLLHOOKSTRUCT::default()));
            assert!(!pointer.active());
        }
        let mut key = KBDLLHOOKSTRUCT {
            vkCode: VK_F8.into(),
            flags: LLKHF_INJECTED,
            ..Default::default()
        };
        assert!(!pointing.key(&key));
        assert!(!pointer.active());
        for vk in [VK_ESCAPE, VK_SPACE] {
            assert!(pointer.begin(10, 10, bounds));
            key.flags = 0;
            key.vkCode = vk.into();
            assert!(!pointing.key(&key));
            assert!(!pointer.active());
        }
        assert!(pointer.begin(10, 10, bounds));
        drop(pointing);
        assert!(!pointer.active());
    }

    #[test]
    fn laser_keeps_moving_while_cursor_is_fixed() {
        let start = std::time::Instant::now();
        let mut travel = Travel::default();
        let fixed = POINT { x: 400, y: 300 };
        let mut distance = 0;
        for n in 0..100 {
            if let Some((dx, _)) = travel.fallback(
                fixed,
                POINT { x: 402, y: 300 },
                start + std::time::Duration::from_millis(n),
            ) {
                distance += dx;
            }
        }
        assert_eq!(distance, 200);
        let moved = POINT { x: 1500, y: 800 };
        let now = start + std::time::Duration::from_secs(1);
        assert_eq!(
            travel.fallback(moved, POINT { x: 1498, y: 800 }, now),
            Some((-2, 0))
        );
        travel.raw = true;
        assert_eq!(travel.fallback(fixed, moved, now), None);
    }

    #[test]
    fn injected_flags_and_own_marker_each_identify_synthetic_events() {
        assert_eq!(source(0, LLMHF_INJECTED, MARKER), InputSource::Synthetic);
        assert_eq!(
            source(LLMHF_INJECTED, LLMHF_INJECTED, 0),
            InputSource::Synthetic
        );
        assert_eq!(
            source(LLKHF_INJECTED, LLKHF_INJECTED, 0),
            InputSource::Synthetic
        );
        assert_eq!(source(LLKHF_UP, LLKHF_INJECTED, 0), InputSource::Physical);
    }

    #[test]
    fn unicode_pairs_release_each_tagged_utf16_unit() {
        for ch in ['A', '字', '🌊'] {
            let mut buffer = [INPUT::default(); 4];
            let inputs = unicode_pairs(ch, &mut buffer);
            assert_eq!(inputs.len(), ch.len_utf16() * 2);
            for (pair, unit) in inputs
                .as_chunks::<2>()
                .0
                .iter()
                .zip(ch.encode_utf16(&mut [0; 2]))
            {
                for (input, flags) in pair
                    .iter()
                    .zip([KEYEVENTF_UNICODE, KEYEVENTF_UNICODE | KEYEVENTF_KEYUP])
                {
                    assert_eq!(input.r#type, INPUT_KEYBOARD);
                    let event = unsafe { input.Anonymous.ki };
                    assert_eq!(
                        (event.wVk, event.wScan, event.dwFlags, event.dwExtraInfo),
                        (0, *unit, flags, MARKER)
                    );
                }
            }
        }
    }

    #[test]
    fn arrow_and_navigation_keys_are_extended_without_e0_prefix() {
        // Scan codes as returned by MapVirtualKeyW(MAPVK_VK_TO_VSC_EX) on
        // Windows 11: no 0xE0 prefix, shared with the numeric keypad.
        for (vk, scan_code) in [
            (VK_LEFT, 0x004b),
            (VK_UP, 0x0048),
            (VK_RIGHT, 0x004d),
            (VK_DOWN, 0x0050),
            (VK_HOME, 0x0047),
            (VK_END, 0x004f),
            (VK_PRIOR, 0x0049),
            (VK_NEXT, 0x0051),
            (VK_INSERT, 0x0052),
            (VK_DELETE, 0x0053),
        ] {
            assert!(is_extended_key(vk, scan_code), "vk {vk:#x}");
        }
        // Keys that do carry the prefix stay extended via the scan code.
        assert!(is_extended_key(VK_LWIN, 0xe05b));
        // Ordinary keys are not extended.
        assert!(!is_extended_key(u16::from(b'A'), 0x001e));
        assert!(!is_extended_key(VK_RETURN, 0x001c));
        assert!(!is_extended_key(VK_ESCAPE, 0x0001));
        assert!(!is_extended_key(VK_F1, 0x003b));
        assert!(!is_extended_key(VK_SPACE, 0x0039));
    }

    #[test]
    fn held_escape_is_one_tap_until_physical_release() {
        let (tx, mut rx) = broadcast::channel(8);
        let watch = Watch {
            tx,
            cursor: Cell::default(),
            escape_down: Cell::new(false),
            pointing: None,
        };
        let mut event = KBDLLHOOKSTRUCT {
            vkCode: u32::from(VK_ESCAPE),
            ..Default::default()
        };
        for flags in [0, 0, LLKHF_UP | LLKHF_INJECTED, 0, LLKHF_UP, 0] {
            event.flags = flags;
            watch.on_key(&event);
        }
        let taps = std::iter::from_fn(|| rx.try_recv().ok())
            .filter(|event| {
                matches!(event, Ok(InputEvent {
                source: InputSource::Physical, kind: InputKind::Key { key, pressed: true }, ..
            }) if key == "Escape")
            })
            .count();
        assert_eq!(taps, 2);
    }
}
