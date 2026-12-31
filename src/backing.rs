//! The same live glass as the taskbar, placed behind one of our windows.
//!
//! The overlay's own window keeps the text, icons and lighting. This one only holds what the system
//! compositor blurs, and lets every click through. Without it the painted glass still works.
use crate::glass;
use livepixel_compose::{Backdrop, Gfx, Glass, GlassStyle, Layer, Shape};
use livepixel_motion::Spring;
use livepixel_shapes::{color::rgb, color::Palette, rect};
use std::{cell::RefCell, rc::Rc, time::Instant};
use windows::{
    core::{w, Interface, PCWSTR},
    System::DispatcherQueueController,
    Win32::{
        Foundation::*,
        Graphics::Dwm::*,
        System::{
            LibraryLoader::GetModuleHandleW,
            WinRT::{Composition::ICompositorDesktopInterop, *},
        },
        UI::WindowsAndMessaging::*,
    },
    UI::Composition::{Desktop::DesktopWindowTarget, ContainerVisual},
};
const CLASS: PCWSTR = w!("LivePixel.Glass");
struct Kit {
    gfx: Rc<Gfx>,
    _queue: DispatcherQueueController,
}
thread_local! {static KIT:RefCell<Option<Kit>>=const{RefCell::new(None)};}

unsafe extern "system" fn proc(h: HWND, m: u32, w: WPARAM, l: LPARAM) -> LRESULT {
    match m {
        WM_NCHITTEST => LRESULT(HTTRANSPARENT as isize),
        _ => DefWindowProcW(h, m, w, l),
    }
}
/// Call once on the interface thread. Reports whether live glass is available.
pub fn start() -> bool {
    let made = unsafe {
        (|| -> windows::core::Result<Kit> {
            let queue = CreateDispatcherQueueController(DispatcherQueueOptions {
                dwSize: std::mem::size_of::<DispatcherQueueOptions>() as u32,
                threadType: DQTYPE_THREAD_CURRENT,
                apartmentType: DQTAT_COM_STA,
            })?;
            let gfx = Gfx::new()?;
            RegisterClassW(&WNDCLASSW {
                hInstance: GetModuleHandleW(None)?.into(),
                lpszClassName: CLASS,
                lpfnWndProc: Some(proc),
                ..Default::default()
            });
            Ok(Kit { gfx, _queue: queue })
        })()
    };
    let ok = made.is_ok();
    KIT.with_borrow_mut(|k| *k = made.ok());
    glass::set_live(ok);
    ok
}
/// Release the compositor before COM shuts down.
pub fn finish() {
    KIT.with_borrow_mut(|k| *k = None);
    glass::set_live(false);
}

