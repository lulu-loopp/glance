// On macOS and Linux the shared parts (readings, layout, the panel's
// content) have no program to use them yet: the ports are under way.
#![cfg_attr(not(windows), allow(dead_code))]

#[cfg(windows)]
mod agent;
#[cfg(any(windows, target_os = "macos"))]
mod ai;
#[cfg(windows)]
mod asus;
mod latest;
#[cfg(windows)]
mod laptop;
#[cfg(windows)]
mod lenovo;
#[cfg(windows)]
mod battery;
mod detector;
#[cfg(windows)]
mod push;
#[cfg(windows)]
mod handoff;
#[cfg(windows)]
mod history;
#[cfg(windows)]
mod busiest;
#[cfg(windows)]
mod ports;
#[cfg(windows)]
mod holders;
mod frames;
#[cfg(windows)]
mod clipboard;
#[cfg(windows)]
mod diagnostics;
#[cfg(windows)]
mod dimm;
#[cfg(windows)]
mod guard;
#[cfg(windows)]
mod drives;
#[cfg(windows)]
mod elevation;
#[cfg(windows)]
mod gpu_libraries;
#[cfg(windows)]
mod gpu_power;
#[cfg(windows)]
mod system_libraries;
#[cfg(windows)]
mod folders;
#[cfg(windows)]
mod hang;
#[cfg(windows)]
mod journal;
mod kept;
#[cfg(windows)]
mod notice;
#[cfg(windows)]
mod metrics;
#[cfg(windows)]
mod mic;
#[cfg(windows)]
mod mouse;
#[cfg(windows)]
mod overlay;
#[cfg(windows)]
mod panel;
#[cfg(windows)]
mod openrgb;
#[cfg(windows)]
mod pawnio;
#[cfg(windows)]
mod perf;
#[cfg(windows)]
mod phone;
#[cfg(windows)]
mod presents;
mod os;
mod numbered;
mod reading;
#[cfg(windows)]
mod remote;
#[cfg(windows)]
pub mod search;
/// What a drive holds, as the disk organizer shows it.
#[cfg(windows)]
pub mod disk;
#[cfg(windows)]
mod settle;
// (What a touch of the PC said: read the same way by Glance and by its remote, of which this file is a part too.)
#[cfg(windows)]
#[path = "../remote/src/touch.rs"]
mod touch;
#[cfg(windows)]
mod touches;
#[cfg(windows)]
mod screens;
#[cfg(windows)]
mod sensors;
#[cfg(all(windows, feature = "studio"))]
mod studio;
mod settings;
#[cfg(windows)]
mod smbios;
#[cfg(windows)]
mod superio;
#[cfg(windows)]
mod tray;
mod ui;
mod playing;
#[cfg(windows)]
mod lyrics;
#[cfg(windows)]
mod library;
mod simplified;
#[cfg(windows)]
mod sound;
#[cfg(windows)]
mod audio;
#[cfg(windows)]
mod devices;
#[cfg(windows)]
mod cover;
#[cfg(windows)]
mod fullscreen;
#[cfg(windows)]
mod serif;
#[cfg(windows)]
mod netease;
#[cfg(all(test, windows))]
mod test_crashes;
// What plays and how loud, read and changed as the phone remote does: its own code for it.
#[cfg(windows)]
#[allow(dead_code)]
#[path = "../remote/src/actions.rs"]
mod actions;
#[cfg(windows)]
#[allow(dead_code)]
#[path = "../remote/src/media.rs"]
mod media;
#[cfg(windows)]
mod link;
#[cfg(windows)]
mod sensing;
#[cfg(windows)]
mod source;
#[cfg(windows)]
mod own_signature;
#[cfg(windows)]
mod update;
#[cfg(windows)]
mod unseen;
#[cfg(windows)]
mod reports;
#[cfg(windows)]
mod station;
#[cfg(windows)]
mod nearby;
#[cfg(windows)]
mod pcs;

mod calendar;
mod lunar;
mod net;
mod notes;
#[cfg(windows)]
mod secret;
mod todo;
#[cfg(windows)]
mod weather;
mod remind;
#[cfg(windows)]
mod toast;
#[cfg(windows)]
mod watch;
#[cfg(windows)]
pub mod wireless;
#[cfg(windows)]
mod carry;
#[cfg(windows)]
mod widget;
#[cfg(windows)]
mod wsl;
#[cfg(windows)]
mod docker;
#[cfg(windows)]
mod latency;


#[cfg(windows)]
use std::path::PathBuf;
#[cfg(windows)]
use std::sync::{Arc, Mutex, OnceLock};
#[cfg(windows)]
use std::thread;
#[cfg(windows)]
use std::time::{Duration, Instant};

#[cfg(windows)]
use windows::core::{w, PCWSTR};
#[cfg(windows)]
use windows::Win32::Foundation::{CloseHandle, GetLastError, ERROR_ACCESS_DENIED, ERROR_ALREADY_EXISTS};
#[cfg(windows)]
use windows::Win32::System::Com::{CoInitializeEx, COINIT_MULTITHREADED};
#[cfg(windows)]
use windows::Win32::System::Threading::{CreateMutexW, OpenMutexW, SYNCHRONIZATION_SYNCHRONIZE};

#[cfg(windows)]
use reading::StaticInfo;
#[cfg(windows)]
use panel::Controller;
#[cfg(windows)]
use settings::Settings;

/// With the panel hidden, the process list and network adapter are read once
/// in this many samples: often enough to be current when the panel opens.
#[cfg(windows)]
pub(crate) const HIDDEN_SLOW_TICKS: u64 = 5;

/// What every part of Glance shares.
#[cfg(windows)]
pub(crate) struct App {
    pub controller: Arc<Controller>,
    pub settings: Mutex<Settings>,
    /// Where the settings are kept.
    pub config: PathBuf,
}

#[cfg(windows)]
static APP: OnceLock<App> = OnceLock::new();

#[cfg(windows)]
pub(crate) fn app() -> &'static App {
    APP.get().unwrap()
}

/// Glance, where it runs: none for a window made alone (in its tests), which has no panels to tell anything.
#[cfg(windows)]
pub(crate) fn running() -> Option<&'static App> {
    APP.get()
}

