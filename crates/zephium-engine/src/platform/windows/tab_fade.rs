#![deny(unsafe_op_in_unsafe_fn)]
#![deny(clippy::undocumented_unsafe_blocks)]

//! A page fading in from the window's own ground as its tab is switched to.
//!
//! The veil is a composition visual on the page's own container window, which
//! DWM blends over the WebView2 and fades by itself at the display's rate. It
//! is no window: it takes no pointer, wheel, key or focus, it lies beneath
//! whatever lies over the page, it goes where the page goes, and it is cut to
//! the page's rounded shape. In a split it covers the page it belongs to and
//! no other.
//!
//! A visual reaches the screen a moment after it is set, a window at once. So
//! a page put away is veiled then, out of sight, and is under its veil in the
//! very first frame it comes back in.

use std::cell::{Cell, RefCell};
use std::collections::{HashMap, HashSet};
use std::rc::Rc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use windows::core::{Interface as _, BOOL, HSTRING};
use windows::Foundation::TimeSpan;
use windows::Win32::Foundation::HWND;
use windows::Win32::UI::WindowsAndMessaging::{
    SystemParametersInfoW, SPI_GETCLIENTAREAANIMATION, SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS,
};
use windows::UI::Color;
use windows::UI::Composition::{CompositionColorBrush, ContainerVisual};
use windows_numerics::Vector2;
use zephium_core::ids::ItemId;

use super::page_layer::PageLayer;
use crate::motion_curve::CubicBezier;

const DURATION: Duration = Duration::from_millis(160);
/// Ease-out-expo: most of the page is there within a few frames.
const EASE: CubicBezier = CubicBezier::new(0.16, 1.0, 0.3, 1.0);
/// How much of the page the veil hides to begin with; short of all of it, so
/// a switch reads as a dip and not as a blank.
const VEILED: f32 = 225.0 / 255.0;
/// The veil is taken off this long after it can no longer be seen.
const SPARE: Duration = Duration::from_millis(20);

static ENABLED: AtomicBool = AtomicBool::new(true);

/// Keeps the person's choice; true when it is a change.
pub(crate) fn enable(enabled: bool) -> bool {
    ENABLED.swap(enabled, Ordering::AcqRel) != enabled
}

/// Whether switches fade now: the person's choice, unless the browser or
/// Windows is asked for less motion.
pub(crate) fn allowed() -> bool {
    permitted(
        ENABLED.load(Ordering::Acquire),
        crate::smooth_scroll().reduce_motion,
        system_animates(),
    )
}

fn permitted(enabled: bool, reduce_motion: bool, system_animates: bool) -> bool {
    enabled && !reduce_motion && system_animates
}

/// Windows' own switch for animation effects; on when it cannot be read.
fn system_animates() -> bool {
    let mut animates = BOOL(1);
    // SAFETY: reads one BOOL into a live local.
    let read = unsafe {
        SystemParametersInfoW(
            SPI_GETCLIENTAREAANIMATION,
            0,
            Some(std::ptr::addr_of_mut!(animates).cast()),
            SYSTEM_PARAMETERS_INFO_UPDATE_FLAGS(0),
        )
    };
    read.is_err() || animates.as_bool()
}

/// The pages a layout brings into view by a change of tab. A page already in
/// view, such as the other half of a split, is not one of them, and neither
/// is any page of a layout that changes no tab.
pub(super) fn coming(
    switched: bool,
    shown: &HashSet<ItemId>,
    next: &HashSet<ItemId>,
) -> HashSet<ItemId> {
    if switched {
        next.difference(shown).copied().collect()
    } else {
        HashSet::new()
    }
}

struct Veil {
    layer: Rc<PageLayer>,
    visual: ContainerVisual,
    brush: CompositionColorBrush,
    lifting: Cell<bool>,
    removal: RefCell<Option<super::ContentPolicyTimeout>>,
}

thread_local! {
    /// By the page's container window.
    static VEILS: RefCell<HashMap<isize, Veil>> = RefCell::new(HashMap::new());
}

impl Veil {
    fn new(container: HWND, colour: Color) -> Option<Self> {
        let compositor = super::page_layer::compositor()?;
        let layer = super::page_layer::layer(container)?;
        let brush = compositor.CreateColorBrushWithColor(colour).ok()?;
        let sprite = compositor.CreateSpriteVisual().ok()?;
        sprite
            .SetRelativeSizeAdjustment(Vector2 { X: 1.0, Y: 1.0 })
            .ok()?;
        sprite.SetBrush(&brush).ok()?;
        sprite.SetOpacity(VEILED).ok()?;
        let visual: ContainerVisual = sprite.cast().ok()?;
        layer.attach(&visual)?;
        Some(Self {
            layer,
            visual,
            brush,
            lifting: Cell::new(false),
            removal: RefCell::new(None),
        })
    }

    /// Fades the page in and, once it is all there, takes the veil off.
    fn lift(&self, key: isize) -> Option<()> {
        let compositor = super::page_layer::compositor()?;
        let ((x1, y1), (x2, y2)) = EASE.handles();
        let ease = compositor
            .CreateCubicBezierEasingFunction(Vector2 { X: x1, Y: y1 }, Vector2 { X: x2, Y: y2 })
            .ok()?;
        let animation = compositor.CreateScalarKeyFrameAnimation().ok()?;
        animation.InsertKeyFrame(0.0, VEILED).ok()?;
        animation
            .InsertKeyFrameWithEasingFunction(1.0, 0.0, &ease)
            .ok()?;
        animation.SetDuration(TimeSpan::from(DURATION)).ok()?;
        // Its timer goes with the veil, so it can only ever end this one.
        let removal = super::schedule_browser_timeout(DURATION + SPARE, move || {
            settle(HWND(key as *mut _));
        })?;
        self.visual
            .StartAnimation(&HSTRING::from("Opacity"), &animation)
            .ok()?;
        *self.removal.borrow_mut() = Some(removal);
        self.lifting.set(true);
        Some(())
    }
}

