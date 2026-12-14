//! A word under the pointer on what it is over: a small plate in a window
//! of its own, one for this thread, that every click passes through.

use std::cell::RefCell;
use std::rc::Rc;

use std::cell::Cell;

use windows::Win32::Foundation::{HWND, POINT, RECT};
use windows::Win32::Graphics::Gdi::{GetMonitorInfoW, MonitorFromPoint, MONITORINFO, MONITOR_DEFAULTTONEAREST};
use windows::Win32::UI::HiDpi::{GetDpiForMonitor, MDT_EFFECTIVE_DPI};

use super::canvas::{Align, Canvas, Color, Family, Fill, Font};
use super::gfx::{self, Gfx, Surface};
use super::life::{Lives, Showing};
use super::window::Window;

struct Tip {
    window: Window,
    /// The device it draws with, and its surface on it.
    gfx: Rc<Gfx>,
    surface: Option<Surface>,
    /// Counted as shown on its device while it is (see `life`).
    showing: Option<Showing>,
    /// What it says where (empty: away), not drawn again for the same.
    said: (String, RECT),
    /// How it is drawn (see `Drawing`), and since when it has been coming in (none: in), shown where it was not.
    drawing: Option<Drawing>,
    came: Option<std::time::Instant>,
}

/// How a tip is drawn: its words (on one line or wrapped), its plate's size (DIPs), its size in pixels and how many
/// a DIP is, light or dark.
#[derive(Clone)]
struct Drawing {
    said: String,
    one_line: bool,
    plate: (f32, f32),
    pixels: (u32, u32),
    scale: f32,
    dark: bool,
}

/// The timer a tip's window is sent each frame of the screen while it comes in (see `motion::frames`): handled by
/// the window's own procedure (see `window`).
pub const FRAME: usize = 0x5449;

/// The tip of this thread a frame on as it comes in: drawn as clear as it is now, its frames ended once it is in. (A
/// frame told before it was hidden, come after: nothing, its surface not made again for a tip away.)
pub fn coming_on() {
    TIP.with(|kept| {
        if let Some(tip) = kept.borrow_mut().as_mut().filter(|tip| tip.came.is_some()) {
            tip.draw();
        }
    });
}

impl Tip {
    /// Drawn as `drawing` says, as clear as it is coming in (as a small thing comes: faded in over `motion::QUICK`).
    /// Whether it could be.
    fn draw(&mut self) -> bool {
        let Some(drawing) = self.drawing.clone() else { return false };
        let reduced = super::motion::reduced();
        let long = if reduced { super::motion::REDUCED } else { super::motion::QUICK };
        let seen = self.came.map_or(1.0, |came| {
            let t = came.elapsed().as_secs_f32() / long.as_secs_f32();
            if reduced { super::motion::LINEAR.at(t) } else { super::motion::ENTER.at(t) }
        });
        if seen >= 1.0 {
            self.came = None;
            super::motion::frames::none(self.window.hwnd, FRAME);
        } else {
            super::motion::frames::every(self.window.hwnd, FRAME);
        }
        let surface = match self.surface.take() {
            Some(surface) => Ok(surface),
            None => Surface::new(&self.gfx, self.window.hwnd),
        };
        let Ok(mut surface) = surface else { return false };
        self.shown();
        let (plate, rim, ink) = colours(drawing.dark);
        let font = Font::new(Family::Segoe, 12.0, 400.0);
        let (wide, tall) = drawing.plate;
        let said = &drawing.said;
        let drawn = surface.draw(&self.gfx, drawing.pixels, drawing.scale, |frame| {
            if seen < 1.0 {
                frame.fade(seen);
            }
            frame.fill_rounded(plate, 0.0, 0.0, wide, tall, 6.0);
            frame.stroke_rounded(Fill::Solid(rim), 0.0, 0.0, wide, tall, 6.0, 1.0);
            if drawing.one_line {
                let (ink_top, ink_bottom) = frame.ink(said, font);
                frame.text(said, font, ink, PAD, tall / 2.0 - (ink_top + ink_bottom) / 2.0, wide - 2.0 * PAD + 2.0, Align::Start);
            } else {
                frame.text_wrapped(said, font, ink, PAD, (TALL - font.size * 1.3) / 2.0, wide - 2.0 * PAD);
            }
            if seen < 1.0 {
                frame.unfade();
            }
        });
        // (The device gone, its surface is made anew on the next.)
        if let Err(error) = &drawn {
            if !gfx::failed("tip", &self.gfx, Some(error)) {
                self.surface = Some(surface);
            }
            return false;
        }
        self.surface = Some(surface);
        true
    }
}