/// Glance as pictures of its windows need it, off screen: this machine's names, the settings kept, and `history`
/// (made up) as what it has read. Made once for all the tests, by the first to ask: each after it has its history
/// read as well (it was let go of, and what a test drew depended on which came first).
#[cfg(all(test, feature = "studio"))]
pub(crate) fn pictured(info: StaticInfo, history: Vec<reading::Sample>) {
    let app = APP.get_or_init(|| {
        let config = settings::config_dir();
        let settings = Settings::load(&config).expect("the tests' own settings");
        App { controller: Arc::new(Controller::new(info, &settings)), settings: Mutex::new(settings), config }
    });
    for sample in history {
        app.controller.record(sample);
    }
}

#[cfg(windows)]
impl App {
    /// What the machine is (see `Controller::info`).
    pub fn info(&self) -> Arc<StaticInfo> {
        self.controller.info()
    }

    /// Shows the settings as `change` would make them, without keeping them (a slider while it is slid): under
    /// their lock as `change` does, so that a change made elsewhere meanwhile is neither undone nor reaches the panel
    /// out of order.
    pub fn preview(&self, change: impl FnOnce(&mut Settings)) {
        let held = self.settings.lock().unwrap();
        let mut shown = held.clone();
        change(&mut shown);
        self.controller.apply(&shown);
    }

    /// Changes the settings where they are held, under their lock, so that
    /// changes made at once in several places (the panel, the overlay, the
    /// settings window) all stand; keeps them; and only then has the panel,
    /// the settings window and the tray follow, so that they read them as
    /// changed.
    pub fn change(&self, change: impl FnOnce(&mut Settings)) {
        {
            let mut held = self.settings.lock().unwrap();
            change(&mut held);
            // Written to the disk on another thread: whoever changed them goes on (the settings window, every
            // window's thread), and the lock is not held while the disk is.
            save_later(held.clone(), self.config.clone());
            // Still under the lock: two changes at once reach the panel in
            // the order they were made, the later last.
            self.controller.apply(&held);
            // (The station reads them as it is told: see `station::run::Ask::Settings`.)
            station::run::ask(station::run::Ask::Settings);
            station::apps::follow(&held.apps, held.apps_named);
            notes::follow_settings(&held);
            station::recent::follow_settings(&held);
            folders::follow(&held.storage_folders);
            agent::follow(&held);
            search::follow_settings(&held);
            calendar::store::follow_settings(&held);
            pcs::follow_settings(&held);
            calendar::subscribe::follow_settings(&held);
            calendar::account::follow_settings(&held);
            weather::follow_settings(&held);
        }
        // The tray reads the shortcut's setting from here: told once it is in.
        tray::follow_settings();
        // (What AI tools spent read while an edge or a widget shows it: looked at again as either may have changed.)
        ai::look_now();
    }

    /// The process list was sorted from a panel or a widget: kept, as if chosen in the settings (sorted as it was:
    /// nothing to keep).
    pub fn set_process_sort(&self, sort: ui::prefs::ProcessSort) {
        let known = self.controller.known_modules();
        if ui::prefs::Prefs::resolve(&self.settings.lock().unwrap().view, &known).processes.sort == sort {
            return;
        }
        self.change(|settings| {
            let mut prefs = ui::prefs::Prefs::resolve(&settings.view, &known);
            prefs.processes.sort = sort;
            settings.view = ui::prefs::kept(&prefs, &settings.view);
        });
    }

    /// The lanes of the AI sources found here now for the first time, turned on: once each (see
    /// `settings::first_found`), the sum of what they spent today with the first of them (see `prefs::ai_found`), and
    /// Claude's with its limits read through Claude Code's status line, as switching it on by hand does (see
    /// `prefs::connects_limits`). A source is found by its records on this PC (see `ai::recorded_here`), a provider by
    /// its key too (given in Glance, or in a variable: read as Glance starts). Whether the settings changed.
    pub fn follow_ai_found(&self) -> bool {
        let recorded = ai::recorded_here();
        // (A provider found by its keys, or by its tool's sign-in here: one read by a sign-in alone has no keys to find.)
        let keyed = |lane: &str| {
            ui::view::ai::provider_of(lane).is_some_and(|provider| (!provider.fields.is_empty() && provider.fields.iter().all(|field| ai::keys::kept(field.id, field.env) != ai::keys::Kept::None)) || provider.signed_in())
        };
        let found: Vec<&str> = ui::prefs::AI.iter().copied().filter(|lane| keyed(lane) || recorded.iter().any(|tool| ui::view::ai::module_of(*tool) == Some(*lane))).collect();
        let found = ui::prefs::ai_found(&found);
        let (mut kept, before) = {
            let settings = self.settings.lock().unwrap();
            (settings.ai_found.clone(), settings.ai_keys_found.clone())
        };
        let first = settings::first_found(&found, &mut kept, before.clone());
        if kept == self.settings.lock().unwrap().ai_found && before.is_none() {
            return false;
        }
        let known = self.controller.known_modules();
        self.change(|settings| {
            settings.ai_found = kept;
            settings.ai_keys_found = None;
            if !first.is_empty() {
                let mut prefs = ui::prefs::Prefs::resolve(&settings.view, &known);
                for entry in prefs.ai.iter_mut().filter(|entry| first.contains(&entry.id)) {
                    entry.on = true;
                }
                settings.view = ui::prefs::kept(&prefs, &settings.view);
            }
        });
        if ui::prefs::connects_limits(&first) {
            if let Err(error) = ai::statusline::follow(true) {
                journal::note(format!("Claude Code's status line: putting Glance in as Claude Code was found failed ({error})"));
            }
        }
        true
    }

    /// The overlay turned on or off from the panel.
    pub fn set_overlay(&self, on: bool) {
        self.change(|settings| {
            settings.overlay.on = on;
            settings.overlay.offered = true;
        });
    }

    /// A game, `name`, has started for the first time with the overlay off:
    /// told once that there is one.
    pub fn offer_overlay(&self, name: &str) {
        let mut offer = false;
        self.change(|settings| {
            offer = !settings.overlay.offered && !settings.overlay.on && !settings.overlay.in_game;
            settings.overlay.offered = true;
        });
        if !offer {
            return;
        }
        let lang = ui::text::Lang::resolve(ui::prefs::Prefs::resolve(&self.settings.lock().unwrap().view, &[]).language);
        let (title, text) = match lang {
            ui::text::Lang::Zh => (
                format!("检测到游戏：{name}"),
                "可以在游戏画面上显示帧率等信息：在设置的“悬浮窗”页，将“显示悬浮窗”设为“游戏时”。".to_string(),
            ),
            ui::text::Lang::En => (
                format!("A game is running: {name}"),
                "Glance can show the frame rate and more over games. On the Overlay page of Settings, set Show the overlay to While gaming.".to_string(),
            ),
        };
        tray::notify(&title, &text);
    }

