//! A window drawn over panes of frosted glass: the screen behind it,
//! blurred by the system's compositor as it changes (Windows 11's host
//! backdrop), under what Glance draws with Direct2D. For the overlay, which
//! floats over games and pictures that move, the menus and what floats over
//! the screen as they do (the notice at its edge, what is carried off the
//! station), each pane under its own drawing and placed as it is: turned,
//! made larger, faded.
//!
//! The glass is Glance's, not the system's: where the system frosts nothing
//! behind a window (its transparency effects turned off, or Windows 10, which
//! has no backdrop for a desktop window), the panes are frosted from a picture
//! of what is behind the window that Glance takes itself, live, as the panel's
//! glass is (see `scene`): blurred as much as the system's backdrop is, then
//! as the system's would be. (Its backdrop with the effects off was a sheet of
//! grey, the menus and the search unlike the panel they lay over.)

use std::cell::RefCell;
use std::rc::{Rc, Weak};
use std::sync::Arc;
use std::time::{Duration, Instant};

use windows::core::{implement, Interface, Result, BOOL, GUID, HSTRING, PCWSTR};
use windows::Foundation::{IPropertyValue, PropertyValue};
use windows::Graphics::DirectX::{DirectXAlphaMode, DirectXPixelFormat};
use windows::Graphics::Effects::{IGraphicsEffect, IGraphicsEffect_Impl, IGraphicsEffectSource, IGraphicsEffectSource_Impl};
use windows::Graphics::SizeInt32;
use windows::System::{DispatcherQueue, DispatcherQueueController, DispatcherQueueHandler};
use windows::UI::Composition::Desktop::DesktopWindowTarget;
use windows::UI::Composition::{
    CompositionDrawingSurface, CompositionEffectBrush, CompositionEffectFactory, CompositionEffectSourceParameter, CompositionGraphicsDevice, CompositionStretch, CompositionRoundedRectangleGeometry, CompositionSurfaceBrush, Compositor, ContainerVisual,
    SpriteVisual,
};
use windows::UI::ViewManagement::UISettings;
use windows::Win32::Foundation::{E_BOUNDS, E_INVALIDARG, HWND, LPARAM, LRESULT, POINT, RECT, WPARAM};
use windows::Win32::Graphics::Direct2D::Common::D2D1_COLOR_F;
use windows::Win32::Graphics::Direct2D::{ID2D1DeviceContext, CLSID_D2D1GaussianBlur, CLSID_D2D1Saturation, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR};
use windows::Win32::UI::Shell::{DefSubclassProc, RemoveWindowSubclass, SetWindowSubclass};
use windows::Win32::UI::WindowsAndMessaging::{GetWindowRect, IsWindowVisible, SWP_NOMOVE, SWP_NOSIZE, WINDOWPOS, WM_WINDOWPOSCHANGED};
use windows::Win32::Graphics::Dwm::{DwmSetWindowAttribute, DWMWA_USE_HOSTBACKDROPBRUSH};
use windows::Win32::System::WinRT::Composition::{ICompositionDrawingSurfaceInterop, ICompositorDesktopInterop, ICompositorInterop};
use windows::Win32::System::WinRT::Graphics::Direct2D::{IGraphicsEffectD2D1Interop, IGraphicsEffectD2D1Interop_Impl, GRAPHICS_EFFECT_PROPERTY_MAPPING};
use windows::Win32::System::WinRT::{CreateDispatcherQueueController, DispatcherQueueOptions, DQTAT_COM_NONE, DQTYPE_THREAD_CURRENT};
use windows_numerics::{Matrix3x2, Matrix4x4, Vector2, Vector3};

use super::gfx::{Frame, Gfx};

/// How much the overlay's glass blurs what is behind beyond the backdrop's own blur (a deviation, DIPs), and how much
/// colour it leaves it (1 as it is): grey, for its words over a game's colours.
pub const BLUR: f32 = 20.0;
pub const SATURATION: f32 = 0.5;

/// How much the system's backdrop has blurred what is behind a window before it is frosted (a deviation, DIPs: as its
/// acrylic is blurred): a picture Glance takes itself is blurred as much first (see `Backdrop::Picture`).
const HOST_BLUR: f32 = 30.0;

/// How often what is behind a window frosted from a picture is put together again while it is up: windows behind it
/// opened, closed or moved meanwhile (what they show changing comes as it does).
const LOOK_AGAIN: Duration = Duration::from_secs(1);

thread_local! {
    /// This thread's compositor, with the dispatcher queue it needs.
    static COMPOSITOR: RefCell<Option<(DispatcherQueueController, Compositor)>> = const { RefCell::new(None) };
    /// What is behind each of this thread's windows frosted from a picture (see `Behind`), told as a picture comes.
    static BEHIND: RefCell<Vec<Weak<RefCell<Behind>>>> = const { RefCell::new(Vec::new()) };
    /// Scenes no window of this thread uses now, each with the device it was made on, kept to be used again: each made
    /// anew holds memory the system never gives back (see `scene::Scene::fit`), and menus come and go.
    static SPARE: RefCell<Vec<(Weak<Gfx>, super::scene::Scene)>> = const { RefCell::new(Vec::new()) };
    /// The system's settings, asked whether it frosts what is behind a window (see `system_frosts`).
    static SETTINGS: Option<UISettings> = UISettings::new().ok();
}