impl Lives for Tip {
    fn device(&self) -> &Rc<Gfx> {
        &self.gfx
    }

    fn showing(&mut self) -> &mut Option<Showing> {
        &mut self.showing
    }

    /// What its surface holds.
    fn let_go_of_shown(&mut self) {
        if let Some(surface) = &mut self.surface {
            surface.release(&self.gfx);
        }
    }

    /// Its surface.
    fn let_go_of_kept(&mut self) {
        self.surface = None;
    }
}

thread_local! {
    static TIP: RefCell<Option<Tip>> = const { RefCell::new(None) };
    /// The window whose part the tip speaks of: hidden or gone, the tip goes with it (see `went`). Kept apart from
    /// the tip, which is borrowed as its own window hides.
    static OWNER: Cell<HWND> = const { Cell::new(HWND(std::ptr::null_mut())) };
}

/// Its plate (whole: what is behind it would show through it sharp), its edge and its words, light or `dark`.
fn colours(dark: bool) -> (Color, Color, Color) {
    if dark {
        (Color::hex(0x2B2B2B, 1.0), Color::hex(0xFFFFFF, 0.16), Color::hex(0xFFFFFF, 0.92))
    } else {
        (Color::hex(0xF9F9F9, 1.0), Color::hex(0x000000, 0.14), Color::hex(0x1A1A1A, 1.0))
    }
}

/// How far from what it speaks of it shows, its height, and the room beside its words (DIPs).
const UNDER: f32 = 8.0;
const TALL: f32 = 28.0;
const PAD: f32 = 10.0;
/// How wide its words go before they are put on more lines, and how tall they go at most, the rest left off (DIPs).
const WIDEST: f32 = 360.0;
const TALLEST: f32 = 150.0;

/// As much of `text` as `TALLEST` holds on lines `WIDEST` across (its padding off), and "…" where some is left off:
/// the most of its characters that fit (found by halving).
fn held(gfx: &Gfx, text: &str, font: Font) -> String {
    let across = WIDEST - 2.0 * PAD;
    let room = TALLEST - (TALL - font.size * 1.3);
    if gfx.wrapped_height(text, font, across) <= room {
        return text.to_string();
    }
    let chars: Vec<char> = text.chars().collect();
    let cut = |count: usize| chars[..count].iter().collect::<String>().trim_end().to_string() + "…";
    let (mut fits, mut over) = (0, chars.len());
    while over - fits > 1 {
        let middle = (fits + over) / 2;
        if gfx.wrapped_height(&cut(middle), font, across) <= room { fits = middle } else { over = middle }
    }
    cut(fits)
}

/// A window of this thread hidden or destroyed (told by `Window`, which every window of Glance's is): the one the tip
/// speaks of, whatever took it away (a widget closed, a note taken off the desktop, the panel put away as the pointer
/// was on it), the tip goes with it, not only as the pointer leaves.
pub fn went(hwnd: HWND) {
    if OWNER.get() == hwnd {
        hide();
    }
}

/// A tip's window: let pointers through, and never part of what is behind a glass of Glance's, as it says something
/// of what it is over. (A widget pressed comes over it a while; taken in then, it stayed in the widget's glass,
/// blurred, a pale box, after it was over the widget again.)
fn made() -> windows::core::Result<Window> {
    let mut window = Window::new()?;
    window.set_click_through(true);
    crate::ui::scene::leave_out(window.hwnd, true);
    Ok(window)
}