    /// The overlay put at the top of its screen, across its middle (locked there or not, as it was).
    pub fn centre_overlay(&self) {
        self.change(|settings| settings.overlay.at = (0.5, 0.0));
    }

    /// The overlay locked where it is, or let loose.
    pub fn lock_overlay(&self, locked: bool) {
        self.change(|settings| settings.overlay.locked = locked);
    }

    /// The overlay's glass made clearer by `by` (less clear, below zero).
    pub fn clear_overlay(&self, by: f32) {
        self.change(|settings| settings.overlay.clear = (settings.overlay.clear + by).clamp(0.0, 1.0));
    }

    /// The overlay lets clicks through, or takes them.
    pub fn overlay_through(&self, through: bool) {
        self.change(|settings| settings.overlay.click_through = through);
    }

    /// The pinned panel moved away from the edge to `at`, or (none) unpinned.
    pub fn place_panel(&self, at: Option<settings::PanelAt>) {
        self.change(|settings| settings.panel_at = at);
    }

    /// The panel at `edge` of the screen `point` (physical px) is on pinned open there, along it at `point`, or
    /// (not `pinned`) no longer: kept for that edge alone, the other edges' as they are.
    pub fn pin_panel(&self, point: (i32, i32), edge: settings::Edge, pinned: bool) {
        let screen = |(x, y): (i32, i32)| crate::mouse::monitor_at(windows::Win32::Foundation::POINT { x, y }).map(|contact| contact.monitor);
        self.change(|settings| settings::pin(&mut settings.panels_pinned, point, edge, pinned, |a, b| screen(a) == screen(b)));
    }

    /// The overlay was dragged where, and to the size, `placed` says.
    pub fn place_overlay(&self, placed: overlay::Placed) {
        self.change(|settings| {
            settings.overlay.at = placed.at;
            settings.overlay.screen = Some(placed.point);
            settings.overlay.size = placed.size;
        });
    }
}

/// Brings the settings window up, poured out of `place` (what it was asked from on the screen, physical px: see
/// `ui::genie`), the panel giving way to it.
#[cfg(windows)]
pub(crate) fn show_settings(place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::show(place);
}

/// The settings shown at the page of the reports this PC sent, poured out of `place`.
pub(crate) fn show_reports(place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::open_at_reports(place);
}

/// The settings shown at their updates (the general page), poured out of `place`: from a notification of a release
/// found or of a notice of Glance's site.
pub(crate) fn show_updates(place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::open_at_updates(place);
}

/// The settings shown at the devices' page, poured out of `place`: from the panel's list of the PCs paired.
pub(crate) fn show_devices(place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::open_at_devices(place);
}

/// The settings shown at the key of the AI provider whose lane is module `id`, poured out of `place`: from the line of
/// its lane saying its key is not set.
#[cfg(windows)]
pub(crate) fn show_ai_key(id: &str, place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::open_at_ai_key(id, place);
}

/// The settings shown at the calendar's page, poured out of `place`: from the red dot of a calendar not read.
#[cfg(windows)]
pub(crate) fn show_calendar_settings(place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::open_at_calendar(place);
}

/// The settings shown at the history's page, at the stop the charts mark, poured out of `place`: from that mark.
#[cfg(windows)]
pub(crate) fn show_history(place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::open_at_history(place);
}

/// The settings shown at the workbench's page (the station's choices are there), poured out of `place`.
pub(crate) fn show_workbench_settings(place: Option<windows::Win32::Foundation::RECT>) {
    app().controller.dismiss();
    ui::settings_window::open_at_workbench(place);
}

#[cfg(windows)]
pub(crate) fn quit() {
    tray::quit();
}

/// The mutex a running Glance holds, one per sign-in session. A debug build
/// is a Glance of its own (its own settings too, see `settings::config_dir`):
/// it runs beside an installed one without either taking the other's place.
#[cfg(all(windows, not(debug_assertions)))]
const SINGLE_INSTANCE: PCWSTR = w!("Local\\Glance.SingleInstance");
#[cfg(all(windows, debug_assertions))]
const SINGLE_INSTANCE: PCWSTR = w!("Local\\Glance.SingleInstance.Debug");

/// Whether Glance already runs in this session.
#[cfg(windows)]
pub(crate) fn already_running() -> bool {
    match unsafe { OpenMutexW(SYNCHRONIZATION_SYNCHRONIZE, false, SINGLE_INSTANCE) } {
        Ok(mutex) => {
            let _ = unsafe { CloseHandle(mutex) };
            true
        }
        // An elevated Glance's mutex is there but out of an ordinary start's reach.
        Err(error) => error.code() == ERROR_ACCESS_DENIED.to_hresult(),
    }
}