/// Whether the system frosts what is behind a window now: its transparency effects on (as each window is drawn: the
/// user may turn them off or on while Glance runs).
fn system_frosts() -> bool {
    SETTINGS.with(|settings| settings.as_ref().and_then(|settings| settings.AdvancedEffectsEnabled().ok()).unwrap_or(true))
}

/// This thread's dispatcher queue (made with its compositor).
fn queue() -> Option<DispatcherQueue> {
    COMPOSITOR.with(|cell| cell.borrow().as_ref().and_then(|(controller, _)| controller.DispatcherQueue().ok()))
}

fn compositor() -> Result<Compositor> {
    COMPOSITOR.with(|cell| {
        if let Some((_, compositor)) = cell.borrow().as_ref() {
            return Ok(compositor.clone());
        }
        let options = DispatcherQueueOptions { dwSize: size_of::<DispatcherQueueOptions>() as u32, threadType: DQTYPE_THREAD_CURRENT, apartmentType: DQTAT_COM_NONE };
        let queue = unsafe { CreateDispatcherQueueController(options)? };
        let compositor = Compositor::new()?;
        *cell.borrow_mut() = Some((queue, compositor.clone()));
        Ok(compositor)
    })
}

/// A Direct2D effect, as the compositor takes one: its class, its
/// properties by index, and the one source it works on.
#[implement(IGraphicsEffect, IGraphicsEffectSource, IGraphicsEffectD2D1Interop)]
struct Effect {
    id: GUID,
    properties: Vec<IPropertyValue>,
    source: IGraphicsEffectSource,
}

impl IGraphicsEffect_Impl for Effect_Impl {
    fn Name(&self) -> Result<HSTRING> {
        Ok(HSTRING::new())
    }
    fn SetName(&self, _: &HSTRING) -> Result<()> {
        Ok(())
    }
}

impl IGraphicsEffectSource_Impl for Effect_Impl {}

impl IGraphicsEffectD2D1Interop_Impl for Effect_Impl {
    fn GetEffectId(&self) -> Result<GUID> {
        Ok(self.id)
    }
    fn GetNamedPropertyMapping(&self, _: &PCWSTR, _: *mut u32, _: *mut GRAPHICS_EFFECT_PROPERTY_MAPPING) -> Result<()> {
        Err(E_INVALIDARG.into())
    }
    fn GetPropertyCount(&self) -> Result<u32> {
        Ok(self.properties.len() as u32)
    }
    fn GetProperty(&self, index: u32) -> Result<IPropertyValue> {
        self.properties.get(index as usize).cloned().ok_or_else(|| E_BOUNDS.into())
    }
    fn GetSource(&self, index: u32) -> Result<IGraphicsEffectSource> {
        if index == 0 {
            Ok(self.source.clone())
        } else {
            Err(E_BOUNDS.into())
        }
    }
    fn GetSourceCount(&self) -> Result<u32> {
        Ok(1)
    }
}

/// A pane of frosted glass in a window: `size` large and its corners `radius` round (physical px), placed from its
/// corner onto the window by `at` (physical px: moved, and turned and made larger or smaller as what is drawn over it
/// is), `seen` of it shown (0 none, 1 all).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Pane {
    pub size: (f32, f32),
    pub radius: f32,
    pub at: Matrix3x2,
    pub seen: f32,
}

impl Pane {
    /// The pane under a box (`x`, `y`, `w`, `h` and its corners `radius` round, DIPs) placed onto the window by `placed`
    /// (DIPs), `px` physical px a DIP, `seen` of it shown: made as large as it is in physical px, so that it is
    /// frosted as the rest of the window's glass is (its blur made for the window's scale).
    pub fn placed(placed: Matrix3x2, (x, y, w, h): (f32, f32, f32, f32), radius: f32, px: f32, seen: f32) -> Pane {
        let at = Matrix3x2::scale(1.0 / px, 1.0 / px) * Matrix3x2::translation(x, y) * placed * Matrix3x2::scale(px, px);
        Pane { size: (w * px, h * px), radius: radius * px, at, seen }
    }
}

/// One of what a window shows, each over the one before: a pane of frosted glass (none, where nothing of it is
/// glass), and what is drawn over it, on as much of the window as `reach` says (left, top, width, height: physical px).
/// What is drawn of one is under the next's glass, as one sheet of glass is under another laid on it.
#[derive(Clone, Copy, Debug)]
pub struct Sheet {
    pub pane: Option<Pane>,
    pub reach: (i32, i32, u32, u32),
}

