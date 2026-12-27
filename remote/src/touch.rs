//! What touches the PC, as Windows hands it to a window that asks to hear
//! of it in the background: which device it came from, and whether it said
//! anything was moved or pressed (not what). Not everything Windows takes
//! for a touch is one: a keyboard that is a mouse and a set of media keys
//! besides will now and then report, as each of those, that nothing is
//! moved and nothing pressed.
//!
//! Both Glance and its remote hear of it, the same way (this file is part
//! of each): Windows lets a program hear nothing of what goes to a window
//! of a program run with more rights than its own, so the remote, which
//! has none, is deaf while such a window is in front; Glance's sensors'
//! process, elevated, is not, and Glance tells the remote what it heard.

use windows::Win32::Devices::HumanInterfaceDevice::{
    HidP_GetButtonCaps, HidP_GetCaps, HidP_GetUsageValue, HidP_GetUsages, HidP_GetValueCaps, HidP_Input, HidP_MaxUsageListLength, HIDP_BUTTON_CAPS, HIDP_CAPS, HIDP_STATUS_SUCCESS, HIDP_VALUE_CAPS, PHIDP_PREPARSED_DATA,
};
use windows::Win32::Foundation::{HANDLE, HWND, LPARAM};
use windows::Win32::UI::Input::{
    GetRawInputData, GetRawInputDeviceInfoW, RegisterRawInputDevices, HRAWINPUT, MOUSE_MOVE_ABSOLUTE, RAWHID, RAWINPUT, RAWINPUTDEVICE, RAWINPUTHEADER, RIDEV_INPUTSINK, RIDEV_REMOVE, RIDI_DEVICENAME, RIDI_PREPARSEDDATA, RID_INPUT, RIM_TYPEKEYBOARD,
    RIM_TYPEMOUSE,
};

/// The kinds of device whose touch wakes the screens: the mouse, the
/// keyboard, a remote's or a keyboard's media keys, a pen, a touch screen,
/// a touch pad (each a usage page and a usage, as HID names them).
/// (The mouse first.)
const TOUCHED_BY: [(u16, u16); 6] = [(0x01, 0x02), (0x01, 0x06), (0x0C, 0x01), (0x0D, 0x02), (0x0D, 0x04), (0x0D, 0x05)];

/// Has `window` told of what is touched (as WM_INPUT, whichever window is
/// in front), or no longer.
#[allow(dead_code)]
pub fn hear(window: HWND, hear: bool) -> windows::core::Result<()> {
    hear_kinds(window, hear, &TOUCHED_BY)
}

/// As `hear`, of every kind but the mouse: for a process that hears the
/// mouse at another window of its own already (a process hears a kind of
/// device at one window only), and passes on what that one hears.
#[allow(dead_code)]
pub fn hear_but_the_mouse(window: HWND, hear: bool) -> windows::core::Result<()> {
    hear_kinds(window, hear, &TOUCHED_BY[1..])
}

fn hear_kinds(window: HWND, hear: bool, kinds: &[(u16, u16)]) -> windows::core::Result<()> {
    let devices: Vec<RAWINPUTDEVICE> = kinds.iter().map(|(page, usage)| RAWINPUTDEVICE { usUsagePage: *page, usUsage: *usage, dwFlags: if hear { RIDEV_INPUTSINK } else { RIDEV_REMOVE }, hwndTarget: if hear { window } else { HWND::default() } }).collect();
    unsafe { RegisterRawInputDevices(&devices, size_of::<RAWINPUTDEVICE>() as u32) }
}

/// What a program that works this PC for someone elsewhere (a phone it streams the desktop to, say) marks the input
/// it makes with, as that input's extra information ("DPKT"): none of it is anyone here touching the PC.
const FROM_ELSEWHERE: usize = 0x4450_4B54;

/// Whether input came from a program that works the PC for someone elsewhere (see `FROM_ELSEWHERE`): made by a
/// program (from no device), and so marked.
fn from_elsewhere(device: HANDLE, extra: usize) -> bool {
    (device.is_invalid() || device.0.is_null()) && extra == FROM_ELSEWHERE
}

/// What Windows marks the mouse input it makes of a touch or a pen's with (MI_WP_SIGNATURE, under the mask), as
/// that input's extra information.
const OF_A_TOUCH: usize = 0xFF51_5700;
const OF_A_TOUCH_MASK: usize = 0xFFFF_FF00;