#[cfg(windows)]
pub fn run() {
    // One multithreaded COM apartment for the life of the process: every
    // thread that uses COM or WinRT (the panel's and the settings' threads)
    // is in it, so objects and the factories cached for them never outlive
    // the apartment they were made in.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    // The installer and uninstaller, elevated, have their own copy of Glance
    // do what touches the install folder. Exit codes: 0 done (or, asked
    // what a folder is, Glance could start unasked there), 1 a folder above
    // can be changed by others, 2 the folder cannot be vouched for, 3 it is
    // a link or a root, 4 the files could not be put there or taken away.
    // (Read as they are: a path to send, below, need not be Unicode whole.)
    let args: Vec<String> = std::env::args_os().map(|arg| arg.to_string_lossy().into_owned()).collect();
    // What Explorer's Send to (the installer's shortcut there) gives to send to devices nearby, as it gave them.
    let to_send: Option<Vec<std::path::PathBuf>> = (args.get(1).map(String::as_str) == Some("--send")).then(|| std::env::args_os().skip(2).map(std::path::PathBuf::from).collect());
    let code = |kind: elevation::InstallFolder| match kind {
        elevation::InstallFolder::Holds => 0,
        elevation::InstallFolder::Open => 1,
        elevation::InstallFolder::Occupied => 2,
        elevation::InstallFolder::Indirect => 3,
        elevation::InstallFolder::Failed => 4,
    };
    let done = |result: Result<(), elevation::InstallFolder>| std::process::exit(result.map_or_else(code, |_| 0));
    match args.as_slice() {
        // The running Glance asked for its report (what "复制诊断信息" copies, the sensors' lines in it), written to `file`,
        // an absolute path, once it is ready, which takes a second or two (see `tray::ask_for_report`). Exit codes: 0
        // written, 1 no Glance running, 2 the path not absolute, 3 no report came or it could not be written there.
        [_, flag, file] if flag == "--report" => {
            let file = std::path::Path::new(file);
            if !file.is_absolute() {
                std::process::exit(2);
            }
            if !already_running() {
                std::process::exit(1);
            }
            std::process::exit(match tray::ask_for_report(file) {
                tray::Reported::Written => 0,
                tray::Reported::NotAsked => 1,
                tray::Reported::NotWritten => 3,
            })
        }
        [_, flag, folder] if flag == "--check-install-folder" => {
            std::process::exit(code(elevation::install_folder(std::path::Path::new(folder))))
        }
        // The uninstaller, first: every account's tasks removed (through Task Scheduler itself), and every program
        // of Glance's running from the folder ended.
        [_, flag, folder] if flag == "--remove-tasks" => {
            let ended = elevation::remove_all_tasks(std::path::Path::new(folder));
            // The way through the firewall made for the phone remote.
            phone::forget();
            // And an update's installer, if one was left behind.
            elevation::forget_download();
            std::process::exit(if ended { 0 } else { 4 })
        }
        // Claude Code's status line, where the user put Glance there (see `ai::statusline`).
        [_, flag] if flag == ai::statusline::ASKED => std::process::exit(ai::statusline::run()),
        // An MCP server for AI tools, as `glance-cli.exe mcp` is, for a client set up with Glance itself (see `agent`).
        [_, flag] if flag == "mcp" => {
            agent::mcp::serve();
            std::process::exit(0)
        }
        // The installer, PawnIO not there yet: put in from its own copy, wherever Glance goes, guarded as Glance itself
        // puts it in (see `guard`).
        [_, flag, setup] if flag == "--put-driver-in" => std::process::exit(match elevation::put_driver_in(std::path::Path::new(setup)) {
            Some(true) => 0,
            Some(false) => 1,
            None => 2,
        }),
        [_, flag, folder] if flag == "--uninstall-from" => done(elevation::uninstall_from(std::path::Path::new(folder))),
        // The last of an uninstall, not waited for: the uninstaller that ran, once nothing holds it any more.
        [_, flag, folder, uninstaller] if flag == elevation::FINISH_UNINSTALL => done(
            elevation::uninstaller_of(uninstaller)
                .ok_or(elevation::InstallFolder::Failed)
                .and_then(|uninstaller| elevation::finish_uninstall(std::path::Path::new(folder), uninstaller)),
        ),
        // An update taken elevated for a Glance without its sensors (see `update`).
        [_, flag, ..] if flag == "--update" => std::process::exit(if elevation::is_elevated() { update::run_asked(&args[1..]).unwrap_or(1) } else { 1 }),
        // Where the threads of the Glance that ran this one stand, written from outside it (see `hang`).
        [_, flag, ..] if flag == hang::ASKED => std::process::exit(hang::run_asked(&args[2..]).unwrap_or(1)),
        // What documents hold read through Windows' filters, in a process apart from Glance's (see `search::filtered`).
        [_, flag] if flag == search::filtered::ASKED => std::process::exit(search::filtered::run_asked()),
        // NetEase's plugin loader put in its folder or taken back, elevated (see `netease`).
        [_, flag, _] if flag == netease::ASKED => std::process::exit(netease::run_asked(&args[1..]).unwrap_or(1)),
        [_, flag, folder] if flag == "--remove-settings" => {
            // (First what the phone remote fetched: by the remote, while its configuration is still there.)
            phone::forget_fetched(std::path::Path::new(folder));
            std::process::exit(if elevation::remove_settings() { 0 } else { 4 })
        }
        // The studio films the panel for the video and the README.
        #[cfg(feature = "studio")]
        [_, flag, script, out] if flag == "--studio" => {
            if let Err(error) = studio::run(std::path::Path::new(script), std::path::Path::new(out)) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        // And draws the phone's page of the settings, the ring a colour is made on open.
        #[cfg(feature = "studio")]
        [_, flag, out] if flag == "--phone-page" => {
            if let Err(error) = studio::phone_page(std::path::Path::new(out)) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        // And times a widget's frames, part by part, on this PC's own graphics.
        #[cfg(feature = "studio")]
        [_, flag, wallpaper] if flag == "--widget-frames" => {
            if let Err(error) = studio::frames(wallpaper) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        // And measures the graphics card's memory a window sized frame by frame takes, each way it may be drawn.
        #[cfg(feature = "studio")]
        [_, flag, way] if flag == "--surface-memory" => {
            if let Err(error) = studio::surface_memory(way) {
                eprintln!("{error}");
                std::process::exit(1);
            }
            std::process::exit(0);
        }
        [_, flag, folder, payload] if flag == "--install" => done(elevation::install_into(std::path::Path::new(folder), std::path::Path::new(payload))),
        // Once installed in `now`, the earlier Glance in another folder taken out (see `elevation::moved_from`).
        [_, flag, earlier, now] if flag == "--moved-from" => done(elevation::moved_from(std::path::Path::new(earlier), std::path::Path::new(now))),
        _ => {}
    }
    // Started elevated with Glance running already: by an earlier version's launch task, which started `glance.exe`
    // (Glance runs it, for the sensors, till their own program makes it again as it is now): the sensors, then, from
    // their own program. Not where the desktop's shell runs elevated itself: everything the user starts is elevated
    // there, and this is the user starting Glance again, which opens its settings (below).
    if elevation::is_elevated() && already_running() && !handoff::shell_elevated() {
        start_sensors_instead();
        return;
    }
    // Started elevated with no Glance running (a task of 0.3.7 or before, a build run by hand): Glance's windows are
    // never shown elevated. The desktop's shell is asked to start Glance as the user, and the sensors are started for
    // it. Only where the shell itself runs elevated (UAC turned off) is there no other way, and Glance runs whole, as
    // it always did; and a start the shell made that is elevated all the same is not handed over again.
    let handed_off = std::env::args_os().any(|arg| arg == handoff::HANDED_OFF);
    if elevation::is_elevated() && !handed_off {
        let exe = std::env::current_exe().expect("own path");
        let mut asked = handoff::start_as_user(&exe.to_string_lossy(), handoff::HANDED_OFF);
        // At sign-in the shell may not be up yet.
        let until = Instant::now() + Duration::from_secs(30);
        while asked == Err(handoff::Refused::NoShell) && Instant::now() < until {
            thread::sleep(Duration::from_secs(1));
            asked = handoff::start_as_user(&exe.to_string_lossy(), handoff::HANDED_OFF);
        }
        match asked {
            Ok(()) => {
                journal::note("start: started elevated; Glance itself started as the user through the desktop's shell, and its sensors");
                start_sensors_instead();
                return;
            }
            Err(handoff::Refused::ShellElevated) => {}
            Err(why) => {
                journal::note(format!("start: started elevated, and the start could not be handed to the desktop's shell ({why:?}): nothing shown"));
                return;
            }
        }
    }
    // One Glance at a time: starting it again opens its settings (with what it was given to send, at the page that
    // sends it).
    let ask_the_first = |to_send: Option<Vec<std::path::PathBuf>>| match to_send {
        Some(paths) => tray::ask_to_send(&paths),
        None => tray::ask_for_settings(),
    };
    if already_running() {
        ask_the_first(to_send);
        return;
    }
    // Two starts at once: the later one asks the first for its settings.
    let _single = unsafe { CreateMutexW(None, true, SINGLE_INSTANCE) };
    if unsafe { GetLastError() } == ERROR_ALREADY_EXISTS {
        ask_the_first(to_send);
        return;
    }

    journal::note_crashes();
    // (Glance's own run ends waiting for what was noted: see its end.)
    journal::write_apart();
    let config = settings::config_dir();
    update::note_settings_found(settings::saved(&config));
    let mut settings = settings_at_last(&config);

    // Started elevated (an earlier version's task, a build run by hand), Glance reads the sensors itself, and does
    // what the sensors' process does as it starts (see elevation.rs): its task kept, the driver in place.
    if elevation::is_elevated() {
        elevation::register_launch_task();
        // The installer of an update taken last time, once it has run.
        elevation::forget_download();
        let exe = std::env::current_exe().expect("own path");
        elevation::ensure_pawnio(&exe.with_file_name("resources").join("PawnIO_setup.exe"));
        thread::Builder::new().name("glance: firewall kept".into()).spawn(phone::keep_firewall).expect("a thread started");
    }

    // The readings: from the sensors' process, started now if it is not running; else Glance's own.
    let (mut info, mut source) = source::open();
    // (Elevated, with no sensors' process, the OpenRGB that lights the memory is run here, as they would run it, once
    // the hardware has been looked at: none else runs it, and the phone helper waits for it to light anything.)
    if elevation::is_elevated() {
        openrgb::watch();
    }
    // Each GPU by the number it was given.
    let new_gpus = settings::slot_gpus(&mut info.gpus, &mut settings.gpu_slots);
    let gpu_slots = settings.gpu_slots.clone();
    let controller = Arc::new(Controller::new(info, &settings));
    let _ = APP.set(App { controller: controller.clone(), settings: Mutex::new(settings), config });
    if new_gpus {
        app().change(|settings| settings.gpu_slots = gpu_slots);
    }
    // The lanes of AI sources found here first, turned on.
    let _ = app().follow_ai_found();

    thread::Builder::new().name("glance: panel".into()).spawn({
        let controller = controller.clone();
        move || controller.run()
    }).expect("a thread started");
    thread::Builder::new().name("glance: updates".into()).spawn(update::watch).expect("a thread started");
    // Its windows watched for a thread that stops answering (see `hang`).
    thread::Builder::new().name("glance: hangs watched".into()).spawn(hang::watch).expect("a thread started");
    // The reports still talked over, asked about each hour (see `reports::follow`).
    thread::Builder::new().name("glance: reports".into()).spawn(reports::follow).expect("a thread started");
    // NetEase's icon row put in where InfLink-rs was installed without it (see `netease::mend`).
    thread::Builder::new().name("glance: netease".into()).spawn(netease::mend).expect("a thread started");
    // The station (its own thread: see `station::run`), the panel woken as what it holds changes.
    station::run::start(|| app().controller.wake());
    station::thumbs::start(|| app().controller.wake());
    // (The files come lately as they change: what holds those that stay on the station told too, whatever changed
    // them, a mark, a tag gone or the list turned on again: see `shelf::Item::held`.)
    station::recent::start(|| {
        app().controller.wake();
        station::run::ask(station::run::Ask::Held);
    });
    // The folders whose sizes the storage component tells, counted as it is looked at (see `folders`).
    folders::start(&app().settings.lock().unwrap().storage_folders.clone(), || app().controller.folders_changed());
    // Files sent from devices nearby, by the phone remote's helper (see `nearby`).
    nearby::start(|| app().controller.wake());
    // Started to send what Explorer gave: the settings at nearby transfer's page, that chosen there.
    if let Some(paths) = to_send {
        ui::settings_window::open_to_send(paths);
    }
    {
        let settings = app().settings.lock().unwrap();
        station::apps::follow(&settings.apps, settings.apps_named);
    }
    notes::follow_settings(&app().settings.lock().unwrap());
    station::recent::follow_settings(&app().settings.lock().unwrap());
    // What AI tools on this PC may read, if the user lets them (see `agent`).
    agent::follow(&app().settings.lock().unwrap());
    // Whether the drives' files are indexed (see `search::start`).
    search::follow_settings(&app().settings.lock().unwrap());
    notes::start(|| app().controller.wake());
    todo::start(|| app().controller.wake());
    // The calendars, read and written on a thread of their own (see `calendar::store`), those the user hid not shown.
    calendar::store::follow_settings(&app().settings.lock().unwrap());
    // The PCs paired, listed in the order the user put them.
    pcs::follow_settings(&app().settings.lock().unwrap());
    calendar::store::start(|| app().controller.calendar_changed());
    // The calendars subscribed to, read on a thread of their own (see `calendar::subscribe`).
    calendar::subscribe::follow_settings(&app().settings.lock().unwrap());
    calendar::subscribe::start(|| app().controller.calendar_changed());
    calendar::account::start(|| app().controller.calendar_changed());
    // The weather, read on a thread of its own while its module is on (see `weather`).
    weather::follow_settings(&app().settings.lock().unwrap());
    weather::start(|| app().controller.calendar_changed());
    // The to-dos told of by Windows' notifications as they come due (see `remind`).
    remind::start();
    // The phone remote, if it is on: running from now, whatever stopped it.
    thread::Builder::new().name("glance: phone remote".into()).spawn(phone::keep).expect("a thread started");
    // What touches the PC while the phone remote has the screens out, heard for it.
    if phone::helper().is_some() {
        touches::start();
    }
    // What AI tools have spent, read while an edge or a widget shows the AI component, or the settings its page; the
    // providers' accounts, each whose lane is on.
    ai::start(
        || {
            let settings = app().settings.lock().unwrap();
            settings.places().shows(settings::Part::Ai) || settings.widgets.iter().any(settings::WidgetAt::shows_ai) || ui::settings_window::shows_ai() || agent::wants_ai()
        },
        |tool| ui::view::ai::module_of(tool).is_some_and(|id| ui::prefs::module_on_in(&app().settings.lock().unwrap().view, "ai", id)),
        || app().controller.ai_changed(),
    );
    // Sound after silence: the spectrum that shows it drawn at once (see `ui::music`), as a line of the lyrics is.
    sound::wake_with(|| app().controller.lyric_changed());
    // The charts go on from what was kept before Glance last stopped, where that was in their span, and mark the PC's
    // stop where Windows logged one since (see `history`).
    #[cfg(windows)]
    if app().settings.lock().unwrap().history {
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map_or(0, |since| since.as_millis() as u64);
        let (restored, last) = history::restored(&app().info(), panel::LONGEST_SPAN, now);
        if let Some(last) = last {
            history::look_for_a_stop(last);
        }
        controller.restore(restored);
    }
    thread::Builder::new().name("glance: samples".into()).spawn(move || {
        // What plays and how loud, while the module that shows them is on and something that can show it is on the
        // screen (the panel, a widget, the settings). The lyrics too, while either shows them.
        playing::watch(|| {
            let seen = app().controller.plays_seen() || ui::settings_window::is_seen();
            let settings = app().settings.lock().unwrap();
            let view = &settings.view;
            // Whatever plays, while a time and media lane shows it (the readings', or the workbench's); music, while an
            // edge or a widget shows it, or a time and media lane its lyrics.
            let time = |lyrics: bool| {
                let lyrics_on = |list: &str| !lyrics || ui::prefs::item_on_in(view, list, "time", "lyrics");
                let shown = |list: &str| ui::prefs::module_on_in(view, list, "time") && lyrics_on(list);
                // (A widget showing that lane alone shows it whatever the panel's switch says.)
                let alone = |lanes, list: &str| settings.widgets.iter().any(|widget| widget.shows_alone(lanes, "time")) && lyrics_on(list);
                shown("modules") || shown("workbench") || alone(settings::Part::Monitor, "modules") || alone(settings::Part::Workbench, "workbench")
            };
            let music = settings.places().shows(settings::Part::Music) || settings.widgets.iter().any(settings::WidgetAt::shows_music) || time(true) || playing::shown_in_settings();
            (time(false), music, seen)
        }, || app().controller.lyric_changed());
        let mut watch = watch::Watch::default();
        // What the remote-control helper is told of each sample.
        let mut told = remote::Told::open();
        // Whether a widget shows the readings' lane of the module `id` alone: read for it, whatever the panel's switch
        // of that module says (as the widget shows it).
        let alone = |settings: &settings::Settings, id: &str| settings.widgets.iter().any(|widget| widget.shows_alone(settings::Part::Monitor, id));
        // The wireless devices told of as they run low (see `devices`).
        #[cfg(windows)]
        let mut notices = devices::Notices::default();
        loop {
            let want = {
                let settings = app().settings.lock().unwrap();
                // The network's latency measured while its row or its loss's is on (in this process: the sensors' has
                // nothing to do with it), as often as samples are taken.
                let ping = ui::prefs::module_on(&settings.view, "network") && ["latency", "loss"].iter().any(|item| ui::prefs::item_on_in(&settings.view, "modules", "network", item));
                let to = serde_json::from_value::<ui::prefs::NetworkPrefs>(settings.view["network"].clone()).unwrap_or_default().ping_to(update::language_in(&settings.view));
                // (Not `update::language`, which takes the settings held here: this thread, and all that wait on them, stopped.)
                latency::want(ping.then_some(to), settings.interval());
                link::Want {
                    interval_ms: settings.interval().as_millis() as u32,
                    // (What changes slowly is read afresh while something shows it; else now and then.)
                    // (A paired PC viewing this one sees what the panel would: see `pcs`.)
                    refresh_slow: controller.is_shown() || controller.widget_processes() || ui::settings_window::is_seen() || pcs::watched(),
                    wsl: ui::prefs::module_on(&settings.view, "wsl") || alone(&settings, "wsl"),
                    docker: ui::prefs::module_on(&settings.view, "docker") || alone(&settings, "docker"),
                    limits: settings.history,
                    ports: !ui::prefs::HELD_BACK.contains(&"ports") && (ui::prefs::module_on(&settings.view, "ports") || alone(&settings, "ports")),
                }
            };
            if let Some(mut sample) = source.next(want, controller.edges()) {
                sample.ping_ms = latency::latest();
                sample.ping_loss = latency::loss();
                // The wireless devices, read here (as the user's own: see `wireless`), while their module is on.
                #[cfg(windows)]
                {
                    let (shown, notice, lang) = {
                        let settings = app().settings.lock().unwrap();
                        (ui::prefs::module_shown(&settings.view, "devices") || alone(&settings, "devices"), ui::prefs::item_on(&settings.view, "devices", "notice"), update::language_in(&settings.view))
                    };
                    sample.devices = devices::read(shown);
                    notices.look(&sample.devices, notice, lang);
                }
                watch.sample(&sample, Instant::now());
                if let Some(told) = &mut told {
                    told.tell(&sample, &app().info());
                }
                pcs::sampled(&sample, &app().info(), want.interval_ms as u64);
                // (Kept on disk, a day of it, while that is on: see `history`.)
                #[cfg(windows)]
                if app().settings.lock().unwrap().history {
                    history::sampled(&sample, &app().info(), Duration::from_millis(want.interval_ms as u64));
                    busiest::sampled(&sample);
                }
                controller.record(sample);
            }
        }
    }).expect("a thread started");
    // Every drive's names found, and kept current, once the machine has settled after it started (see `settle`): search
    // is ready as it is called up, and a drive's journal read on while Glance runs does not go past what was kept (that
    // drive then listed again).
    search::start();
    // File Explorer's "文件正在使用" dialogs watched for, the programs holding the file shown beside one (see
    // `ui::held`).
    ui::held::start();
    // The desktops the settings' preview shows, read once Glance has settled: the settings open on them.
    thread::Builder::new()
        .name("glance: desktops read for the settings".into())
        .spawn(|| {
            thread::sleep(Duration::from_secs(5));
            ui::settings_window::read_desktops_ahead();
        })
        .expect("a thread started");
    tray::run();
    // (What was changed last is on the disk before Glance goes, a note written in too, and what was noted last.)
    // (All by one time, each asked before any is waited for. What cannot be kept by then is put aside, by those who have it,
    // which is waited for too: Glance gone before, it would be nowhere.)
    let until = Instant::now() + ui::note::KEPT_WITHIN;
    let kept = [ui::beside::keep_as_glance_goes(until), app().controller.keep_writing(until)];
    todo::ends(until);
    calendar::store::ends(until);
    for kept in kept.into_iter().flatten() {
        let _ = kept.recv_timeout((until + ui::note::ASIDE_WITHIN).saturating_duration_since(Instant::now()));
    }
    // (The drives' names kept as they are now: read again as Glance next starts, not found again.)
    search::keep_all();
    saved_all();
    presents::stop_started();
    journal::written();
    guard::leave();
    // The other threads end with the process.
    std::process::exit(0);
}

/// `glance.exe` started elevated (see `run`): the sensors' own program started in its place, elevated as it is.
#[cfg(windows)]
fn start_sensors_instead() {
    if !elevation::start_sensors_from_here() {
        journal::note("start: started elevated, and the sensors' program beside it could not be started");
    }
}

/// The settings to be written (the latest changed: those changed before it are not written too), and whether some
/// are being written; on a thread of their own (see `App::change`).
#[cfg(windows)]
static UNSAVED: Mutex<(Option<(settings::Settings, PathBuf)>, bool)> = Mutex::new((None, false));
#[cfg(windows)]
static SAVED: std::sync::Condvar = std::sync::Condvar::new();

/// How long the settings are tried to be read before the user is told that they cannot be.
#[cfg(windows)]
const SETTINGS_TOLD_AFTER: Duration = Duration::from_secs(10);

/// The settings kept in `config`, waited for where they cannot be read now (another program holds the file for a moment).
/// Glance does not run without them: by those it begins with, the notes would be looked for in another folder, the
/// calendars' accounts be taken for let go of, and what comes be kept where, and for as long as, the user did not say.
/// Where it takes long, the user is told, and may have it end.
#[cfg(windows)]
fn settings_at_last(config: &std::path::Path) -> Settings {
    use std::sync::atomic::{AtomicBool, Ordering};
    use windows::Win32::UI::WindowsAndMessaging::{FindWindowW, GetWindowThreadProcessId, MessageBoxW, PostMessageW, IDCANCEL, MB_ICONWARNING, MB_RETRYCANCEL, MB_SETFOREGROUND, MB_TOPMOST, WM_CLOSE};
    static WAITED_FOR: AtomicBool = AtomicBool::new(true);
    let zh = os::speaks_chinese();
    let title = windows::core::HSTRING::from(if zh { "无法读取 Glance 设置" } else { "Couldn't read Glance's settings" });
    let mut since = Instant::now();
    let mut said = false;
    let mut telling: Option<thread::JoinHandle<()>> = None;
    loop {
        match Settings::load(config) {
            Ok(settings) => {
                WAITED_FOR.store(false, Ordering::SeqCst);
                if telling.is_some_and(|telling| !telling.is_finished()) {
                    // (Nothing more to tell: this program's own box, and no other of that title.)
                    let _ = unsafe { FindWindowW(windows::core::w!("#32770"), &title) }.map(|told| unsafe {
                        let mut process = 0;
                        GetWindowThreadProcessId(told, Some(&mut process));
                        if process == std::process::id() {
                            let _ = PostMessageW(Some(told), WM_CLOSE, Default::default(), Default::default());
                        }
                    });
                }
                if said {
                    journal::note("settings: read at last");
                }
                return settings;
            }
            Err(error) if !said => {
                said = true;
                journal::note(format!("settings: they cannot be read now, waited for ({error})"));
            }
            Err(_) => {}
        }
        if since.elapsed() > SETTINGS_TOLD_AFTER && telling.as_ref().is_none_or(thread::JoinHandle::is_finished) {
            // (Waited for on, as the user chose: told again as long after.)
            if telling.take().is_some() {
                since = Instant::now();
                continue;
            }
            let title = title.clone();
            telling = thread::Builder::new().name("glance: settings not read".into()).spawn(move || {
                let text = if zh {
                    "设置文件正被其他程序占用，或无法访问。\n\n文件可以读取后，Glance 将自动启动。单击“重试”继续等待，单击“取消”退出 Glance。"
                } else {
                    "The settings file is in use by another program, or can't be accessed.\n\nGlance starts as soon as the file can be read. Select Retry to keep waiting, or Cancel to exit Glance."
                };
                let pressed = unsafe { MessageBoxW(None, &windows::core::HSTRING::from(text), &title, MB_RETRYCANCEL | MB_ICONWARNING | MB_SETFOREGROUND | MB_TOPMOST) };
                if pressed == IDCANCEL && WAITED_FOR.load(Ordering::SeqCst) {
                    journal::note("settings: not read, and Glance ended by the user");
                    journal::written();
                    std::process::exit(0);
                }
            }).ok();
        }
        thread::sleep(Duration::from_millis(500));
    }
}

/// Writes `settings` to `dir` on the thread that writes them, after those before.
#[cfg(windows)]
fn save_later(settings: settings::Settings, dir: PathBuf) {
    let mut unsaved = UNSAVED.lock().unwrap();
    let idle = unsaved.0.is_none() && !unsaved.1;
    unsaved.0 = Some((settings, dir));
    if !idle {
        return;
    }
    thread::Builder::new()
        .name("glance: settings saved".into())
        .spawn(|| loop {
            let (settings, dir) = {
                let mut unsaved = UNSAVED.lock().unwrap();
                match unsaved.0.take() {
                    Some(next) => {
                        unsaved.1 = true;
                        next
                    }
                    None => {
                        unsaved.1 = false;
                        SAVED.notify_all();
                        return;
                    }
                }
            };
            if let Err(error) = settings.save(&dir) {
                journal::note(format!("could not save settings: {error}"));
            }
        })
        .expect("a thread started");
}

/// Waits till every change is written.
#[cfg(windows)]
fn saved_all() {
    let mut unsaved = UNSAVED.lock().unwrap();
    while unsaved.0.is_some() || unsaved.1 {
        unsaved = SAVED.wait(unsaved).unwrap();
    }
}

/// `glance-sensors.exe`: the sensors, told over the link to Glance running as the user (see `sensing`).
#[cfg(windows)]
pub fn run_sensors() {
    // The one multithreaded apartment, as in `run`.
    unsafe {
        let _ = CoInitializeEx(None, COINIT_MULTITHREADED);
    }
    sensing::run();
}

/// The sensors have a program of their own on Windows alone.
#[cfg(not(windows))]
pub fn run_sensors() {
    std::process::exit(1);
}

/// `glance-cli.exe`: what Glance knows read from a terminal, or by AI tools as an MCP server (see `agent::cli`).
#[cfg(windows)]
pub fn run_cli() {
    let arguments: Vec<String> = std::env::args().skip(1).collect();
    std::process::exit(agent::cli::run(&arguments));
}

#[cfg(not(windows))]
pub fn run_cli() {
    std::process::exit(1);
}

#[cfg(target_os = "macos")]
mod mac;

#[cfg(target_os = "macos")]
pub fn run() {
    mac::run()
}

/// Glance does not run on this system yet: the Linux port comes after the
/// macOS one.
/// The process list sorted by `sort` from a panel or a widget (its header clicked): kept, as if chosen in the
/// settings, on a thread of its own (keeping it tells every window to restyle: not from theirs). Sorted again before
/// that was kept, the last sort is what is kept (see `latest`).
#[cfg(windows)]
pub fn sort_processes(sort: ui::prefs::ProcessSort) {
    static ASKED: latest::Latest<ui::prefs::ProcessSort> = latest::Latest::new();
    ASKED.ask(sort);
    thread::spawn(|| ASKED.keep(|sort| app().set_process_sort(sort)));
}

/// For tests: the folder of this test process's own among Windows' temporary files (`glance-tests`, in it the
/// process's number), where whatever a test writes goes (see `test_path`), never anywhere else there. Begun as it is
/// first asked for: the folders there of test processes that have ended let go of, and its own emptied (of a process
/// of the same number before, its number given again).
#[cfg(test)]
pub fn test_folder() -> std::path::PathBuf {
    static BEGUN: std::sync::Once = std::sync::Once::new();
    let tests = std::env::temp_dir().join("glance-tests");
    let own = tests.join(std::process::id().to_string());
    static HELD: std::sync::OnceLock<std::fs::File> = std::sync::OnceLock::new();
    BEGUN.call_once(|| {
        // (Each taken out of the way whole before it goes, by a name of this process's: one a process now numbered so
        // holds is not, its file held open, and one left so by a process that ended as it went goes as well.)
        for entry in std::fs::read_dir(&tests).into_iter().flatten().flatten() {
            let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
            if name.starts_with("gone-") {
                let _ = std::fs::remove_dir_all(entry.path());
                continue;
            }
            if !name.parse::<u32>().is_ok_and(|process| process != std::process::id() && process_ended(process)) {
                continue;
            }
            let gone = tests.join(format!("gone-{name}-{}", std::process::id()));
            if std::fs::rename(entry.path(), &gone).is_ok() {
                let _ = std::fs::remove_dir_all(&gone);
            }
        }
        let _ = std::fs::remove_dir_all(&own);
        std::fs::create_dir_all(&own).expect("the test process's own folder");
        let _ = HELD.set(held_open(&own.join("held")));
    });
    std::fs::create_dir_all(&own).expect("the test process's own folder");
    own
}

/// For tests: the file `path` opened, none other to write it, move it or take it away while it is (nor its folder).
#[cfg(all(test, windows))]
fn held_open(path: &std::path::Path) -> std::fs::File {
    use std::os::windows::fs::OpenOptionsExt;
    /// FILE_SHARE_READ.
    const READ_ALONE: u32 = 0x1;
    std::fs::OpenOptions::new().write(true).create(true).truncate(true).share_mode(READ_ALONE).open(path).expect("the test process's own folder held")
}

/// For tests: `name` in this test process's own folder (see `test_folder`).
#[cfg(test)]
pub fn test_path(name: &str) -> std::path::PathBuf {
    test_folder().join(name)
}

/// For tests: whether the process numbered `process` has ended (or there is none so numbered). One Windows refuses to
/// open runs.
#[cfg(all(test, windows))]
fn process_ended(process: u32) -> bool {
    use windows::Win32::System::Threading::{GetExitCodeProcess, OpenProcess, PROCESS_QUERY_LIMITED_INFORMATION};
    /// STILL_ACTIVE.
    const RUNNING: u32 = 259;
    match unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, process) } {
        Ok(opened) => {
            let mut code = 0u32;
            let read = unsafe { GetExitCodeProcess(opened, &mut code) };
            let _ = unsafe { windows::Win32::Foundation::CloseHandle(opened) };
            read.is_ok() && code != RUNNING
        }
        Err(error) => error.code() == windows::Win32::Foundation::E_INVALIDARG,
    }
}

#[cfg(all(test, not(windows)))]
fn held_open(path: &std::path::Path) -> std::fs::File {
    std::fs::File::create(path).expect("the test process's own folder held")
}

#[cfg(all(test, not(windows)))]
fn process_ended(process: u32) -> bool {
    (unsafe { libc::kill(process as i32, 0) }) != 0
}

/// A test process's own folder, held as it runs, is not moved away by another sweeping those of ended processes (the
/// number it has may be one of an ended process's a moment before).
#[cfg(all(test, windows))]
#[test]
fn a_test_folder_held_is_not_taken_away() {
    let own = test_folder();
    let gone = own.with_file_name(format!("gone-test-{}", std::process::id()));
    assert!(std::fs::rename(&own, &gone).is_err(), "moved while held");
    assert!(own.join("held").exists());
}

/// For tests: what is pretended shown (the notes, the station's things, the programs found, files lately) is one for
/// all of them, so a test pretending it holds this while it looks at it (tests run side by side: one pretending other
/// notes in the middle of another's made it fail now and then).
#[cfg(test)]
pub fn pretending() -> std::sync::MutexGuard<'static, ()> {
    static ONE_AT_A_TIME: std::sync::Mutex<()> = std::sync::Mutex::new(());
    ONE_AT_A_TIME.lock().unwrap_or_else(std::sync::PoisonError::into_inner)
}

#[cfg(not(any(windows, target_os = "macos")))]
pub fn run() {
    eprintln!("Glance runs on Windows for now; the macOS and Linux versions are on their way.");
    std::process::exit(1);
}