/// A sheet as the compositor shows it: its pane (once it has had one, where the system has a backdrop to frost) and
/// that pane's corners and how much of it shows, and what is drawn over it, on its surface (none while the window is
/// away), as large as it has been at most.
struct Layer {
    /// (Its corners rounded by a shape it is clipped to: Windows 10 has no rounded clip of a rectangle's own.)
    pane: Option<(SpriteVisual, CompositionRoundedRectangleGeometry)>,
    /// Its pane's own frosting where it is frosted from a picture, and the picture as its pane is placed over it
    /// (see `Backdrop::Picture`).
    own: Option<(CompositionEffectBrush, CompositionSurfaceBrush)>,
    seen: f32,
    content: SpriteVisual,
    surface: Option<CompositionDrawingSurface>,
    size: (u32, u32),
}

/// What a window shows: sheets, each a pane of frosted glass (where the system has a backdrop to frost; Windows 10
/// has none for a desktop window, and the panes are then left clear) under Glance's drawing.
pub struct Frosted {
    compositor: Compositor,
    _target: DesktopWindowTarget,
    root: ContainerVisual,
    layers: Vec<Layer>,
    /// Whether the system offers to frost what is behind the window (Windows 11), whether a picture of what is
    /// behind may be taken for its panes (not, once one could not be frosted), and what they are frosted from now,
    /// with the frosting made for the scale it was made for (the system's, one for all of them).
    offered: bool,
    pictured: bool,
    brush: Option<(f32, Backdrop, CompositionEffectFactory, Option<CompositionEffectBrush>)>,
    /// What its panes were last to be frosted from, made or not.
    trying: Option<Backdrop>,
    /// What is behind the window, taken for its panes while they are frosted from a picture.
    behind: Option<Rc<RefCell<Behind>>>,
    /// The device the drawing is made on.
    gfx: Rc<Gfx>,
    graphics: CompositionGraphicsDevice,
    /// Its window, whether the compositor is asked for what is behind it, and how frosted its panes are (see
    /// `set_frost`).
    hwnd: HWND,
    frosting: bool,
    frost: f32,
    /// How much it blurs what is behind beyond the backdrop's own blur (DIPs), and how much colour it leaves it.
    blur: f32,
    saturation: f32,
}

impl Frosted {
    /// The glass of `hwnd`, blurring what is behind by `blur` (DIPs) beyond the backdrop's own blur and leaving it
    /// `saturation` of its colour (1 as it is): the overlay's (`BLUR`, `SATURATION`), or the skin's of what a menu is
    /// opened on.
    pub fn new(gfx: &Rc<Gfx>, hwnd: HWND, (blur, saturation): (f32, f32)) -> Result<Self> {
        let compositor = compositor()?;
        let target = unsafe { compositor.cast::<ICompositorDesktopInterop>()?.CreateDesktopWindowTarget(hwnd, true)? };
        let root = compositor.CreateContainerVisual()?;
        target.SetRoot(&root)?;
        // The window's backdrop, offered only where the system has one.
        let backdrop = BOOL::from(true);
        let offered = unsafe { DwmSetWindowAttribute(hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &backdrop as *const _ as *const _, size_of::<BOOL>() as u32) }.is_ok();
        let graphics = graphics(&compositor, gfx)?;
        // (Told as the window is placed, by whatever places it: see `moved`.)
        let _ = unsafe { SetWindowSubclass(hwnd, Some(placed), PLACED, 0) };
        Ok(Frosted { compositor, _target: target, root, layers: Vec::new(), offered, pictured: super::scene::supported(), brush: None, trying: None, behind: None, gfx: gfx.clone(), graphics, hwnd, frosting: true, frost: 1.0, blur, saturation })
    }

    /// Draws one frame on `gfx` (the thread's device: a new one, after the
    /// last was lost, is taken up), at `scale` physical pixels per DIP, on a
    /// window `size` physical pixels large, with the glass at `pane` (left,
    /// top, width, height and corner radius, physical pixels).
    pub fn draw(&mut self, gfx: &Rc<Gfx>, size: (u32, u32), scale: f32, (left, top, width, height, radius): (f32, f32, f32, f32, f32), paint: impl FnOnce(&Frame)) -> Result<()> {
        self.draw_pane(gfx, size, scale, Pane { size: (width, height), radius, at: Matrix3x2::translation(left, top), seen: 1.0 }, paint)
    }

    /// As `draw`, the glass `pane` as it is given (placed and seen as far as it says: coming in, see `appear`).
    pub fn draw_pane(&mut self, gfx: &Rc<Gfx>, size: (u32, u32), scale: f32, pane: Pane, paint: impl FnOnce(&Frame)) -> Result<()> {
        let mut paint = Some(paint);
        self.draw_sheets(gfx, size, scale, &[Sheet { pane: Some(pane), reach: (0, 0, size.0, size.1) }], |_, frame| {
            if let Some(paint) = paint.take() {
                paint(frame);
            }
        })
    }

