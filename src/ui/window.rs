//! The panel's own window: a borderless, topmost tool window that never takes
//! the focus, drawn entirely by DirectComposition.

use std::cell::{Cell, RefCell};

use windows::core::{w, Result, BOOL, PCWSTR};
use windows::Win32::Foundation::{COLORREF, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_TRANSITIONS_FORCEDISABLED};
use windows::Win32::System::LibraryLoader::GetModuleHandleW;
use windows::Win32::UI::WindowsAndMessaging::{
    CreateWindowExW, DefWindowProcW, DestroyWindow, GetWindowLongPtrW, IsWindowVisible, LoadCursorW, HWND_TOP, RegisterClassW, SetCursor, SetLayeredWindowAttributes,
    SetWindowLongPtrW, SetWindowPos, ShowWindow, GWL_EXSTYLE, GWLP_USERDATA, HTCLIENT, HTTRANSPARENT, HWND_NOTOPMOST, HWND_TOPMOST, IDC_ARROW, LWA_ALPHA,
    MA_NOACTIVATE, SWP_NOACTIVATE, SWP_NOMOVE, SWP_NOSIZE, SWP_NOZORDER, SWP_FRAMECHANGED, SW_HIDE, SW_SHOWNOACTIVATE,
    PostMessageW, WM_APP, WM_CAPTURECHANGED, WM_CLOSE, WM_DISPLAYCHANGE, WM_DPICHANGED, WM_MOUSEACTIVATE, WM_NCHITTEST, WM_SETCURSOR, WM_TIMER, WNDCLASSW, WS_EX_LAYERED, WS_EX_NOACTIVATE, WS_EX_NOREDIRECTIONBITMAP,
    WS_EX_TOOLWINDOW, WS_EX_TOPMOST, WS_EX_TRANSPARENT, WS_POPUP,
};

/// Posted to the panel's thread when the screens changed (a resolution, a
/// monitor gone; WPARAM 0) or the window's scale did (WPARAM its new DPI,
/// which the panel's own move to another monitor causes too).
pub const SCREENS_CHANGED: u32 = WM_APP + 6;
/// What a window keeps for its pointer's shape where it shows none (no shape's resource number is so low).
const NO_POINTER: isize = 1;

/// Posted to the window's thread when the mouse capture it held was taken
/// from it (or let go).
pub const CAPTURE_LOST: u32 = WM_APP + 8;

/// The capture `hwnd` took let go of, where it still holds it. One another window of its thread has taken since (a
/// menu opened as a button is held, a part torn out of a widget) is that window's, and stays so: the system lets go of
/// whichever window of the thread holds it, and that window, told it lost it, went (a menu closed as it opened).
pub fn let_go_of_capture(hwnd: HWND) {
    use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, ReleaseCapture};
    if unsafe { GetCapture() } == hwnd {
        let _ = unsafe { ReleaseCapture() };
    }
}

/// Posted to the window's thread when it is asked to close as a window is (Alt+F4 while it has the keys): not
/// destroyed (each of Glance's windows goes as what owns it lets it go), what owns it told instead.
pub const CLOSE_ASKED: u32 = WM_APP + 19;

/// The window goes with it: one let go of, however (with what owned it, put away, merged), is never left on the
/// screen (as where a widget would stick was, the widget put away as it was dragged).
impl Drop for Window {
    fn drop(&mut self) {
        LIFTED.lock().unwrap().retain(|&lifted| lifted != self.hwnd.0 as isize);
        // (Left out of what is behind Glance's glass no longer: its handle may come to be another window's.)
        super::scene::leave_out(self.hwnd, false);
        // (Whatever it took the keys for, and the to-dos' picker opened from it, let go with it.)
        super::keys::give_back(self.hwnd);
        super::todo::went(self.hwnd);
        super::naming::went(self.hwnd);
        // (Sent no more frames: its handle may come to be another window's.)
        super::motion::frames::forget(self.hwnd);
        let _ = unsafe { DestroyWindow(self.hwnd) };
        // (At its thread's end, what this thread kept may be gone before it.)
        let _ = TAKES.try_with(|takes| takes.borrow_mut().retain(|(of, _)| *of != self.hwnd.0 as isize));
        super::tip::went(self.hwnd);
        super::hover_card::went(self.hwnd);
    }
}

pub struct Window {
    pub hwnd: HWND,
    click_through: bool,
    /// Made layered, and so always: one that is not is while it lets
    /// clicks through, and only then (see `set_click_through`).
    layered: bool,
    /// The window it gives way to while there is one (see `yield_to`).
    under: Cell<Option<HWND>>,
    /// Where it was last put by `place_keeping`.
    placed: Cell<RECT>,
    /// Kept on the desktop, under every other window (see `set_on_desktop`),
    /// rather than above them all.
    on_desktop: Cell<bool>,
    /// Above them all for now, kept on the desktop or not (see `lift`).
    lifted: Cell<bool>,
    /// Taking the keys (see `take_keys`), and so above them all too.
    keyed: Cell<bool>,
    /// Kept under the panel while it is open (a widget's: see `under_the_panel`).
    under_panel: Cell<bool>,
}

