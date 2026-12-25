//! The panel: how it is laid out and what it shows, on any platform, and how
//! each platform draws it (on Windows, Direct2D and DirectWrite on a
//! DirectComposition surface of the panel's own window).

pub mod hover_card;
#[cfg(windows)]
pub mod hidden_icons;
pub mod arrange;
#[cfg(windows)]
pub mod backdrop;
pub mod appear;
pub mod beside;
#[cfg(windows)]
pub mod outputs;
pub mod buttons;
pub mod canvas;
pub mod editor;
pub mod note;
#[cfg(windows)]
pub mod disk;
#[cfg(windows)]
pub mod history;
#[cfg(windows)]
pub mod genie;
pub mod gfx;
pub mod life;
#[cfg(windows)]
pub mod look;
pub mod forms;
#[cfg(windows)]
pub mod find;
#[cfg(windows)]
pub mod glass;
pub mod icons;
pub mod marks;
#[cfg(windows)]
pub mod keys;
#[cfg(windows)]
pub mod menu;
#[cfg(windows)]
pub mod peek;
pub mod hand;
pub mod held;
pub mod morph;
pub mod motion;
pub mod overlay;
pub mod phone_art;
pub mod pill;
pub mod prefs;
pub mod naming;
pub mod rename;
pub mod seen;
#[cfg(windows)]
pub mod render;
pub mod scene;
#[cfg(windows)]
pub(crate) mod ask;
pub(crate) mod picture;
#[cfg(windows)]
pub mod music;
#[cfg(windows)]
pub mod scroll;
pub mod settings_window;
#[cfg(windows)]
pub mod skins;
pub mod smoke;
pub mod text;
pub mod theme;
pub mod calendar;
pub mod todo;
pub mod pick;
pub mod plate;
pub mod repeat;
pub mod thumb;
#[cfg(windows)]
pub mod tip;
pub mod typing;
pub mod view;
#[cfg(windows)]
pub mod wallpaper;
#[cfg(windows)]
pub mod window;