    /// Draws one frame of `sheets` on `gfx` (as `draw` does), the first at the bottom, on a window `size` physical
    /// pixels large: each its pane, and over it what `paint` draws for it (told which it is), from the corner of its
    /// reach.
    pub fn draw_sheets(&mut self, gfx: &Rc<Gfx>, size: (u32, u32), scale: f32, sheets: &[Sheet], mut paint: impl FnMut(usize, &Frame)) -> Result<()> {
        if !Rc::ptr_eq(gfx, &self.gfx) {
            self.graphics = graphics(&self.compositor, gfx)?;
            self.gfx = gfx.clone();
            // (Their surfaces were the device's that is gone, and what was behind was taken on it.)
            for layer in &mut self.layers {
                layer.surface = None;
            }
            self.let_behind_go();
            self.brush = None;
        }
        self.root.SetSize(Vector2 { X: size.0 as f32, Y: size.1 as f32 })?;
        let children = self.root.Children()?;
        while self.layers.len() > sheets.len() {
            let Some(layer) = self.layers.pop() else { break };
            // (Its pane is out of what is composed already while nothing is frosted.)
            if let (Some((sprite, _)), true) = (&layer.pane, self.frosting) {
                children.Remove(sprite)?;
            }
            children.Remove(&layer.content)?;
        }
        while self.layers.len() < sheets.len() {
            let content = self.compositor.CreateSpriteVisual()?;
            children.InsertAtTop(&content)?;
            self.layers.push(Layer { pane: None, own: None, seen: 0.0, content, surface: None, size: (0, 0) });
        }
        // A pane the compositor will not frost (an effect it cannot run) is
        // let go of, and the glass left clear: that is no lost device.
        if let Err(error) = self.place(scale, sheets) {
            // (Only what it was frosted from is given up: the system's backdrop is still taken where a picture could
            // not be had, and a picture where the system's could not be frosted.)
            let from = self.brush.as_ref().map(|(_, from, ..)| *from).or(self.trying);
            crate::journal::note(format!("glass: {from:?} left ({error})"));
            self.panes_gone();
            match from {
                Some(Backdrop::Host) => self.offered = false,
                Some(Backdrop::Picture) | None => self.pictured = false,
            }
            self.brush = None;
            self.let_behind_go();
        }
        for (at, (layer, sheet)) in self.layers.iter_mut().zip(sheets).enumerate() {
            let (left, top, width, height) = sheet.reach;
            // (Grown as it needs, never made smaller: what it draws moves and turns from frame to frame.)
            let size = (layer.size.0.max(width.max(1)), layer.size.1.max(height.max(1)));
            let pixels = SizeInt32 { Width: size.0 as i32, Height: size.1 as i32 };
            let surface = match &layer.surface {
                Some(surface) => {
                    if layer.size != size {
                        surface.Resize(pixels)?;
                    }
                    surface.clone()
                }
                None => {
                    let surface = self.graphics.CreateDrawingSurface2(pixels, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
                    layer.content.SetBrush(&self.compositor.CreateSurfaceBrushWithSurface(&surface)?)?;
                    layer.surface = Some(surface.clone());
                    surface
                }
            };
            layer.size = size;
            layer.content.SetOffset(Vector3 { X: left as f32, Y: top as f32, Z: 0.0 })?;
            layer.content.SetSize(Vector2 { X: size.0 as f32, Y: size.1 as f32 })?;
            let interop: ICompositionDrawingSurfaceInterop = surface.cast()?;
            // Drawn apart first, and put on the surface only once drawn whole (see `Frame::apart`).
            let frame = Frame::whole(gfx, size, scale, |frame| paint(at, frame))?;
            let mut offset = POINT::default();
            let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
            // (The surface's drawing ended whatever became of the putting: left begun, nothing more was drawn on it.)
            let put = frame.put(&dc, offset);
            let ended = unsafe { interop.EndDraw() };
            put?;
            ended?;
        }
        Ok(())
    }

    /// Puts each sheet's pane where it says, frosted for `scale` (see `frost`), as much of it shown as it says and the
    /// glass is frosted (see `set_frost`); a sheet with none, its pane (had before) hidden.
    fn place(&mut self, scale: f32, sheets: &[Sheet]) -> Result<()> {
        // (What it is frosted from now: the system's backdrop where it frosts, else a picture of what is behind.)
        let backdrop = if self.offered && system_frosts() {
            Some(Backdrop::Host)
        } else if self.pictured {
            Some(Backdrop::Picture)
        } else {
            None
        };
        self.trying = backdrop;
        if self.brush.as_ref().map(|(made, from, ..)| (*made, *from)) != backdrop.map(|from| (scale, from)) {
            // (Frosted anew: its panes made again with it.)
            self.panes_gone();
            self.brush = None;
            if backdrop != Some(Backdrop::Picture) {
                self.let_behind_go();
            }
            if let Some(from) = backdrop {
                let factory = said(frosting(&self.compositor, scale, from, (self.blur, self.saturation)), "its frosting made")?;
                let shared = match from {
                    Backdrop::Host => {
                        let brush = factory.CreateBrush()?;
                        brush.SetSourceParameter(&HSTRING::from("backdrop"), &self.compositor.CreateHostBackdropBrush()?)?;
                        Some(brush)
                    }
                    Backdrop::Picture => None,
                };
                self.brush = Some((scale, from, factory, shared));
            }
        }
        let Some((from, factory, shared)) = self.brush.as_ref().map(|(_, from, factory, shared)| (*from, factory.clone(), shared.clone())) else { return Ok(()) };
        let picture = match from {
            Backdrop::Host => None,
            // (Nothing frosted, nothing of what is behind taken: its panes are made as it is frosted again.)
            Backdrop::Picture if !self.frosting => return Ok(()),
            Backdrop::Picture => {
                if self.behind.is_none() {
                    // (No scene of what is behind to be had: its panes clear, and not asked again.)
                    let behind = Behind::new(self.hwnd, &self.gfx, &self.graphics).map_err(|error| windows::core::Error::new(error.code(), format!("no picture of what is behind: {}", error.message())))?;
                    let behind = Rc::new(RefCell::new(behind));
                    BEHIND.with(|all| all.borrow_mut().push(Rc::downgrade(&behind)));
                    self.behind = Some(behind);
                }
                let behind = self.behind.as_ref().expect("made above");
                let mut behind = behind.borrow_mut();
                behind.look();
                Some((behind.surface.clone(), behind.from(self.hwnd)))
            }
        };
        let children = said(self.root.Children(), "its visuals")?;
        for (layer, sheet) in self.layers.iter_mut().zip(sheets) {
            let Some(pane) = sheet.pane else {
                if let Some((sprite, _)) = &layer.pane {
                    sprite.SetIsVisible(false)?;
                }
                continue;
            };
            let (sprite, shape) = match &layer.pane {
                Some(made) => made,
                None => {
                    let sprite = said(self.compositor.CreateSpriteVisual(), "a pane made")?;
                    let shape = said(self.compositor.CreateRoundedRectangleGeometry(), "a pane's shape made")?;
                    said(sprite.SetClip(&said(self.compositor.CreateGeometricClipWithGeometry(&shape), "a pane's shape made")?), "a pane's shape put")?;
                    match (&shared, &picture) {
                        (Some(brush), _) => sprite.SetBrush(brush)?,
                        (None, Some((surface, _))) => {
                            // (Its own: the picture is placed under each pane as the pane is placed.)
                            let source = said(self.compositor.CreateSurfaceBrushWithSurface(surface), "the picture's brush made")?;
                            said(source.SetStretch(CompositionStretch::None), "the picture placed")?;
                            said(source.SetHorizontalAlignmentRatio(0.0), "the picture placed")?;
                            said(source.SetVerticalAlignmentRatio(0.0), "the picture placed")?;
                            let brush = said(factory.CreateBrush(), "the pane's frosting made")?;
                            said(brush.SetSourceParameter(&HSTRING::from("backdrop"), &source), "the picture frosted")?;
                            said(sprite.SetBrush(&brush), "the pane frosted")?;
                            layer.own = Some((brush, source));
                        }
                        (None, None) => {}
                    }
                    if self.frosting {
                        said(children.InsertBelow(&sprite, &layer.content), "a pane put under its drawing")?;
                    }
                    layer.pane.insert((sprite, shape))
                }
            };
            // (The picture where the screen is behind the pane, however the pane is placed: drawn from the corner of
            // what it stands for, which is `from` the window's.)
            if let (Some((_, source)), Some((_, from))) = (&layer.own, &picture) {
                said(source.SetTransformMatrix(Matrix3x2::translation(from.0, from.1) * inverse(pane.at)), "the picture placed under the pane")?;
            }
            layer.seen = pane.seen.clamp(0.0, 1.0);
            said(sprite.SetIsVisible(true), "a pane shown")?;
            said(sprite.SetOpacity(self.frost * layer.seen), "a pane shown")?;
            said(sprite.SetSize(Vector2 { X: pane.size.0, Y: pane.size.1 }), "a pane sized")?;
            said(sprite.SetTransformMatrix(four_by_four(pane.at)), "a pane placed")?;
            said(shape.SetSize(Vector2 { X: pane.size.0, Y: pane.size.1 }), "a pane's shape sized")?;
            said(shape.SetCornerRadius(Vector2 { X: pane.radius, Y: pane.radius }), "a pane's corners rounded")?;
        }
        Ok(())
    }

    /// How frosted the glass is: 1, the screen behind blurred; 0, as it
    /// is (the frosting gone, what is drawn over it standing).
    ///
    /// With no frosting at all the compositor is not asked for what is
    /// behind the window, and the panes are out of what it composes: asked,
    /// it must draw the game behind into the window every frame, which
    /// costs the game frames whether or not any of it then shows.
    pub fn set_frost(&mut self, frost: f32) {
        if !self.offered && !self.pictured {
            return;
        }
        let frost = frost.clamp(0.0, 1.0);
        self.frost = frost;
        let wanted = frost > 0.0;
        if wanted != self.frosting {
            if self.offered {
                let asked = BOOL::from(wanted);
                let _ = unsafe { DwmSetWindowAttribute(self.hwnd, DWMWA_USE_HOSTBACKDROPBRUSH, &asked as *const _ as *const _, size_of::<BOOL>() as u32) };
            }
            // (Nothing frosted, nothing of what is behind taken for it, and looked at again as soon as it is.)
            if !wanted {
                self.rest_behind();
            } else if let Some(behind) = &self.behind {
                if let Ok(mut behind) = behind.try_borrow_mut() {
                    behind.look();
                }
            }
            if let Ok(children) = self.root.Children() {
                for layer in &self.layers {
                    if let Some((sprite, _)) = &layer.pane {
                        let _ = if wanted { children.InsertBelow(sprite, &layer.content) } else { children.Remove(sprite) };
                    }
                }
            }
            self.frosting = wanted;
        }
        for layer in &self.layers {
            if let Some((sprite, _)) = &layer.pane {
                let _ = sprite.SetOpacity(frost * layer.seen);
            }
        }
    }

    /// Lets go of the drawing memory while the window is away, and looks no more at what is behind it.
    pub fn release(&mut self) {
        for layer in &mut self.layers {
            if layer.surface.take().is_some() {
                let _ = layer.content.SetBrush(None);
            }
        }
        self.rest_behind();
    }

    /// Its panes gone from what is composed, to be made again as they are next placed.
    fn panes_gone(&mut self) {
        let Ok(children) = self.root.Children() else { return };
        for layer in &mut self.layers {
            layer.own = None;
            if let (Some((sprite, _)), true) = (layer.pane.take(), self.frosting) {
                let _ = children.Remove(&sprite);
            }
        }
    }

    /// What is behind it no longer put together, till it is drawn again (see `Behind::look`).
    fn rest_behind(&mut self) {
        if let Some(behind) = &self.behind {
            if let Ok(mut behind) = behind.try_borrow_mut() {
                behind.rest();
            }
        }
    }

    /// What is behind it let go of: its scene kept for another window of the thread (see `SPARE`).
    fn let_behind_go(&mut self) {
        let Some(behind) = self.behind.take() else { return };
        if let Ok(behind) = Rc::try_unwrap(behind) {
            let Behind { mut scene, gfx, .. } = behind.into_inner();
            scene.rest();
            SPARE.with(|spare| {
                let mut spare = spare.borrow_mut();
                // (Those of a device gone, gone with it now, not when a scene is next wanted.)
                spare.retain(|(on, _)| on.strong_count() > 0);
                spare.push((Rc::downgrade(&gfx), scene));
            });
        }
    }
}

impl Drop for Frosted {
    fn drop(&mut self) {
        let _ = unsafe { RemoveWindowSubclass(self.hwnd, Some(placed), PLACED) };
        self.let_behind_go();
    }
}

/// Which of a window's subclasses tells its glass the window was placed (see `placed`).
const PLACED: usize = 0x6c61_7373;

/// A window with glass moved or resized: what is behind it followed there (see `moved`).
unsafe extern "system" fn placed(hwnd: HWND, message: u32, wparam: WPARAM, lparam: LPARAM, _: usize, _: usize) -> LRESULT {
    if message == WM_WINDOWPOSCHANGED {
        let pos = unsafe { &*(lparam.0 as *const WINDOWPOS) };
        if !pos.flags.contains(SWP_NOMOVE) || !pos.flags.contains(SWP_NOSIZE) {
            moved(hwnd);
        }
    }
    unsafe { DefSubclassProc(hwnd, message, wparam, lparam) }
}

/// What a window's panes are frosted from: the system's backdrop of what is behind the window (Windows 11, its
/// transparency effects on), or a picture of what is behind it that Glance takes itself (see `Behind`), blurred first
/// as much as the system's backdrop is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Backdrop {
    Host,
    Picture,
}