/// How many times a window kept under the panel has come to the top of the windows above all, or been let go from
/// the hand there (see `Window::under_the_panel`): the panel, open, comes over it again as this changes (see `panel`).
static ON_TOP: std::sync::atomic::AtomicU64 = std::sync::atomic::AtomicU64::new(0);

/// The windows lifted now, in hand (see `Window::lift`): over every other window of Glance's, the panel's too, however
/// that comes to the top meanwhile (see `came_to_top`).
static LIFTED: std::sync::Mutex<Vec<isize>> = std::sync::Mutex::new(Vec::new());

thread_local! {
    /// Where each of this thread's windows that takes the pointer only somewhere takes it, on the screen (see
    /// `Window::take_pointer_within`).
    static TAKES: RefCell<Vec<(isize, RECT)>> = const { RefCell::new(Vec::new()) };
}

/// Whether `window` is among the windows above all (topmost).
fn above_all(window: HWND) -> bool {
    unsafe { windows::Win32::UI::WindowsAndMessaging::GetWindowLongPtrW(window, GWL_EXSTYLE) as u32 & WS_EX_TOPMOST.0 != 0 }
}

/// How many times a window kept under the panel has come to the top (see `ON_TOP`).
pub fn on_top() -> u64 {
    ON_TOP.load(std::sync::atomic::Ordering::Relaxed)
}

