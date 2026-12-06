//! Reference Developer Example built on **ZirvSDK**.
//!
//! Notice how this app contains ZERO raw colors, ZERO glass/blur drawing calls, and ZERO
//! manual hit-test coordinates. ZirvOS governs all styling, theming, and animations centrally.

use crate::{AppCategory, AppEffect, AppManifest, ButtonKind, IconId, Tone, Ui, WidgetId, ZirvApp};

const BTN_INC: WidgetId = WidgetId(1);
const BTN_RESET: WidgetId = WidgetId(2);

pub struct HelloApp {
    clicks: u32,
}

impl HelloApp {
    pub const fn new() -> Self {
        Self { clicks: 0 }
    }
}

impl ZirvApp for HelloApp {
    fn manifest(&self) -> AppManifest {
        AppManifest {
            id: "dev.zirvos.hello",
            title: "Hello ZirvOS",
            subtitle: "Minimal ZirvSDK sample",
            category: AppCategory::Work,
            icon: IconId::Notes,
            default_width: 420,
            default_height: 300,
        }
    }

    fn on_action(&mut self, id: WidgetId) -> AppEffect {
        match id {
            BTN_INC => {
                self.clicks = self.clicks.saturating_add(1);
                AppEffect::Toast("Counter updated!", Tone::Positive)
            }
            BTN_RESET => {
                self.clicks = 0;
                AppEffect::Redraw
            }
            _ => AppEffect::None,
        }
    }

    fn view(&self, ui: &mut Ui) {
        ui.page_header("Hello from ZirvSDK", "Pure content app governed by ZirvOS.");
        ui.status_banner(
            "Centralized UI Ready",
            "Theme, spacing, glass, and hit-testing are automatic.",
            Tone::Positive,
        );
        ui.button_row(&[
            (BTN_INC, "Add One", ButtonKind::Primary, false),
            (BTN_RESET, "Reset", ButtonKind::Secondary, false),
        ]);
    }
}