/// What is behind a window whose panes are frosted from a picture: a scene of it (see `scene`), and the picture last
/// taken, on a surface the panes' frosting is drawn from.
struct Behind {
    hwnd: HWND,
    scene: super::scene::Scene,
    gfx: Rc<Gfx>,
    surface: CompositionDrawingSurface,
    /// How large the surface is (physical px).
    size: (i32, i32),
    /// What the picture on the surface stands for, from its corner (physical screen px): the window as it was when
    /// last asked for.
    area: RECT,
    /// When what is behind was last put together for it, none while it rests.
    arranged: Option<Instant>,
}

impl Behind {
    /// What is behind `hwnd`, its scene one kept (made on `gfx`'s device) or made anew, its picture on a surface of
    /// `graphics`'. None where no scene can be had.
    fn new(hwnd: HWND, gfx: &Rc<Gfx>, graphics: &CompositionGraphicsDevice) -> Result<Behind> {
        let area = window_rect(hwnd);
        let kept = SPARE.with(|spare| {
            let mut spare = spare.borrow_mut();
            // (Those of a device gone, gone with it.)
            spare.retain(|(on, _)| on.strong_count() > 0);
            let at = spare.iter().position(|(on, _)| on.upgrade().is_some_and(|on| Rc::ptr_eq(&on, gfx)))?;
            Some(spare.swap_remove(at).1)
        });
        let scene = match kept {
            Some(scene) => scene,
            None => {
                // (A picture come, or what is behind changed: told on this thread, as its messages are seen.)
                let queue = queue().ok_or_else(|| windows::core::Error::new(E_INVALIDARG, "no dispatcher queue"))?;
                let wake: Arc<dyn Fn() + Send + Sync> = Arc::new(move || {
                    let _ = queue.TryEnqueue(&DispatcherQueueHandler::new(|| {
                        taken();
                        Ok(())
                    }));
                });
                super::scene::Scene::new(area, wake, gfx).ok_or_else(|| windows::core::Error::new(E_INVALIDARG, "no scene"))?
            }
        };
        let surface = graphics.CreateDrawingSurface2(SizeInt32 { Width: 1, Height: 1 }, DirectXPixelFormat::B8G8R8A8UIntNormalized, DirectXAlphaMode::Premultiplied)?;
        Ok(Behind { hwnd, scene, gfx: gfx.clone(), surface, size: (1, 1), area: RECT::default(), arranged: None })
    }