impl Drop for Veil {
    fn drop(&mut self) {
        self.layer.detach(&self.visual);
    }
}

fn colour((red, green, blue): (u8, u8, u8)) -> Color {
    Color {
        A: 255,
        R: red,
        G: green,
        B: blue,
    }
}

/// Lays a whole veil in `ground` over a page that is out of sight. False when
/// there is none to be had, and the page then simply appears.
pub(crate) fn veil(container: HWND, ground: (u8, u8, u8)) -> bool {
    if is_veiled(container) {
        return true;
    }
    settle(container);
    let Some(veil) = Veil::new(container, colour(ground)) else {
        return false;
    };
    VEILS.with(|veils| veils.borrow_mut().insert(container.0 as isize, veil));
    true
}

/// Whether a whole veil lies ready over the page.
pub(crate) fn is_veiled(container: HWND) -> bool {
    VEILS.with(|veils| {
        veils
            .borrow()
            .get(&(container.0 as isize))
            .is_some_and(|veil| !veil.lifting.get())
    })
}

/// Whether any veil lies over the page, whole or on its way off.
pub(crate) fn is_present(container: HWND) -> bool {
    VEILS.with(|veils| veils.borrow().contains_key(&(container.0 as isize)))
}

/// Fades in the page under its veil. One already on its way is left to it.
pub(super) fn lift(container: HWND) {
    let key = container.0 as isize;
    let failed = VEILS.with(|veils| {
        veils
            .borrow()
            .get(&key)
            .is_some_and(|veil| !veil.lifting.get() && veil.lift(key).is_none())
    });
    if failed {
        settle(container);
    }
}

/// Shows the page whole, now.
pub(crate) fn settle(container: HWND) {
    let veil = VEILS
        .try_with(|veils| veils.borrow_mut().remove(&(container.0 as isize)))
        .ok()
        .flatten();
    // Nothing is borrowed by the time it goes.
    drop(veil);
}

/// Shows whole, now, whatever is fading in. Veils out of sight stay.
pub(crate) fn settle_lifting() {
    let gone: Vec<Veil> = VEILS.with(|veils| {
        let mut veils = veils.borrow_mut();
        let keys: Vec<isize> = veils
            .iter()
            .filter(|(_, veil)| veil.lifting.get())
            .map(|(key, _)| *key)
            .collect();
        keys.iter().filter_map(|key| veils.remove(key)).collect()
    });
    drop(gone);
}

/// Takes every veil off once switches no longer fade.
pub(crate) fn refresh() {
    if !allowed() {
        let gone = VEILS.with(|veils| std::mem::take(&mut *veils.borrow_mut()));
        drop(gone);
    }
}

/// Gives every veil the ground its window has now.
pub(crate) fn repaint() {
    VEILS.with(|veils| {
        for (key, veil) in veils.borrow().iter() {
            let ground = super::stage::page_ground(HWND(*key as *mut _));
            let _ = veil.brush.SetColor(colour(ground));
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// What DWM shows of the veil, from the curve and the ends it is given.
    fn alpha_at(elapsed: Duration) -> f64 {
        let progress = EASE.at(elapsed.as_secs_f64() / DURATION.as_secs_f64());
        f64::from(VEILED) * 255.0 * (1.0 - progress)
    }

    fn ids(ids: &[u128]) -> HashSet<ItemId> {
        ids.iter().copied().map(ItemId::from).collect()
    }

    #[test]
    fn the_veil_starts_dim_and_only_ever_clears() {
        assert!((alpha_at(Duration::ZERO) - 225.0).abs() < 0.01);
        let mut before = f64::INFINITY;
        for step in 0..=160 {
            let alpha = alpha_at(Duration::from_millis(step));
            assert!(alpha <= before, "{step} ms: {alpha} after {before}");
            before = alpha;
        }
        // Most of the page is there within three frames of a 60 Hz display.
        assert!(alpha_at(Duration::from_millis(50)) < 40.0);
        assert_eq!(alpha_at(DURATION), 0.0);
        assert_eq!(alpha_at(DURATION * 10), 0.0);
        assert!(DURATION + SPARE <= Duration::from_millis(180));
    }

    #[test]
    fn the_curve_is_ease_out_expo() {
        for step in 1..16 {
            let t = f64::from(step) / 16.0;
            let expo = 1.0 - 2_f64.powf(-10.0 * t);
            assert!((EASE.at(t) - expo).abs() < 0.09, "{t}");
        }
    }

    #[test]
    fn less_motion_or_the_switch_turns_it_off() {
        assert!(permitted(true, false, true));
        assert!(!permitted(false, false, true));
        assert!(!permitted(true, true, true));
        assert!(!permitted(true, false, false));
    }

    #[test]
    fn only_a_page_a_switch_brings_into_view_fades() {
        let (a, b) = (ids(&[1]), ids(&[2]));
        assert_eq!(coming(true, &a, &b), b);
        // The same tab again, and a layout that changes no tab.
        assert!(coming(true, &a, &a).is_empty());
        assert!(coming(false, &a, &b).is_empty());
        // One of Zephium's own pages: nothing of the web is in view.
        assert!(coming(true, &a, &ids(&[])).is_empty());
        // The half of a split that was there already is left alone.
        assert_eq!(coming(true, &a, &ids(&[1, 2])), b);
        assert_eq!(coming(true, &ids(&[3]), &ids(&[1, 2])), ids(&[1, 2]));
    }
}