unsafe extern "system" fn procedure(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM) -> LRESULT {
    // (Taking the keys, what writes in it answers first: see `keys`.)
    if let Some(answered) = super::keys::answer(hwnd, message, wparam, lparam) {
        return answered;
    }
    match message {
        // Clicking the panel must leave the focus where it was; a window that comes to the front (a menu, the music
        // full screen) comes there as it is clicked, with the keyboard.
        WM_MOUSEACTIVATE => {
            let never = unsafe { GetWindowLongPtrW(hwnd, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE.0 != 0;
            LRESULT(if never { MA_NOACTIVATE } else { windows::Win32::UI::WindowsAndMessaging::MA_ACTIVATE } as isize)
        }
        // (Where it takes no pointer, this thread's windows under it take it: see `Window::take_pointer_within`.)
        WM_NCHITTEST => {
            let at = POINT { x: (lparam.0 & 0xFFFF) as u16 as i16 as i32, y: ((lparam.0 >> 16) & 0xFFFF) as u16 as i16 as i32 };
            let within = |area: RECT| at.x >= area.left && at.x < area.right && at.y >= area.top && at.y < area.bottom;
            let passes = TAKES.with(|takes| takes.borrow().iter().any(|&(of, area)| of == hwnd.0 as isize && !within(area)));
            LRESULT(if passes { HTTRANSPARENT as isize } else { HTCLIENT as isize })
        }
        // The pointer's shape, as the window's owner last set it (see
        // `Window::point`): asked for at every move, before the move itself.
        WM_SETCURSOR => {
            let shape = unsafe { GetWindowLongPtrW(hwnd, GWLP_USERDATA) };
            // (None at all, where it hides the pointer: see `point_none`.)
            if shape == NO_POINTER {
                unsafe { SetCursor(None) };
                return LRESULT(1);
            }
            let shape = if shape == 0 { IDC_ARROW } else { PCWSTR(shape as *const u16) };
            unsafe { SetCursor(LoadCursorW(None, shape).ok()) };
            LRESULT(1)
        }
        WM_CAPTURECHANGED => {
            let _ = unsafe { PostMessageW(Some(hwnd), CAPTURE_LOST, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        WM_DISPLAYCHANGE => {
            // (Which adapter drives which screen seen again as a device is next asked for: see `gfx::on_screen`.)
            super::gfx::screens_changed();
            let _ = unsafe { PostMessageW(Some(hwnd), SCREENS_CHANGED, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        WM_DPICHANGED => {
            let _ = unsafe { PostMessageW(Some(hwnd), SCREENS_CHANGED, WPARAM(wparam.0 & 0xFFFF), LPARAM(0)) };
            LRESULT(0)
        }
        WM_CLOSE => {
            let _ = unsafe { PostMessageW(Some(hwnd), CLOSE_ASKED, WPARAM(0), LPARAM(0)) };
            LRESULT(0)
        }
        // A frame of a menu going (one up has its frames handed it by its owner first: see `menu::FRAME`).
        WM_TIMER if wparam.0 == super::menu::FRAME => {
            super::motion::frames::took(hwnd);
            super::menu::going_on();
            LRESULT(0)
        }
        // A frame of the tip coming in.
        WM_TIMER if wparam.0 == super::tip::FRAME => {
            super::motion::frames::took(hwnd);
            super::tip::coming_on();
            LRESULT(0)
        }
        _ => unsafe { DefWindowProcW(hwnd, message, wparam, lparam) },
    }
}

impl Window {
    /// A window that can let clicks through (see `set_click_through`).
    pub fn new() -> Result<Self> {
        Self::make(true, false)
    }

    /// A window that can come to the front and take the keyboard, as a
    /// menu does while it is up (see `menu`).
    pub fn activating() -> Result<Self> {
        Self::make(true, true)
    }

    /// A window that always takes its clicks, and that the system's
    /// compositor may draw the screen behind into, blurred (a layered
    /// window gets no host backdrop).
    pub fn see_through() -> Result<Self> {
        Self::make(false, false)
    }

    fn make(layered: bool, activating: bool) -> Result<Self> {
        let instance = unsafe { GetModuleHandleW(None)? };
        let class = WNDCLASSW {
            lpfnWndProc: Some(procedure),
            hInstance: instance.into(),
            lpszClassName: w!("GlancePanel"),
            // None: each window says what the pointer looks like over it
            // (`Window::point`).
            ..Default::default()
        };
        unsafe { RegisterClassW(&class) };
        // Layered so that it can let clicks through (see `set_click_through`);
        // fully opaque as a layer, its content's own alpha is what shows.
        let style = WS_EX_TOPMOST | WS_EX_TOOLWINDOW | WS_EX_NOREDIRECTIONBITMAP;
        let style = if activating { style } else { style | WS_EX_NOACTIVATE };
        let hwnd = unsafe {
            CreateWindowExW(
                if layered { style | WS_EX_LAYERED } else { style },
                w!("GlancePanel"),
                w!("Glance"),
                WS_POPUP,
                0,
                0,
                1,
                1,
                None,
                None,
                Some(instance.into()),
                None,
            )?
        };
        let set_up = || -> Result<()> {
            if layered {
                unsafe { SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA)? };
            }
            // The panel animates itself; no system fade on top.
            let disabled = BOOL::from(true);
            unsafe { DwmSetWindowAttribute(hwnd, DWMWA_TRANSITIONS_FORCEDISABLED, &disabled as *const _ as *const _, size_of::<BOOL>() as u32) }
        };
        // Not set up as it must be: not left behind either.
        if let Err(error) = set_up() {
            let _ = unsafe { DestroyWindow(hwnd) };
            return Err(error);
        }
        Ok(Window { hwnd, click_through: false, layered, under: Cell::new(None), placed: Cell::new(RECT::default()), on_desktop: Cell::new(false), lifted: Cell::new(false), keyed: Cell::new(false), under_panel: Cell::new(false) })
    }

    pub fn place(&self, rect: RECT) {
        self.place_under(rect, None);
    }

    /// Takes the pointer only within `area` (on the screen; none: all over it). Elsewhere it is as if it were not
    /// there for this thread's windows under it, which take the pointer there: the room round a sheet for its shadows,
    /// over the window it is shown beside (the card beside the AI component's dock, over the dock).
    pub fn take_pointer_within(&self, area: Option<RECT>) {
        TAKES.with(|takes| {
            let mut takes = takes.borrow_mut();
            takes.retain(|(of, _)| *of != self.hwnd.0 as isize);
            takes.extend(area.map(|area| (self.hwnd.0 as isize, area)));
        });
    }

    /// Kept under the panel while it is open (a widget: one stuck to the edge the panel opens at was over it,
    /// taking its presses, after it came to the top giving way to the settings and back).
    pub fn under_the_panel(&self) {
        self.under_panel.set(true);
    }

    /// Back at the top of the windows above all (but under the window it gives way to): over a window kept under
    /// it that came there since (see `under_the_panel`).
    pub fn stand_again(&self) {
        if !self.low() {
            self.stand(HWND_TOPMOST);
        }
    }

    /// Come to the top: told, where it is kept under the panel (not while it is lifted, in hand: over the panel then).
    /// Another (the panel), the windows in hand put over it again.
    fn came_to_top(&self) {
        if self.under_panel.get() {
            if !self.lifted.get() {
                ON_TOP.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
            }
            return;
        }
        // (A window of another thread is placed by that thread: asked, not waited for, and not with the list held, which
        // that thread may be waiting on.)
        use windows::Win32::System::Threading::GetCurrentThreadId;
        use windows::Win32::UI::WindowsAndMessaging::{GetWindowThreadProcessId, SWP_ASYNCWINDOWPOS};
        let lifted = LIFTED.lock().unwrap().clone();
        for lifted in lifted.into_iter().filter(|&lifted| lifted != self.hwnd.0 as isize).map(|lifted| HWND(lifted as *mut _)) {
            let elsewhere = unsafe { GetWindowThreadProcessId(lifted, None) } != unsafe { GetCurrentThreadId() };
            let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | if elsewhere { SWP_ASYNCWINDOWPOS } else { Default::default() };
            unsafe {
                let _ = SetWindowPos(lifted, Some(HWND_TOP), 0, 0, 0, 0, flags);
            }
        }
    }

    /// Placed at `rect`, above all, or just below `above` (another window
    /// above all) while there is one, or the window it gives way to while that one is above all still (see `stand`).
    /// (A menu gone, which a panel never opened gave way to, was no window by the time the tray's choice in it opened
    /// that panel: placed after it, the panel was not placed at all, shown as it was made, a pixel.)
    pub fn place_under(&self, rect: RECT, above: Option<HWND>) {
        if self.low() {
            unsafe {
                let _ = SetWindowPos(self.hwnd, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE | SWP_NOZORDER);
            }
            self.sink();
            return;
        }
        unsafe {
            let _ = SetWindowPos(
                self.hwnd,
                Some(above.or(self.under.get()).filter(|after| above_all(*after)).unwrap_or(HWND_TOPMOST)),
                rect.left,
                rect.top,
                rect.right - rect.left,
                rect.bottom - rect.top,
                SWP_NOACTIVATE,
            );
        }
        self.came_to_top();
    }

    pub fn show(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
        }
        if self.low() {
            self.sink();
            return;
        }
        // Above whatever took the top since it was last shown (but the window it gives way to).
        self.stand(HWND_TOPMOST);
    }

    /// Placed at `rect`, where it is among the other windows kept; nothing
    /// done where it is there already.
    pub fn place_keeping(&self, rect: RECT) {
        if self.placed.get() == rect {
            return;
        }
        self.placed.set(rect);
        unsafe {
            let _ = SetWindowPos(self.hwnd, None, rect.left, rect.top, rect.right - rect.left, rect.bottom - rect.top, SWP_NOACTIVATE | SWP_NOZORDER);
        }
    }

    /// Shown if hidden, where it is among the other windows kept.
    pub fn show_in_place(&self) {
        unsafe {
            if !IsWindowVisible(self.hwnd).as_bool() {
                let _ = ShowWindow(self.hwnd, SW_SHOWNOACTIVATE);
            }
        }
    }

    /// In front of the windows of its kind (the topmost ones, or the others),
    /// or, giving way to a window, just below it still.
    pub fn raise(&self) {
        if self.low() {
            return;
        }
        self.stand(HWND_TOP);
    }

    /// Placed among the windows above all: just below the window it gives way to, while that one is above all
    /// too (it is, while it is in front: see `settings_window`), else after `otherwise`. It never leaves the windows
    /// above all to give way (placed after an ordinary window, it would be one): with a window held over the whole
    /// screen in front, Windows lets no other window become one of them again, and it stayed under that window, its
    /// edge opening it unseen.
    fn stand(&self, otherwise: HWND) {
        let after = self.under.get().filter(|under| above_all(*under)).unwrap_or(otherwise);
        unsafe {
            let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE);
        }
        self.came_to_top();
    }

    /// The window it gives way to, if it does (see `yield_to`).
    pub fn gives_way_to(&self) -> Option<HWND> {
        self.under.get()
    }

    /// Whether it is giving way to another window (see `yield_to`).
    pub fn yielding(&self) -> bool {
        self.under.get().is_some()
    }

    /// Where it is among the windows, said for the journal: whether it is above all (topmost), and the window it
    /// gives way to, if it does.
    pub fn standing(&self) -> String {
        format!("{}{}", if above_all(self.hwnd) { "above all" } else { "not above all" }, self.under.get().map_or(String::new(), |under| format!(", giving way to {:?}", under.0)))
    }

    /// Gives way to `window` (the settings, above all while they are in front), just below it, until it is given
    /// way to no more (`None`): at the top of the windows above all again, where that one is over it still; else (it
    /// went, or is above all no more) where it is, what came over it since still over it (what a menu's choice opened
    /// over it, the menu gone). (Above all throughout: see `stand`.)
    pub fn yield_to(&self, window: Option<HWND>) {
        let was = self.under.replace(window);
        // On the desktop, it is under that window already.
        if self.low() {
            return;
        }
        let over = |was: HWND| unsafe { IsWindowVisible(was) }.as_bool() && above_all(was);
        if window.is_none() && was.is_some_and(|was| !over(was)) {
            return;
        }
        self.stand(HWND_TOPMOST);
    }

    /// Whether it is under every other window now: kept on the desktop, not
    /// lifted, not taking the keys.
    fn low(&self) -> bool {
        self.on_desktop.get() && !self.lifted.get() && !self.keyed.get()
    }

    /// Kept on the desktop (`true`): under every other window, just above
    /// the desktop's own (so that the desktop shown, its icons and all, it
    /// shows too); else above them all, as it was made.
    pub fn set_on_desktop(&self, on_desktop: bool) {
        self.on_desktop.set(on_desktop);
        if self.low() {
            self.sink();
        } else {
            self.yield_to(self.under.get());
        }
    }

    /// Above them all for now (`true`: while it is moved or sized by hand,
    /// to be seen), the panel too, or back where it is kept (under the panel again, kept under it).
    pub fn lift(&self, lifted: bool) {
        if self.lifted.replace(lifted) != lifted {
            let mut held = LIFTED.lock().unwrap();
            held.retain(|&window| window != self.hwnd.0 as isize);
            if lifted {
                held.push(self.hwnd.0 as isize);
            }
            drop(held);
            self.stand_as_kept();
            if !lifted && !self.low() {
                self.came_to_top();
            }
        }
    }

    /// Where it is kept now, it kept on the desktop: under the others where it is low (see `low`), else above them.
    fn stand_as_kept(&self) {
        if !self.on_desktop.get() {
            return;
        }
        if self.low() {
            self.sink();
        } else {
            self.yield_to(self.under.get());
        }
    }

    /// Kept on the desktop: put just above the desktop's own window, wherever
    /// that is among the others (shown with Win+D, it comes in front of
    /// them; see `widget::window_changed`). Nothing done where it is there.
    pub fn sink(&self) {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_HWNDPREV, HWND_BOTTOM};
        if !self.low() {
            return;
        }
        let flags = SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE;
        unsafe {
            // Out of the topmost windows first.
            if above_all(self.hwnd) {
                let _ = SetWindowPos(self.hwnd, Some(HWND_NOTOPMOST), 0, 0, 0, 0, flags);
            }
            let after = match desktop_window() {
                Some(desktop) => match GetWindow(desktop, GW_HWNDPREV) {
                    // There already.
                    Ok(above) if above == self.hwnd => return,
                    // Below the window just above the desktop's: between them.
                    Ok(above) if !above_all(above) => above,
                    // The desktop in front of every ordinary window: in
                    // front of them too.
                    _ => HWND_TOP,
                },
                // No desktop (Explorer not running): under all.
                None => HWND_BOTTOM,
            };
            let _ = SetWindowPos(self.hwnd, Some(after), 0, 0, 0, 0, flags);
        }
    }

    /// Shows no pointer over it (`none`), or the arrow, from the pointer's next move over it on, and at once where
    /// it is over it (`over`): told elsewhere, the pointer over another window would come and go.
    pub fn point_none(&self, none: bool, over: bool) {
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, if none { NO_POINTER } else { 0 });
            if over {
                SetCursor(if none { None } else { LoadCursorW(None, IDC_ARROW).ok() });
            }
        }
    }

    /// Brings it to the front with the keyboard's focus (one made `activating`, as the user just asked for it).
    pub fn focus(&self) {
        unsafe {
            let _ = windows::Win32::UI::WindowsAndMessaging::SetForegroundWindow(self.hwnd);
            let _ = windows::Win32::UI::Input::KeyboardAndMouse::SetFocus(Some(self.hwnd));
        }
    }

    /// Taking the keys (`on`: brought to the front with the keyboard's focus, clicks on it leaving them there), or
    /// never taking the focus again, as it was made (see `keys`). Kept on the desktop, it is above the others while it
    /// takes them (as while it is moved: see `lift`), back under them after.
    pub fn take_keys(&self, on: bool) {
        self.let_take_keys(on);
        if on {
            self.focus();
            // (Brought to the front with the keys, it gives way still.)
            if self.yielding() {
                self.stand(HWND_TOPMOST);
            }
            super::plate::keep_over();
        }
    }

    /// Let take the focus or not (see `take_keys`), and standing so, but not brought to the front.
    fn let_take_keys(&self, on: bool) {
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE) as u32;
            let style = if on { style & !WS_EX_NOACTIVATE.0 } else { style | WS_EX_NOACTIVATE.0 };
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style as isize);
        }
        if self.keyed.replace(on) != on {
            self.stand_as_kept();
        }
    }

    /// The pointer's shape over the window from here on: `shape`, one of the system's (IDC_*). Shown at once, but where
    /// another window of its thread holds the mouse (a menu opened over it): the pointer is that one's, whose shape
    /// Windows would not ask for again.
    pub fn point(&self, shape: PCWSTR) {
        let holds = unsafe { windows::Win32::UI::Input::KeyboardAndMouse::GetCapture() };
        unsafe {
            SetWindowLongPtrW(self.hwnd, GWLP_USERDATA, shape.0 as isize);
            if holds.is_invalid() || holds == self.hwnd {
                SetCursor(LoadCursorW(None, shape).ok());
            }
        }
    }

    /// The mouse its own, its pointer in the shape it has over it (the arrow, till told another: see `point`). (Windows
    /// asks no window for the pointer's shape while one holds the mouse: taken alone, it kept the shape it had over what
    /// held it before, a picker's ruler's two arrows over the card it was opened from.)
    pub fn hold_mouse(&self) {
        let shape = unsafe { GetWindowLongPtrW(self.hwnd, GWLP_USERDATA) };
        let shape = if shape == 0 || shape == NO_POINTER { IDC_ARROW } else { PCWSTR(shape as *const u16) };
        unsafe {
            windows::Win32::UI::Input::KeyboardAndMouse::SetCapture(self.hwnd);
            SetCursor(LoadCursorW(None, shape).ok());
        }
    }

    /// Gone for good (one made for nothing: its content could not be).
    /// Destroys it (as letting go of it does: see `Drop`).
    pub fn destroy(self) {}

    pub fn hide(&self) {
        unsafe {
            let _ = ShowWindow(self.hwnd, SW_HIDE);
        }
        super::tip::went(self.hwnd);
        super::hover_card::went(self.hwnd);
    }

    /// Whether it lets clicks through now (see `set_click_through`).
    pub fn lets_clicks_through(&self) -> bool {
        self.click_through
    }

    /// Lets clicks through to whatever is underneath, or takes them. Only
    /// a layered window lets them through to another program's: one made
    /// without the style has it for as long as it does (given no layer
    /// attributes, it keeps the backdrop the compositor draws into it).
    pub fn set_click_through(&mut self, through: bool) {
        if self.click_through == through {
            return;
        }
        self.click_through = through;
        unsafe {
            let style = GetWindowLongPtrW(self.hwnd, GWL_EXSTYLE);
            let styles = if self.layered { WS_EX_TRANSPARENT.0 } else { WS_EX_TRANSPARENT.0 | WS_EX_LAYERED.0 } as isize;
            let style = if through { style | styles } else { style & !styles };
            SetWindowLongPtrW(self.hwnd, GWL_EXSTYLE, style);
            let _ = SetWindowPos(self.hwnd, None, 0, 0, 0, 0, SWP_NOACTIVATE | SWP_NOMOVE | SWP_NOSIZE | SWP_NOZORDER | SWP_FRAMECHANGED);
        }
    }
}