struct Pane {
    hwnd: HWND,
    _target: DesktopWindowTarget,
    _root: ContainerVisual,
    glass: Glass,
    reach: i32,
    /// The corner its shadow was made for, and the shadows made so far.
    corner: i32,
    shadows: Vec<(i32, GlassStyle)>,
    look: (u32, u64),
    frame: (i32, i32, i32, i32),
    at: (i32, i32, i32, i32, i32),
}
impl Pane {
    /// The shadow for this corner.
    fn dress(&mut self, corner: i32, scale: f32) {
        if self.corner == corner {
            return;
        }
        if !self.shadows.iter().any(|s| s.0 == corner) {
            if let Ok(made) = style(corner, scale) {
                self.shadows.push((corner, made))
            }
        }
        if let Some(s) = self.shadows.iter().find(|s| s.0 == corner) {
            let _ = self.glass.shade(&s.1);
            self.corner = corner
        }
    }
}
impl Drop for Pane {
    fn drop(&mut self) {
        unsafe {
            let _ = DestroyWindow(self.hwnd);
        }
    }
}
/// Few steps, so that a growing island does not make a shadow for every frame.
fn corner(radius: i32, scale: f32) -> i32 {
    let r = radius as f32 / scale;
    match r {
        ..=24. => 18,
        ..=34. => 30,
        ..=60. => 41,
        _ => r.floor() as i32 - 1,
    }
}
fn style(corner: i32, scale: f32) -> windows::core::Result<GlassStyle> {
    let gfx = KIT
        .with_borrow(|k| k.as_ref().map(|k| k.gfx.clone()))
        .ok_or_else(windows::core::Error::empty)?;
    let (dark, _, solid) = glass::material();
    let backdrop = if solid { Backdrop::Solid } else { Backdrop::Live };
    GlassStyle::rounded(&gfx, backdrop, scale, if dark { 0.16 } else { 0.11 }, corner as f32)
}
pub fn gfx() -> Option<Rc<Gfx>> {
    KIT.with_borrow(|k| k.as_ref().map(|k| k.gfx.clone()))
}
/// A picture on the glass, moved by the compositor.
pub fn picture(gfx: &Rc<Gfx>, px: &(u32, u32, Vec<u8>)) -> windows::core::Result<Layer> {
    let layer = gfx.layer()?;
    repaint(&layer, px)?;
    Ok(layer)
}
pub fn repaint(layer: &Layer, (w, h, px): &(u32, u32, Vec<u8>)) -> windows::core::Result<()> {
    layer.paint(*w as f32, *h as f32, 1., |p| p.raw(*w, *h, px))
}
/// How the glass gets somewhere.
pub struct Way {
    /// The point of it that stays put while it grows.
    pub anchor: (f32, f32),
    /// Start as a small circle here, this wide.
    pub from: Option<(POINT, f32)>,
    pub spring: Option<Spring>,
}
#[derive(Default)]
pub struct Backing {
    pane: Option<Pane>,
    visible: bool,
    made: u64,
}
impl Backing {
    /// Changes when the glass was made anew and what was on it is gone.
    pub fn made(&self) -> u64 {
        self.made
    }
    #[cfg(test)]
    pub fn window(&self) -> Option<HWND> {
        self.pane.as_ref().map(|p| p.hwnd)
    }
    pub fn glass(&self) -> Option<&Glass> {
        self.pane.as_ref().map(|p| &p.glass)
    }
    /// The desktop position of the glass's own origin.
    pub fn origin(&self) -> (i32, i32) {
        self.pane.as_ref().map_or((0, 0), |p| (p.frame.0, p.frame.1))
    }
    /// Make the glass now, which takes longest, and show nothing yet. False where there is none.
    pub fn ready(&mut self, content: HWND, at: POINT, size: (f32, f32), radius: f32, scale: f32) -> bool {
        if !glass::live() {
            return false;
        }
        let look = (scale.to_bits(), glass::revision());
        if self.pane.as_ref().is_some_and(|p| p.look != look) {
            self.pane = None;
            self.visible = false;
        }
        if self.pane.is_none() {
            let px = |v: f32| (v * scale).round() as i32;
            self.pane = unsafe { Self::create(content, (at.x, at.y, px(size.0), px(size.1), px(radius)), scale, look) }.ok();
            self.made += 1;
        }
        self.pane.is_some()
    }
    /// As `place`, but the compositor does the moving, at the rate of the screen.
    #[allow(clippy::too_many_arguments)]
    pub fn glide(&mut self, content: HWND, at: POINT, size: (f32, f32), radius: f32, scale: f32, way: Way) -> bool {
        if !glass::live() {
            return false;
        }
        let shape = (
            at.x,
            at.y,
            (size.0 * scale).round() as i32,
            (size.1 * scale).round() as i32,
            (radius * scale).round() as i32,
        );
        let look = (scale.to_bits(), glass::revision());
        if self.pane.as_ref().is_some_and(|p| p.look != look) {
            self.pane = None;
            self.visible = false;
        }
        let new = self.pane.is_none();
        if new {
            self.pane = unsafe { Self::create(content, shape, scale, look) }.ok();
            self.made += 1;
            // Made now, or the first opening would stop for each of them.
            if let Some(p) = self.pane.as_mut().filter(|_| way.from.is_none()) {
                for corner in [18, 30, 41] {
                    if !p.shadows.iter().any(|s| s.0 == corner) {
                        p.shadows.extend(style(corner, scale).ok().map(|s| (corner, s)))
                    }
                }
            }
        }
        let Some(p) = &mut self.pane else {
            // Painted glass takes over for the rest of this run.
            glass::set_live(false);
            return false;
        };
        let (x, y, w, h, r) = shape;
        let (fx, fy, fw, fh) = p.frame;
        let need = p.reach;
        if x - need < fx || y - need < fy || x + w + need > fx + fw || y + h + need > fy + fh {
            p.frame = Self::frame(shape, need);
            let (nx, ny, fw, fh) = p.frame;
            // What is on its way stays where it is on the screen.
            let mut now = p.glass.shape(Instant::now());
            now.rect.x += (fx - nx) as f32;
            now.rect.y += (fy - ny) as f32;
            let _ = p.glass.move_to(now, None);
            unsafe {
                let _ = SetWindowPos(p.hwnd, None, nx, ny, fw, fh, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW);
            }
            let _ = p.glass.resize_overlay(fw as f32, fh as f32);
        }
        let _ = p.glass.set_anchor(way.anchor.0, way.anchor.1);
        let circle = w == h;
        // A circle swings a little past its size and has to stay round there.
        let radius = if circle { r as f32 * 1.4 } else { r as f32 };
        if let Some((from, wide)) = way.from {
            let _ = p.glass.move_to(
                Shape {
                    rect: rect((from.x - p.frame.0) as f32 - wide / 2., (from.y - p.frame.1) as f32 - wide / 2., wide, wide),
                    radius,
                },
                None,
            );
        }
        let to = Shape {
            rect: rect((x - p.frame.0) as f32, (y - p.frame.1) as f32, w as f32, h as f32),
            radius,
        };
        let _ = p.glass.move_to(to, if new && way.from.is_none() { None } else { way.spring });
        p.at = shape;
        if circle || way.spring.is_none() || new {
            p.dress(corner(r, scale), scale)
        }
        let _ = p.glass.show();
        if !self.visible {
            self.visible = true;
            self.under(content);
            unsafe {
                if let Some(p) = &self.pane {
                    let _ = ShowWindow(p.hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
        true
    }
    /// While it grows, the shadow keeps to the corner. False once it has arrived.
    pub fn follow(&mut self, now: Instant, scale: f32) -> bool {
        let Some(p) = &mut self.pane else { return false };
        let s = p.glass.shape(now);
        p.dress(corner(s.radius.min(s.rect.h / 2.).round() as i32, scale), scale);
        !p.glass.settled(now)
    }
    /// Put the glass right behind `content`. All numbers are desktop pixels.
    pub fn place(&mut self, content: HWND, at: POINT, size: (f32, f32), radius: f32, scale: f32) {
        if !glass::live() {
            return;
        }
        let shape = (
            at.x,
            at.y,
            (size.0 * scale).round() as i32,
            (size.1 * scale).round() as i32,
            (radius * scale).round() as i32,
        );
        let look = (scale.to_bits(), glass::revision());
        if self.pane.as_ref().is_some_and(|p| p.look != look) {
            self.pane = None;
            self.visible = false;
        }
        if self.pane.is_none() {
            self.pane = unsafe { Self::create(content, shape, scale, look) }.ok();
            if self.pane.is_none() {
                // Painted glass takes over for the rest of this run.
                glass::set_live(false);
                return;
            }
        }
        let Some(p) = &mut self.pane else { return };
        if p.at != shape {
            let (x, y, w, h, r) = shape;
            let (fx, fy, fw, fh) = p.frame;
            let need = p.reach;
            if x - need < fx || y - need < fy || x + w + need > fx + fw || y + h + need > fy + fh {
                p.frame = Self::frame(shape, need);
                let (fx, fy, fw, fh) = p.frame;
                unsafe {
                    let _ = SetWindowPos(p.hwnd, None, fx, fy, fw, fh, SWP_NOACTIVATE | SWP_NOZORDER | SWP_NOREDRAW);
                }
                let _ = p.glass.resize_overlay(fw as f32, fh as f32);
            }
            let _ = p.glass.move_to(
                Shape {
                    rect: rect((x - p.frame.0) as f32, (y - p.frame.1) as f32, w as f32, h as f32),
                    radius: r as f32,
                },
                None,
            );
            p.at = shape;
            p.dress(corner(r, scale), scale)
        }
        if !self.visible {
            self.visible = true;
            self.under(content);
            unsafe {
                if let Some(p) = &self.pane {
                    let _ = ShowWindow(p.hwnd, SW_SHOWNOACTIVATE);
                }
            }
        }
    }
    /// Keep the glass directly below its window after that one was raised.
    pub fn under(&self, content: HWND) {
        if let (Some(p), true) = (&self.pane, self.visible) {
            unsafe {
                let _ = SetWindowPos(p.hwnd, Some(content), 0, 0, 0, 0, SWP_NOMOVE | SWP_NOSIZE | SWP_NOACTIVATE | SWP_NOREDRAW);
            }
        }
    }
    pub fn hide(&mut self) {
        if std::mem::take(&mut self.visible) {
            if let Some(p) = &self.pane {
                unsafe {
                    let _ = ShowWindow(p.hwnd, SW_HIDE);
                }
            }
        }
    }
    // Room to grow, so that an animation does not resize a window on every frame.
    fn frame((x, y, w, h, _): (i32, i32, i32, i32, i32), reach: i32) -> (i32, i32, i32, i32) {
        let slack = reach + reach.max(1) * 5;
        (x - slack, y - slack, w + 2 * slack, h + 2 * slack)
    }
    unsafe fn create(content: HWND, shape: (i32, i32, i32, i32, i32), scale: f32, look: (u32, u64)) -> windows::core::Result<Pane> {
        let gfx = KIT
            .with_borrow(|k| k.as_ref().map(|k| k.gfx.clone()))
            .ok_or_else(windows::core::Error::empty)?;
        let (dark, tint, _) = glass::material();
        let corner = corner(shape.4, scale);
        let style = style(corner, scale)?;
        let reach = style.shadow_reach.ceil() as i32 + 8;
        let frame = Self::frame(shape, reach);
        let (x, y, w, h) = frame;
        let hwnd = CreateWindowExW(
            WS_EX_NOREDIRECTIONBITMAP | WS_EX_TOOLWINDOW | WS_EX_NOACTIVATE | WS_EX_TOPMOST | WS_EX_TRANSPARENT | WS_EX_LAYERED,
            CLASS,
            w!(""),
            WS_POPUP,
            x,
            y,
            w,
            h,
            None,
            None,
            Some(GetModuleHandleW(None)?.into()),
            None,
        )?;
        let made = (|| {
            let _ = SetLayeredWindowAttributes(hwnd, COLORREF(0), 255, LWA_ALPHA);
            let on = windows::core::BOOL(1);
            for attribute in [DWMWA_USE_HOSTBACKDROPBRUSH, DWMWA_EXCLUDED_FROM_PEEK] {
                let _ = DwmSetWindowAttribute(hwnd, attribute, &on as *const _ as _, 4);
            }
            // Leave the glass out of captures exactly when its content is left out.
            let mut affinity = 0;
            if GetWindowDisplayAffinity(content, &mut affinity).is_ok() && affinity != 0 {
                let _ = SetWindowDisplayAffinity(hwnd, WINDOW_DISPLAY_AFFINITY(affinity));
            }
            let target = gfx
                .compositor
                .cast::<ICompositorDesktopInterop>()?
                .CreateDesktopWindowTarget(hwnd, false)?;
            let root = gfx.compositor.CreateContainerVisual()?;
            target.SetRoot(&root)?;
            let glass = Glass::new(&gfx, (w as f32, h as f32))?;
            glass.style(&style, &Palette::new(dark, rgb(0xeeeeee), tint))?;
            root.Children()?.InsertAtTop(&glass.root)?;
            glass.show()?;
            Ok((target, root, glass))
        })();
        match made {
            Ok((target, root, glass)) => Ok(Pane {
                hwnd,
                _target: target,
                _root: root,
                glass,
                reach,
                corner,
                shadows: vec![(corner, style)],
                look,
                frame,
                at: Default::default(),
            }),
            Err(e) => {
                let _ = DestroyWindow(hwnd);
                Err(e)
            }
        }
    }
}