    /// Asked for where its window is now: what is behind put together again where the window has moved, or a while
    /// has gone by, and a picture of it wanted. The window not shown yet, the screen there is copied at once (it is
    /// what is behind), so that its glass is frosted from its first frame.
    fn look(&mut self) {
        self.follow(self.arranged.is_none());
    }

    /// What is behind put together again where its window is now, if it has moved (or was resized) since, a while
    /// has gone by (other windows behind it may have moved), or `anyway`, and a picture of it wanted. The window not
    /// shown yet, the screen there is copied at once (it is what is behind), so that its glass is frosted from its
    /// first frame.
    fn follow(&mut self, anyway: bool) {
        let rect = window_rect(self.hwnd);
        let wanted = ((rect.right - rect.left).max(1), (rect.bottom - rect.top).max(1));
        // (A surface not grown as asked is asked again the next time, wherever the window is then.)
        if wanted.0 > self.size.0 || wanted.1 > self.size.1 {
            let size = (wanted.0.max(self.size.0), wanted.1.max(self.size.1));
            if self.surface.Resize(SizeInt32 { Width: size.0, Height: size.1 }).is_ok() {
                self.size = size;
            }
        }
        let moved = rect != self.area;
        self.area = rect;
        if moved || anyway || self.arranged.is_none_or(|at| at.elapsed() >= LOOK_AGAIN) {
            self.scene.arrange(rect, self.hwnd);
            self.scene.want(false);
            self.arranged = Some(Instant::now());
            if !unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
                if let Some(capture) = super::backdrop::Capture::take(rect) {
                    let _ = self.put(&capture);
                }
            }
        }
    }

    /// Where the corner of what the picture stands for is from the window's corner (physical px).
    fn from(&self, hwnd: HWND) -> (f32, f32) {
        let window = window_rect(hwnd);
        ((self.area.left - window.left) as f32, (self.area.top - window.top) as f32)
    }

    /// A picture of what is behind come, put where the panes are frosted from; what is behind changed meanwhile,
    /// another wanted while the window is up (live, as the system's backdrop is), else nothing more put together.
    /// The window moved meanwhile (by whatever moved it), or a while gone by, what is behind is put together again
    /// for where it is now, as it is when drawn.
    fn taken(&mut self) {
        if let Some(capture) = self.scene.ready() {
            let _ = self.put(&capture);
        }
        if self.scene.fresh() && self.arranged.is_some() {
            if unsafe { IsWindowVisible(self.hwnd) }.as_bool() {
                self.follow(false);
                self.scene.want(false);
            } else {
                self.rest();
            }
        }
    }

    /// Nothing of what is behind put together till it is asked for again.
    fn rest(&mut self) {
        if self.arranged.take().is_some() {
            self.scene.rest();
        }
    }

    /// `capture` drawn on the surface, where it was taken from the corner of what the surface stands for.
    fn put(&self, capture: &super::backdrop::Capture) -> Result<()> {
        let interop: ICompositionDrawingSurfaceInterop = self.surface.cast()?;
        let mut offset = POINT::default();
        let dc: ID2D1DeviceContext = unsafe { interop.BeginDraw(None, &mut offset)? };
        let drawn = (|| -> Result<()> {
            let bitmap = capture.bitmap(&dc, 1.0)?;
            unsafe {
                dc.SetDpi(96.0, 96.0);
                dc.SetTransform(&Matrix3x2::translation(offset.x as f32, offset.y as f32));
                dc.Clear(Some(&D2D1_COLOR_F { r: 0.0, g: 0.0, b: 0.0, a: 0.0 }));
                let at = Vector2 { X: (capture.rect.left - self.area.left) as f32, Y: (capture.rect.top - self.area.top) as f32 };
                dc.DrawImage(&bitmap, Some(&at), None, D2D1_INTERPOLATION_MODE_NEAREST_NEIGHBOR, Default::default());
            }
            Ok(())
        })();
        let ended = unsafe { interop.EndDraw() };
        drawn?;
        ended
    }
}