/// Says `text` under `about` (what it speaks of, where that is on the
/// screen), its middle under its middle, on its screen, till `hide` or till
/// `owner` (the window `about` is a part of) is hidden or destroyed: always
/// as far from it, wherever on it the pointer is.
pub fn show(owner: HWND, text: &str, about: RECT, dark: bool) {
    show_clear(owner, text, about, None, dark);
}

/// As `show`, kept clear of `clear` (what shows beside `about`, a widget's pill under it: see `widget::Widget::pill`):
/// where it would cover that under `about`, under that instead.
pub fn show_clear(owner: HWND, text: &str, about: RECT, clear: Option<RECT>, dark: bool) {
    let at = POINT { x: (about.left + about.right) / 2, y: (about.top + about.bottom) / 2 };
    // (On the device for the screen it shows on: see `gfx::on_screen`.)
    let Ok(gfx) = gfx::for_area(about) else { return };
    TIP.with(|kept| {
        let mut kept = kept.borrow_mut();
        if kept.is_none() {
            let Ok(window) = made() else { return };
            *kept = Some(Tip { window, gfx: gfx.clone(), surface: None, showing: None, said: (String::new(), RECT::default()), drawing: None, came: None });
        }
        let tip = kept.as_mut().unwrap();
        OWNER.set(owner);
        // (What it drew with on another device goes with it: see `life`.)
        if !Rc::ptr_eq(&tip.gfx, &gfx) {
            tip.gone();
            tip.gfx = gfx.clone();
        }
        // Its screen, and how many pixels a DIP is there.
        let monitor = unsafe { MonitorFromPoint(at, MONITOR_DEFAULTTONEAREST) };
        let mut info = MONITORINFO { cbSize: size_of::<MONITORINFO>() as u32, ..Default::default() };
        let (mut dpi, mut unused) = (96, 96);
        unsafe {
            let _ = GetMonitorInfoW(monitor, &mut info);
            let _ = GetDpiForMonitor(monitor, MDT_EFFECTIVE_DPI, &mut dpi, &mut unused);
        }
        let (scale, screen) = (dpi as f32 / 96.0, info.rcMonitor);
        let font = Font::new(Family::Segoe, 12.0, 400.0);
        // On one line where it fits; else on as many as it takes `WIDEST` across, as many as `TALLEST` holds, what is
        // past them left off.
        let one_line = gfx.measure(text, font) <= WIDEST - 2.0 * PAD;
        let said = if one_line { text.to_string() } else { held(&gfx, text, font) };
        let (wide, tall) = if one_line { (gfx.measure(text, font) + 2.0 * PAD, TALL) } else { (WIDEST, gfx.wrapped_height(&said, font, WIDEST - 2.0 * PAD) + 2.0 * (TALL - font.size * 1.3) / 2.0) };
        let (width, height) = ((wide * scale).ceil() as i32, (tall * scale).ceil() as i32);
        // Under it, its middle on its middle; all of it on the screen; over it where there is no room under.
        let left = (at.x - width / 2).min(screen.right - width).max(screen.left);
        let mut under = about.bottom + (UNDER * scale) as i32;
        if let Some(clear) = clear.filter(|clear| left < clear.right && left + width > clear.left && under < clear.bottom && under + height > clear.top) {
            under = clear.bottom + (UNDER * scale) as i32;
        }
        let top = if under + height > screen.bottom { about.top - (UNDER * scale) as i32 - height } else { under };
        let rect = RECT { left, top, right: left + width, bottom: top + height };
        if tip.said.0 == said && tip.said.1 == rect {
            return;
        }
        // (Coming in where it was away; one saying something else in its place, at once.)
        if tip.said.0.is_empty() {
            tip.came = Some(std::time::Instant::now());
        }
        tip.drawing = Some(Drawing { said: said.clone(), one_line, plate: (wide, tall), pixels: (width as u32, height as u32), scale, dark });
        if !tip.draw() {
            return;
        }
        tip.window.place(rect);
        tip.window.show();
        tip.said = (said, rect);
    });
}