/// Whether mouse input is what Windows made of a touch or a pen's (from no device, and so marked): no touch of its
/// own. The touch it was made of is heard from its own device (a touch screen's, a pen's), and taken as that is.
fn of_a_touch(device: HANDLE, extra: usize) -> bool {
    (device.is_invalid() || device.0.is_null()) && extra & OF_A_TOUCH_MASK == OF_A_TOUCH
}

/// The device Windows reports touches a program makes (InjectTouchInput) as coming from, as it is named (see
/// `device`): there is no one here touching it.
const MADE_TOUCHES: &str = "VIRTUAL_DIGITIZER";

/// A device as it is named in a log: what kind it is and whose (its bus,
/// maker and model), without the numbers that tell one unit from another.
fn device(handle: HANDLE) -> String {
    if handle.is_invalid() || handle.0.is_null() {
        return "no device (a program made it)".into();
    }
    let mut name = [0u16; 512];
    let mut length = name.len() as u32;
    let got = unsafe { GetRawInputDeviceInfoW(Some(handle), RIDI_DEVICENAME, Some(name.as_mut_ptr().cast()), &mut length) };
    if got == u32::MAX || got == 0 {
        return "a device that does not say what it is".into();
    }
    named(&String::from_utf16_lossy(&name[..name.iter().position(|c| *c == 0).unwrap_or(name.len())]))
}