/// `hwnd` placed (told by `placed`, whatever placed it): what is behind it, while it is taken, taken for where it is now,
/// before it is shown there (a menu or card is drawn before it is placed).
pub fn moved(hwnd: HWND) {
    let all: Vec<Rc<RefCell<Behind>>> = BEHIND.with(|all| all.borrow().iter().filter_map(Weak::upgrade).collect());
    for behind in all {
        if let Ok(mut behind) = behind.try_borrow_mut() {
            if behind.hwnd == hwnd && behind.arranged.is_some() {
                behind.follow(false);
            }
        }
    }
}

/// A picture of what is behind come for one of this thread's windows (see `Behind::new`): each told.
fn taken() {
    let all: Vec<Rc<RefCell<Behind>>> = BEHIND.with(|all| {
        let mut all = all.borrow_mut();
        all.retain(|behind| behind.strong_count() > 0);
        all.iter().filter_map(Weak::upgrade).collect()
    });
    for behind in all {
        // (One being asked for meanwhile is asked again as it is drawn.)
        if let Ok(mut behind) = behind.try_borrow_mut() {
            behind.taken();
        }
    }
}

/// `result`, its error saying what was being done (`what`): for the journal, where the glass is left clear.
fn said<T>(result: Result<T>, what: &str) -> Result<T> {
    result.map_err(|error| windows::core::Error::new(error.code(), format!("{what}: {}", error.message())))
}