/// Puts it over the windows again, while it says something: what it speaks
/// of puts itself above all each time it is drawn.
pub fn above() {
    TIP.with(|kept| {
        if let Some(tip) = kept.borrow().as_ref().filter(|tip| !tip.said.0.is_empty()) {
            tip.window.show();
        }
    });
}

/// The screens changed: a tip saying nothing on a device no screen would be drawn for any longer (see `gfx::needed`: a
/// laptop's discrete card, its screen unplugged) let go of with all it draws with, and made again as one is next shown
/// (as the first is), so that it keeps no card awake.
pub fn screens_changed() {
    let gone = TIP.with(|kept| kept.borrow_mut().take_if(|tip| tip.said.0.is_empty() && !gfx::needed(&tip.gfx)));
    drop(gone);
}

/// Says nothing more.
pub fn hide() {
    TIP.with(|kept| {
        if let Some(tip) = kept.borrow_mut().as_mut().filter(|tip| !tip.said.0.is_empty()) {
            // (What it showed let go of first: kept, it showed it where it was next shown, for a frame, before what it
            // said there came.)
            if let Some(surface) = &mut tip.surface {
                surface.release(&tip.gfx);
            }
            tip.came = None;
            super::motion::frames::none(tip.window.hwnd, FRAME);
            tip.window.hide();
            tip.said.0.clear();
            tip.hidden();
        }
    });
}