/// A device's path as it is named (see `device`).
fn named(path: &str) -> String {
    path.trim_start_matches(r"\\?\").split('#').take(2).collect::<Vec<_>>().join(" ")
}

/// Whether what a device that is neither mouse nor keyboard reported says
/// anything is pressed or set: read as the device itself describes its
/// reports. One whose description cannot be read is taken to say so.
fn says_something(device: HANDLE, hid: &RAWHID) -> bool {
    unsafe {
        let mut length = 0u32;
        GetRawInputDeviceInfoW(Some(device), RIDI_PREPARSEDDATA, None, &mut length);
        // (Kept in words, for the description's alignment.)
        let mut described = vec![0u64; (length as usize).div_ceil(8)];
        if length == 0 || GetRawInputDeviceInfoW(Some(device), RIDI_PREPARSEDDATA, Some(described.as_mut_ptr().cast()), &mut length) == u32::MAX {
            return true;
        }
        let described = PHIDP_PREPARSED_DATA(described.as_ptr() as isize);
        let mut caps = HIDP_CAPS::default();
        if HidP_GetCaps(described, &mut caps) != HIDP_STATUS_SUCCESS {
            return true;
        }
        let mut count = caps.NumberInputButtonCaps;
        let mut buttons = vec![HIDP_BUTTON_CAPS::default(); count as usize];
        if count > 0 && HidP_GetButtonCaps(HidP_Input, buttons.as_mut_ptr(), &mut count, described) != HIDP_STATUS_SUCCESS {
            return true;
        }
        buttons.truncate(count as usize);
        let mut count = caps.NumberInputValueCaps;
        let mut values = vec![HIDP_VALUE_CAPS::default(); count as usize];
        if count > 0 && HidP_GetValueCaps(HidP_Input, values.as_mut_ptr(), &mut count, described) != HIDP_STATUS_SUCCESS {
            return true;
        }
        values.truncate(count as usize);
        let all = std::slice::from_raw_parts(hid.bRawData.as_ptr(), hid.dwSizeHid as usize * hid.dwCount as usize);
        for report in all.chunks(hid.dwSizeHid.max(1) as usize) {
            let mut report = report.to_vec();
            for button in &buttons {
                let mut pressed = HidP_MaxUsageListLength(HidP_Input, Some(button.UsagePage), described);
                let mut usages = vec![0u16; pressed as usize];
                // (How many are pressed comes back in the same count.)
                let read = pressed > 0 && HidP_GetUsages(HidP_Input, button.UsagePage, Some(button.LinkCollection), usages.as_mut_ptr(), &mut pressed, described, &mut report) == HIDP_STATUS_SUCCESS;
                if read && pressed > 0 {
                    return true;
                }
            }
            for value in &values {
                let usages = if value.IsRange { value.Anonymous.Range.UsageMin..=value.Anonymous.Range.UsageMax } else { value.Anonymous.NotRange.Usage..=value.Anonymous.NotRange.Usage };
                for usage in usages {
                    let mut set = 0u32;
                    if HidP_GetUsageValue(HidP_Input, value.UsagePage, Some(value.LinkCollection), usage, &mut set, described, &report) == HIDP_STATUS_SUCCESS && set != 0 {
                        return true;
                    }
                }
            }
        }
        false
    }
}

/// How long a mouse says nothing of moving till it has come to rest (ms): what it says after is a movement of its own.
const AT_REST: u32 = 1000;
/// How far from where it rested a mouse has to come, either way, to be taken for moved by hand, in the steps it counts by.
/// Whoever wants the screens on moves it by hundreds without a thought (the owner's by 250 to 4,000 at a time), and one let
/// be, or nudged as the table is, by a step to a few dozen.
const BY_HAND: i32 = 50;

/// A mouse's movement since it last came to rest: how far it has come from there, and whether that was ever as far as a
/// hand moves it. A mouse let be reports a step or two now and then (one did every minute and a half, a single step each
/// time, and lit the screens at it on 2026-12-27).
#[derive(Default)]
struct Movement {
    mouse: isize,
    last: u32,
    from_rest: (i32, i32),
    by_hand: bool,
}

impl Movement {
    /// Takes a step of `mouse` at `now`: whether it is moved by hand.
    fn step(&mut self, mouse: isize, step: (i32, i32), now: u32) -> bool {
        if step == (0, 0) {
            return false;
        }
        if self.mouse != mouse || now.wrapping_sub(self.last) > AT_REST {
            *self = Movement { mouse, ..Movement::default() };
        }
        self.last = now;
        self.from_rest = (self.from_rest.0.saturating_add(step.0), self.from_rest.1.saturating_add(step.1));
        self.by_hand |= self.from_rest.0.saturating_abs() >= BY_HAND || self.from_rest.1.saturating_abs() >= BY_HAND;
        self.by_hand
    }
}

/// What has been heard while listening: the last touch, and the last
/// report that was none (nothing pressed, and nothing moved as by a hand:
/// see `Movement`); each by the device it came from and when (Windows'
/// clock of milliseconds).
#[derive(Default)]
pub struct Heard {
    pub touched: Option<(String, u32)>,
    pub nothing: Option<(String, u32)>,
    /// The device last heard from, by its handle, and what it is called:
    /// asked of Windows once, not at every report.
    last: Option<(isize, String)>,
    moving: Movement,
}

impl Heard {
    /// Takes what a WM_INPUT brought, at `now`: whether it said anything
    /// (none, where it could not be read).
    pub fn take(&mut self, input: LPARAM, now: u32) -> Option<bool> {
        let input = HRAWINPUT(input.0 as *mut _);
        let head = size_of::<RAWINPUTHEADER>() as u32;
        let mut size = 0u32;
        unsafe { GetRawInputData(input, RID_INPUT, None, &mut size, head) };
        // (Kept in words, for the alignment of what it is read as.)
        let mut data = vec![0u64; (size as usize).div_ceil(8).max(size_of::<RAWINPUT>().div_ceil(8))];
        if size == 0 || unsafe { GetRawInputData(input, RID_INPUT, Some(data.as_mut_ptr().cast()), &mut size, head) } != size {
            return None;
        }
        let raw = unsafe { &*(data.as_ptr() as *const RAWINPUT) };
        let source = raw.header.hDevice;
        let handle = source.0 as isize;
        if self.last.as_ref().is_none_or(|(last, _)| *last != handle) {
            self.last = Some((handle, device(source)));
        }
        let called = self.last.as_ref().map_or("", |(_, name)| name.as_str());
        // A mouse that was not moved as by a hand, nor had a button or its wheel touched, said nothing; a key is always a touch.
        // Neither says anything that a program working the PC for someone elsewhere made, nor a mouse what Windows
        // made of a touch (the touch itself is heard from its device); and touches a program made say nothing.
        let (kind, said) = match raw.header.dwType {
            kind if kind == RIM_TYPEMOUSE.0 => {
                let mouse = unsafe { raw.data.mouse };
                let extra = mouse.ulExtraInformation as usize;
                // (One that says where it is, not how far it went, as a tablet does, takes no steps.)
                let moved = |moving: &mut Movement| match mouse.usFlags.0 & MOUSE_MOVE_ABSOLUTE.0 != 0 {
                    true => (mouse.lLastX, mouse.lLastY) != (0, 0),
                    false => moving.step(handle, (mouse.lLastX, mouse.lLastY), now),
                };
                ("a mouse", !from_elsewhere(source, extra) && !of_a_touch(source, extra) && (unsafe { mouse.Anonymous.Anonymous.usButtonFlags } != 0 || moved(&mut self.moving)))
            }
            kind if kind == RIM_TYPEKEYBOARD.0 => ("a keyboard", !from_elsewhere(source, unsafe { raw.data.keyboard }.ExtraInformation as usize)),
            _ => ("another kind of device", !called.eq_ignore_ascii_case(MADE_TOUCHES) && says_something(source, unsafe { &raw.data.hid })),
        };
        let from = format!("{called} ({kind})");
        *(if said { &mut self.touched } else { &mut self.nothing }) = Some((from, now));
        Some(said)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The steps a mouse let be takes by itself are no touch, however often, nor added up. One moved by hand is, slowly too,
    /// from where it has left the place it lay at till it rests again.
    #[test]
    fn a_mouse_let_be_is_told_from_one_moved() {
        let mut moving = Movement::default();
        // (As the owner's did: a single step at a time, an empty report after it.)
        for (at, step) in [(1000, (1, 0)), (1007, (0, 0)), (3580, (0, 1)), (101_000, (1, 0)), (201_000, (1, 0)), (301_000, (1, 0)), (401_000, (1, 0)), (501_000, (1, 0))] {
            assert!(!moving.step(7, step, at), "{at}");
        }
        // To and fro about its place: still there.
        for at in 0..200 {
            assert!(!moving.step(7, (if at % 2 == 0 { 1 } else { -1 }, 0), 600_000 + at * 8));
        }
        // Nudged, by a dozen or two at once: still let be.
        assert!(!moving.step(7, (18, -12), 650_000));
        assert!(!moving.step(7, (20, 9), 650_008));
        // By hand, however slowly: from where it has come far enough on, the way back too, till it rests.
        let said: Vec<bool> = (0..7).map(|at| moving.step(7, (0, if at < 5 { -10 } else { 10 }), 700_000 + at * 200)).collect();
        assert_eq!(said, [false, false, false, false, true, true, true]);
        assert!(!moving.step(7, (1, 0), 710_000));
        // Another mouse's steps are its own.
        assert!(!moving.step(7, (30, 0), 710_100));
        assert!(!moving.step(8, (30, 0), 710_200));
        assert!(moving.step(8, (90, -40), 710_208));
    }

    /// Only input a program made and marked as from elsewhere is so: a device's never, whatever it carries.
    #[test]
    fn input_from_elsewhere_is_a_program_s_and_marked() {
        let nothing = HANDLE(std::ptr::null_mut());
        assert!(from_elsewhere(nothing, FROM_ELSEWHERE));
        assert!(!from_elsewhere(nothing, 0));
        assert!(!from_elsewhere(HANDLE(0x1234 as *mut _), FROM_ELSEWHERE));
    }

    /// Mouse input Windows made of a touch or a pen's is told by its mark, whichever touch it was; a device's never.
    #[test]
    fn a_mouse_made_of_a_touch_is_told_by_its_mark() {
        let nothing = HANDLE(std::ptr::null_mut());
        assert!(of_a_touch(nothing, 0xFF51_57DA));
        assert!(of_a_touch(nothing, 0xFF51_57DB));
        assert!(of_a_touch(nothing, 0xFF51_5700));
        assert!(!of_a_touch(nothing, 0xFF52_57DA));
        assert!(!of_a_touch(nothing, FROM_ELSEWHERE));
        assert!(!of_a_touch(HANDLE(0x1234 as *mut _), 0xFF51_57DA));
        // (The touches a program makes are named as `device` names them.)
        assert_eq!(named(r"\\?\VIRTUAL_DIGITIZER"), MADE_TOUCHES);
        assert_eq!(named(r"\\?\HID#VID_04F3&PID_2A1C&Col01#7&1&0&0000#{4d1e55b2-f16f-11cf-88cb-001111000030}"), "HID VID_04F3&PID_2A1C&Col01");
    }
}