/// Where `hwnd` is on the screen (physical px).
fn window_rect(hwnd: HWND) -> RECT {
    let mut rect = RECT::default();
    let _ = unsafe { GetWindowRect(hwnd, &mut rect) };
    rect
}

/// The placing that undoes `m`.
fn inverse(m: Matrix3x2) -> Matrix3x2 {
    let det = m.M11 * m.M22 - m.M12 * m.M21;
    if det == 0.0 {
        return Matrix3x2::identity();
    }
    let (a, b, c, d) = (m.M22 / det, -m.M12 / det, -m.M21 / det, m.M11 / det);
    Matrix3x2 { M11: a, M12: b, M21: c, M22: d, M31: -(m.M31 * a + m.M32 * c), M32: -(m.M31 * b + m.M32 * d) }
}

/// How what is behind is frosted: blurred further by `blur` (DIPs) at `scale`, `saturation` of its colour left; a
/// picture Glance took blurred first as much as the system's backdrop is (see `HOST_BLUR`), as one blur.
fn frosting(compositor: &Compositor, scale: f32, from: Backdrop, (blur, saturation): (f32, f32)) -> Result<CompositionEffectFactory> {
    let blur = match from {
        Backdrop::Host => blur,
        Backdrop::Picture => (HOST_BLUR * HOST_BLUR + blur * blur).sqrt(),
    };
    let single = |v: f32| -> Result<IPropertyValue> { PropertyValue::CreateSingle(v)?.cast() };
    let whole = |v: u32| -> Result<IPropertyValue> { PropertyValue::CreateUInt32(v)?.cast() };
    let backdrop: IGraphicsEffectSource = CompositionEffectSourceParameter::Create(&HSTRING::from("backdrop"))?.cast()?;
    let softened: IGraphicsEffect = Effect { id: CLSID_D2D1Saturation, properties: vec![single(saturation)?], source: backdrop }.into();
    // Blurred with its edges hard: the pane's rim is not darkened by
    // the transparent nothing past it.
    let blurred: IGraphicsEffect = Effect { id: CLSID_D2D1GaussianBlur, properties: vec![single(blur * scale)?, whole(1)?, whole(1)?], source: softened.cast()? }.into();
    compositor.CreateEffectFactory(&blurred)
}

/// A placing in the plane (`Matrix3x2`) as the compositor places a visual: its z left as it is.
fn four_by_four(m: Matrix3x2) -> Matrix4x4 {
    Matrix4x4 {
        M11: m.M11,
        M12: m.M12,
        M13: 0.0,
        M14: 0.0,
        M21: m.M21,
        M22: m.M22,
        M23: 0.0,
        M24: 0.0,
        M31: 0.0,
        M32: 0.0,
        M33: 1.0,
        M34: 0.0,
        M41: m.M31,
        M42: m.M32,
        M43: 0.0,
        M44: 1.0,
    }
}

/// The compositor's drawing device on `gfx`'s Direct2D device.
fn graphics(compositor: &Compositor, gfx: &Gfx) -> Result<CompositionGraphicsDevice> {
    unsafe { compositor.cast::<ICompositorInterop>()?.CreateGraphicsDevice(&gfx.device) }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A pane placed as a menu comes in (made larger, moved), and turned: the picture under it, placed by what undoes
    /// its placing, lies where the screen is behind it (a point of the window comes back to itself).
    #[test]
    fn the_picture_under_a_pane_lies_where_the_screen_is() {
        let placings = [
            Matrix3x2::scale(0.96, 0.96) * Matrix3x2::translation(24.0, 40.0),
            Matrix3x2::rotation(12.0) * Matrix3x2::translation(-3.0, 7.5),
            Matrix3x2::identity(),
        ];
        for at in placings {
            let both = inverse(at) * at;
            for (got, want) in [(both.M11, 1.0), (both.M12, 0.0), (both.M21, 0.0), (both.M22, 1.0), (both.M31, 0.0), (both.M32, 0.0)] {
                assert!((got - want).abs() < 1e-4, "{both:?}");
            }
        }
    }
}