/// The desktop's own window: the one holding its icons (Progman, or the
/// WorkerW Explorer puts them in behind an animated wallpaper).
pub fn desktop_window() -> Option<HWND> {
    use windows::Win32::UI::WindowsAndMessaging::FindWindowExW;
    let icons = |window: HWND| unsafe { FindWindowExW(Some(window), None, w!("SHELLDLL_DefView"), PCWSTR::null()) }.is_ok_and(|view| !view.is_invalid());
    let progman = unsafe { FindWindowExW(None, None, w!("Progman"), PCWSTR::null()) }.ok().filter(|w| !w.is_invalid());
    if let Some(progman) = progman.filter(|w| icons(*w)) {
        return Some(progman);
    }
    let mut worker = None;
    loop {
        worker = unsafe { FindWindowExW(None, worker, w!("WorkerW"), PCWSTR::null()) }.ok().filter(|w| !w.is_invalid());
        match worker {
            Some(w) if icons(w) => return Some(w),
            Some(_) => continue,
            None => return progman,
        }
    }
}

/// For tests: held by each that shows windows on the screen and asks which takes the pointer where. One at a time, in
/// this test process and in any other running beside it (the screen is theirs together): two side by side put their
/// windows where the other's are, and each found the other's over its own.
#[cfg(test)]
pub fn pointed_still() -> Pointed {
    use windows::Win32::System::Threading::{CreateMutexW, WaitForSingleObject, INFINITE};
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    let here = ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    let held = unsafe { CreateMutexW(None, false, windows::core::w!("Local\\Glance.Tests.Pointed")) }.expect("the tests' screen lock");
    // (Taken, or let go of by a test process that ended holding it.)
    let _ = unsafe { WaitForSingleObject(held, INFINITE) };
    Pointed { _here: here, held }
}

