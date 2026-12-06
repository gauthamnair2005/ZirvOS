//! Declarative Application Manifest & Lifecycle Trait for **ZirvSDK**.

use crate::ui::{Tone, Ui, WidgetId};
use zirv_flux::IconId;
use zirvos_abi::KeyEvent;

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AppCategory {
    Work = 0,
    System = 1,
    CreateAndPlay = 2,
}

/// Pure content metadata describing an application to the ZirvOS shell.
/// Window framing, glass effects, shadows, animations, and taskbar styling are governed by ZirvOS.
#[derive(Clone, Copy)]
pub struct AppManifest {
    pub id: &'static str,
    pub title: &'static str,
    pub subtitle: &'static str,
    pub category: AppCategory,
    pub icon: IconId,
    pub default_width: i32,
    pub default_height: i32,
}

/// High-level side-effect returned by an app when a user interacts with a `WidgetId`.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum AppEffect {
    None,
    Redraw,
    FullRepaint,
    Toast(&'static str, Tone),
}

/// Core trait implemented by content-first **ZirvOS** applications.
///
/// Developers implement `manifest`, `view`, and `on_action`. ZirvOS handles window chrome,
/// theming, hit-testing, hover states, focus transitions, and Crystal Glass rendering centrally.
pub trait ZirvApp {
    fn manifest(&self) -> AppManifest;

    fn on_init(&mut self) {}

    fn on_action(&mut self, _id: WidgetId) -> AppEffect {
        AppEffect::None
    }

    fn on_key(&mut self, _ev: KeyEvent) -> bool {
        false
    }

    /// Describe the app's content using OS-governed semantic widgets.
    /// ZirvOS automatically runs this same method for both layout hit-testing and rendering.
    fn view(&self, ui: &mut Ui);
}