#[cfg(test)]
mod tests {
    use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible};

    /// The screens changed, a tip saying nothing on a device no screen would be drawn for any longer (a laptop's
    /// discrete card, its screen unplugged) is let go of, and that device can be: kept, it kept the card awake. One on
    /// a device a screen needs stays, to show again at once.
    #[test]
    fn a_tip_saying_nothing_lets_go_of_a_card_no_screen_needs() {
        /// A tip left to the test's thread as it ends (the test failed) is not taken down with it: that waits on a
        /// desktop that is gone.
        struct Left;
        impl Drop for Left {
            fn drop(&mut self) {
                super::TIP.with(|kept| std::mem::forget(kept.borrow_mut().take()));
            }
        }
        let _device = crate::ui::gfx::held().unwrap();
        let _left = Left;
        let kept = |gfx: std::rc::Rc<crate::ui::gfx::Gfx>| {
            let window = crate::ui::window::Window::new().expect("a window");
            let tip = super::Tip { window, gfx, surface: None, showing: None, said: (String::new(), windows::Win32::Foundation::RECT::default()), drawing: None, came: None };
            super::TIP.with(|kept| *kept.borrow_mut() = Some(tip));
        };
        kept(crate::ui::gfx::for_main_screen().expect("graphics"));
        super::screens_changed();
        assert!(super::TIP.with(|tip| tip.borrow().is_some()), "a tip on a device a screen needs let go of");
        let held = crate::ui::gfx::in_software();
        let stray = std::rc::Rc::downgrade(&held);
        kept(held);
        super::screens_changed();
        crate::ui::gfx::let_go_of_strays();
        assert!(super::TIP.with(|tip| tip.borrow().is_none()), "a tip saying nothing on a device no screen needs kept");
        assert!(stray.upgrade().is_none(), "a device no screen needs kept");
    }

    /// A tip's window is never part of what is behind a glass of Glance's (a widget pressed came over it a while, took
    /// it in, and kept it in its glass, a pale box); a window gone is left out no longer, its handle another's to be.
    #[test]
    fn a_tip_is_never_behind_a_glass() {
        struct Left;
        impl Drop for Left {
            fn drop(&mut self) {
                super::TIP.with(|kept| std::mem::forget(kept.borrow_mut().take()));
            }
        }
        let _device = crate::ui::gfx::held().unwrap();
        let _left = Left;
        // (Made as `show` makes it, not shown: nothing comes up on the desktop.)
        let window = super::made().expect("a window");
        let hwnd = window.hwnd;
        assert!(crate::ui::scene::left_out(hwnd), "a tip is part of what is behind a glass");
        drop(window);
        assert!(!crate::ui::scene::left_out(hwnd), "a window gone is still left out");
    }

    /// Nothing behind a tip shows through it.
    #[test]
    fn nothing_shows_through_a_tip() {
        assert_eq!([super::colours(false).0.a, super::colours(true).0.a], [1.0, 1.0]);
    }

    /// Words too many for a tip: as many as fit its tallest on its widest lines, "…" after them; a name that fits on
    /// its lines whole, whole.
    #[test]
    fn a_long_tip_is_cut_to_its_room() {
        let _device = crate::ui::gfx::held().unwrap();
        let gfx = crate::ui::gfx::Gfx::new().expect("graphics");
        let font = super::Font::new(super::Family::Segoe, 12.0, 400.0);
        let long = "先看一下安装脚本的用法，再备份设置： Ran 1 shell command 用正式版配置编译 0.4，同时备份设置： ".repeat(12);
        let held = super::held(&gfx, &long, font);
        assert!(held.ends_with('…') && held.chars().count() < long.chars().count());
        assert!(gfx.wrapped_height(&held, font, super::WIDEST - 2.0 * super::PAD) <= super::TALLEST - (super::TALL - font.size * 1.3));
        let name = "Bliss_v2.1.1_(Chocapic13_Shaders_edit_with_a_long_tail_of_words).zip";
        assert_eq!(super::held(&gfx, name, font), name);
    }

    /// On a desktop: the tip comes where it is asked for, and goes.
    #[test]
    #[ignore = "puts a tip up on this PC's desktop"]
    fn shows_and_hides() {
        super::show(windows::Win32::Foundation::HWND::default(), "鼠标穿透已开启，点一下关闭", windows::Win32::Foundation::RECT { left: 590, top: 390, right: 610, bottom: 410 }, true);
        let window = super::TIP.with(|kept| kept.borrow().as_ref().map(|tip| tip.window.hwnd)).expect("no tip was made");
        let mut rect = Default::default();
        unsafe { GetWindowRect(window, &mut rect).unwrap() };
        println!("tip at {rect:?}");
        assert!(unsafe { IsWindowVisible(window) }.as_bool() && rect.right - rect.left > 100 && rect.top > 400);
        assert!(crate::ui::scene::left_out(window), "a tip is part of what is behind a glass of Glance's");
        std::thread::sleep(std::time::Duration::from_secs(2));
        super::hide();
        assert!(!unsafe { IsWindowVisible(window) }.as_bool());
        // (Its window and device are not taken down with the test's thread: that waits on a desktop that is gone.)
        super::TIP.with(|kept| std::mem::forget(kept.borrow_mut().take()));
    }

    /// On a desktop: the window a tip speaks of hidden, or destroyed, without the pointer leaving what it said it of
    /// (a widget closed from its menu, the panel put away), the tip goes with it. Another of the thread's windows
    /// hidden, it stays.
    #[test]
    #[ignore = "puts a tip and windows up on this PC's desktop"]
    fn goes_with_its_window() {
        use crate::ui::window::Window;
        let about = windows::Win32::Foundation::RECT { left: 590, top: 390, right: 610, bottom: 410 };
        let (owner, other) = (Window::new().expect("a window"), Window::new().expect("a window"));
        owner.show();
        other.show();
        super::show(owner.hwnd, "关闭", about, true);
        let tip = super::TIP.with(|kept| kept.borrow().as_ref().map(|tip| tip.window.hwnd)).expect("no tip was made");
        let shown = || unsafe { IsWindowVisible(tip) }.as_bool();
        other.hide();
        let other_hidden = shown();
        owner.hide();
        let owner_hidden = shown();
        owner.show();
        super::show(owner.hwnd, "关闭", about, true);
        let again = shown();
        owner.destroy();
        let owner_gone = shown();
        // (Let go of before anything is asserted: taken down with a failed test's thread, it waits on a desktop gone.)
        super::TIP.with(|kept| std::mem::forget(kept.borrow_mut().take()));
        assert!(other_hidden, "another window hidden took the tip away");
        assert!(!owner_hidden, "not hidden with its window");
        assert!(again);
        assert!(!owner_gone, "not gone with its window");
    }
}