/// For tests: the screen held for one test that asks which window takes the pointer where (see `pointed_still`).
#[cfg(test)]
pub struct Pointed {
    _here: std::sync::MutexGuard<'static, ()>,
    held: windows::Win32::Foundation::HANDLE,
}

#[cfg(test)]
impl Drop for Pointed {
    fn drop(&mut self) {
        unsafe {
            let _ = windows::Win32::System::Threading::ReleaseMutex(self.held);
            let _ = windows::Win32::Foundation::CloseHandle(self.held);
        }
    }
}

/// Whether another window is over `window` where the pointer is at `at` (screen px): the one the pointer meets there is
/// another, above `window`. Not where the pointer meets `window`, or passes through it to one under it (where it lets
/// clicks through, or takes the pointer only within part of it). What `window` shows under a window over it is not
/// pointed at: the tray's hidden icons opened over a widget had the pointer on them rest on the widget's output's
/// name under them, and the sound's page opened, closing them.
pub fn covered_at(window: HWND, at: POINT) -> bool {
    use windows::Win32::UI::WindowsAndMessaging::{GetAncestor, GetWindow, WindowFromPoint, GA_ROOT, GW_HWNDPREV};
    let under = unsafe { GetAncestor(WindowFromPoint(at), GA_ROOT) };
    if under.is_invalid() || under == window {
        return false;
    }
    let mut above = unsafe { GetWindow(window, GW_HWNDPREV) }.ok();
    while let Some(one) = above {
        if one == under {
            return true;
        }
        above = unsafe { GetWindow(one, GW_HWNDPREV) }.ok();
    }
    false
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A window is covered where another is over it that the pointer meets there, not where the pointer meets it, nor
    /// where the one over it lets the pointer through to it: as the tray's hidden icons over a widget are, and are not.
    #[test]
    fn a_window_is_covered_only_where_the_pointer_meets_another_over_it() {
        let _pointed = pointed_still();
        let (under, over) = (Window::new().unwrap(), Window::new().unwrap());
        under.place(RECT { left: 300, top: 300, right: 500, bottom: 400 });
        over.place(RECT { left: 300, top: 300, right: 500, bottom: 500 });
        under.show();
        over.show();
        over.take_pointer_within(Some(RECT { left: 300, top: 380, right: 500, bottom: 500 }));
        let covered = |window: &Window, x: i32, y: i32| covered_at(window.hwnd, POINT { x, y });
        let seen = (covered(&under, 400, 390), covered(&under, 400, 340), covered(&over, 400, 390));
        over.take_pointer_within(None);
        let all = covered(&under, 400, 340);
        over.destroy();
        under.destroy();
        assert_eq!(seen, (true, false, false), "covered where the one over it takes the pointer, not where it lets it through, and never by itself");
        assert!(all, "covered all over once the one over it takes the pointer all over");
    }

    /// A window taking the pointer only within an area of it lets this thread's window under it take it elsewhere: the
    /// pointer there is that window's, as if the one over it were not there, and within the area its own. Let take it
    /// all over again, it does.
    #[test]
    fn a_window_takes_the_pointer_only_where_it_is_told() {
        let _pointed = pointed_still();
        use windows::Win32::UI::WindowsAndMessaging::WindowFromPoint;
        let (under, over) = (Window::new().unwrap(), Window::new().unwrap());
        under.place(RECT { left: 300, top: 300, right: 500, bottom: 400 });
        over.place(RECT { left: 300, top: 300, right: 500, bottom: 500 });
        under.show();
        over.show();
        over.take_pointer_within(Some(RECT { left: 300, top: 380, right: 500, bottom: 500 }));
        let at = |x: i32, y: i32| unsafe { WindowFromPoint(POINT { x, y }) };
        let (room, sheet) = (at(400, 340), at(400, 450));
        over.take_pointer_within(None);
        let all = at(400, 340);
        let windows = (under.hwnd, over.hwnd);
        over.destroy();
        under.destroy();
        assert_eq!(room, windows.0, "the pointer over its room not the window under it's");
        assert_eq!(sheet, windows.1, "the pointer within its area not its own");
        assert_eq!(all, windows.1, "let take it all over, it does not");
    }

    /// Asked to close as a window is (Alt+F4), it is not destroyed: its thread is told instead.
    #[test]
    fn a_window_asked_to_close_is_not_destroyed_but_told() {
        use windows::Win32::UI::WindowsAndMessaging::{IsWindow, PeekMessageW, SendMessageW, MSG, PM_REMOVE};
        let window = Window::new().unwrap();
        unsafe { SendMessageW(window.hwnd, WM_CLOSE, None, None) };
        assert!(unsafe { IsWindow(Some(window.hwnd)) }.as_bool());
        let mut message = MSG::default();
        assert!(unsafe { PeekMessageW(&mut message, Some(window.hwnd), CLOSE_ASKED, CLOSE_ASKED, PM_REMOVE) }.as_bool());
    }

    /// A window letting go of the capture it took leaves it with another window of its thread that has taken it since
    /// (a menu opened over the panel as the bar's thumb was held): let go of all the same, the menu, told it lost it,
    /// closed as it opened. Its own it lets go of.
    #[test]
    fn a_window_lets_go_only_of_the_capture_it_holds() {
        use windows::Win32::UI::Input::KeyboardAndMouse::{GetCapture, SetCapture};
        let (panel, menu) = (Window::new().unwrap(), Window::new().unwrap());
        unsafe { SetCapture(panel.hwnd) };
        assert_eq!(unsafe { GetCapture() }, panel.hwnd, "the capture not taken");
        unsafe { SetCapture(menu.hwnd) };
        let_go_of_capture(panel.hwnd);
        let kept = unsafe { GetCapture() } == menu.hwnd;
        let_go_of_capture(menu.hwnd);
        let gone = unsafe { GetCapture() }.is_invalid();
        menu.destroy();
        panel.destroy();
        assert!(kept, "the capture another window took since let go of");
        assert!(gone, "a window's own capture kept");
    }

    /// The pointer over a menu that holds the mouse keeps the menu's shape, whatever a window under it is told to show,
    /// and has that window's once the mouse is let go of.
    #[test]
    fn a_window_leaves_the_pointer_to_the_one_that_holds_the_mouse() {
        use windows::Win32::UI::WindowsAndMessaging::{GetCursor, IDC_SIZEWE};
        let shape = |shape| unsafe { LoadCursorW(None, shape) }.unwrap();
        let (panel, menu) = (Window::new().unwrap(), Window::new().unwrap());
        menu.hold_mouse();
        panel.point(IDC_SIZEWE);
        let held = unsafe { GetCursor() };
        let_go_of_capture(menu.hwnd);
        panel.point(IDC_SIZEWE);
        let after = unsafe { GetCursor() };
        menu.destroy();
        panel.destroy();
        assert_eq!((held, after), (shape(IDC_ARROW), shape(IDC_SIZEWE)));
    }

    /// A window taking the keys takes the focus as it is clicked (its style no longer asks never to), and once it gives
    /// them back never again. Kept on the desktop, it stands above the others meanwhile, under them again after. (Not
    /// brought to the front here: that would take the front from whatever has it as the tests run.)
    #[test]
    fn a_window_taking_the_keys_takes_the_focus_while_it_does() {
        let window = Window::new().unwrap();
        let never = || unsafe { GetWindowLongPtrW(window.hwnd, GWL_EXSTYLE) } as u32 & WS_EX_NOACTIVATE.0 != 0;
        let clicked = || unsafe { procedure(window.hwnd, WM_MOUSEACTIVATE, WPARAM(0), LPARAM(0)) }.0 as u32;
        assert!(never());
        assert_eq!(clicked(), MA_NOACTIVATE);
        window.set_on_desktop(true);
        assert!(window.low());
        window.let_take_keys(true);
        assert!(!never());
        assert_eq!(clicked(), windows::Win32::UI::WindowsAndMessaging::MA_ACTIVATE);
        assert!(!window.low());
        window.let_take_keys(false);
        assert!(never());
        assert_eq!(clicked(), MA_NOACTIVATE);
        assert!(window.low());
    }

    /// A window kept under the panel, lifted into the hand, leaves the panel where it is (the panel is not told to come
    /// over it), and is over the panel come to the top even so: as one pulled off the panel is, which came to the top
    /// before it was lifted, made and given way to first, and the panel came over it as told. Let go, the panel is told
    /// and comes over it again. (One test: what the panel is told is counted for the whole process.)
    #[test]
    fn a_window_in_hand_is_over_the_panel_till_it_is_let_go() {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_HWNDPREV};
        // Whether `upper` is above `lower` among the windows.
        let above = |upper: HWND, lower: HWND| {
            let mut at = lower;
            while let Ok(prev) = unsafe { GetWindow(at, GW_HWNDPREV) }.map_err(|_| ()).and_then(|prev| if prev.is_invalid() { Err(()) } else { Ok(prev) }) {
                if prev == upper {
                    return true;
                }
                at = prev;
            }
            false
        };
        let (panel, widget) = (Window::new().unwrap(), Window::new().unwrap());
        widget.under_the_panel();
        widget.yield_to(None);
        let before = on_top();
        widget.lift(true);
        widget.raise();
        widget.show();
        let told = on_top();
        panel.stand_again();
        let held = above(widget.hwnd, panel.hwnd);
        widget.lift(false);
        let let_go = on_top();
        panel.stand_again();
        let under = above(panel.hwnd, widget.hwnd);
        widget.destroy();
        panel.destroy();
        assert_eq!(told, before);
        assert!(held);
        assert_eq!(let_go, before + 1);
        assert!(under);
    }

    /// Giving way no more, the window it gave way to gone, it stays under what came over it since (a name being written
    /// in, asked for by a menu's choice, came over the panel, and the panel over it as the menu went); that one still
    /// over it (pressed, to be used over the settings in front), it comes over.
    #[test]
    fn given_way_to_no_more_it_stays_under_what_came_over_it() {
        use windows::Win32::UI::WindowsAndMessaging::{GetWindow, GW_HWNDNEXT};
        let under = |lower: HWND, upper: HWND| {
            let mut at = upper;
            while let Ok(next) = unsafe { GetWindow(at, GW_HWNDNEXT) } {
                if next.is_invalid() {
                    break;
                }
                if next == lower {
                    return true;
                }
                at = next;
            }
            false
        };
        let (panel, menu, naming) = (Window::new().unwrap(), Window::new().unwrap(), Window::new().unwrap());
        panel.stand_again();
        menu.show();
        panel.yield_to(Some(menu.hwnd));
        let below = under(panel.hwnd, menu.hwnd);
        naming.show();
        menu.hide();
        panel.yield_to(None);
        let stays = under(panel.hwnd, naming.hwnd);
        menu.show();
        panel.yield_to(Some(menu.hwnd));
        panel.yield_to(None);
        let over = under(menu.hwnd, panel.hwnd);
        for window in [panel, menu, naming] {
            window.destroy();
        }
        assert!(below);
        assert!(stays);
        assert!(over);
    }

    /// A window giving way to one gone since (a menu, closed by its choice, which opens the panel before it is told
    /// to give way no more) is placed where it is asked to be all the same, above all.
    #[test]
    fn a_window_giving_way_to_one_gone_is_placed_all_the_same() {
        use windows::Win32::UI::WindowsAndMessaging::GetWindowRect;
        let (panel, menu) = (Window::new().unwrap(), Window::new().unwrap());
        menu.show();
        panel.yield_to(Some(menu.hwnd));
        menu.destroy();
        let rect = RECT { left: 200, top: 150, right: 520, bottom: 430 };
        panel.place(rect);
        let mut placed = RECT::default();
        let _ = unsafe { GetWindowRect(panel.hwnd, &mut placed) };
        let topmost = above_all(panel.hwnd);
        panel.destroy();
        assert_eq!((placed.left, placed.top, placed.right, placed.bottom), (rect.left, rect.top, rect.right, rect.bottom));
        assert!(topmost);
    }
}
