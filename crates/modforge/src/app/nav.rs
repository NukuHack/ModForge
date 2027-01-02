//! Sidebar navigation, toasts and the loading splash.

use super::{
    App, Page, ToastKind, ACCENT, BG, DANGER, MUTED, SUCCESS, SURFACE, TEXT, TITLEBAR, WARNING,
};

pub(super) fn splash(ui: &mut egui::Ui) {
    egui::CentralPanel::default()
        .frame(egui::Frame::new().fill(BG))
        .show(ui, |ui| {
            ui.vertical_centered(|ui| {
                ui.add_space(220.0);
                ui.label(
                    egui::RichText::new("⚒ ModForge")
                        .size(36.0)
                        .strong()
                        .color(ACCENT),
                );
                ui.add_space(12.0);
                ui.colored_label(MUTED, "Loading game data …");
                ui.add_space(16.0);
                ui.spinner();
            });
        });
}

impl App {
    pub(super) fn nav_button(&self, ui: &mut egui::Ui, page: Page) -> bool {
        let selected = self.page == page;
        // Sidebar labels cap at 22 chars, single line: a long
        // localized title truncates with the full text on hover
        // instead of wrapping the tab onto two lines.
        let full = self.tr(page.name()).into_owned();
        let label: String = if full.chars().count() > 22 {
            let mut short: String = full.chars().take(21).collect();
            short.push('…');
            short
        } else {
            full.clone()
        };
        ui.add(
            egui::Button::new(egui::RichText::new(label).size(15.0))
                .fill(if selected { TITLEBAR } else { SURFACE })
                .stroke(egui::Stroke::NONE)
                .min_size(egui::vec2(ui.available_width(), 40.0)),
        )
        .on_hover_text(full)
        .clicked()
    }

    pub(super) fn sidebar(&mut self, ui: &mut egui::Ui) {
        ui.label(
            egui::RichText::new("ModForge")
                .size(20.0)
                .strong()
                .color(ACCENT),
        );
        // Unified navigation history arrows, on every page
        // (sidebar is always visible). Always allocated,
        // disabled at the ends; no position counter.
        ui.horizontal(|ui| {
            if ui
                .add_enabled(self.can_nav_back(), egui::Button::new("◀"))
                .on_hover_text("Back (mouse back button / Alt+Left)")
                .clicked()
            {
                self.navigate_history(-1);
            }
            if ui
                .add_enabled(self.can_nav_forward(), egui::Button::new("▶"))
                .on_hover_text("Forward (mouse forward button / Alt+Right)")
                .clicked()
            {
                self.navigate_history(1);
            }
        });
        ui.add_space(12.0);
        use Page::{
            Archive, Browser, Config, Conflicts, Home, KcdConverter, Loadouts, Merge, Mods,
            RecipeBuilder, Settings, Skin,
        };
        // Page list scrolls on short windows; header (above) and
        // Settings/version footer (below) stay fixed. Reserve the
        // footer height up front, and always show the scrollbar
        // so its appearance never shifts the button width.
        let footer_height = 84.0;
        let list_height = (ui.available_height() - footer_height).max(80.0);
        egui::ScrollArea::vertical()
            .id_salt("sidebar_pages")
            .auto_shrink([false, false])
            .max_height(list_height)
            .scroll_bar_visibility(egui::scroll_area::ScrollBarVisibility::AlwaysVisible)
            .show(ui, |ui| {
                // Items/Lang/Audio/Materials/Files/Adb/Scripts
                // live inside Browser as kinds now.
                for page in [
                    Home,
                    Mods,
                    Loadouts,
                    Conflicts,
                    Browser,
                    Archive,
                    KcdConverter,
                    Skin,
                    Merge,
                    RecipeBuilder,
                    Config,
                ] {
                    if self.nav_button(ui, page) {
                        self.navigate(page);
                    }
                }
                if let Some(busy) = &self.busy {
                    ui.add_space(12.0);
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label(egui::RichText::new(busy.as_str()).color(MUTED).size(12.0));
                    });
                }
            });
        ui.with_layout(egui::Layout::bottom_up(egui::Align::LEFT), |ui| {
            if self.nav_button(ui, Settings) {
                self.open_settings();
            }
            ui.label(
                egui::RichText::new(format!("v{}", modforge_core::update::app_version()))
                    .color(MUTED)
                    .size(11.0),
            );
        });
    }

    pub(super) fn toasts_ui(&mut self, ctx: &egui::Context) {
        // Info/success expire, faster the more are visible
        // (see toast_lifetime); warning/error stay until
        // clicked (click copies the text — errors are what
        // users paste into bug reports), capped at MAX_TOASTS.
        let lifetime = crate::app::toast_lifetime(self.toasts.len());
        self.toasts.retain(|t| {
            matches!(t.kind, ToastKind::Warning | ToastKind::Error)
                || t.born.elapsed().as_secs_f32() < lifetime
        });
        if self.toasts.is_empty() {
            return;
        }
        let screen = ctx.content_rect();
        let mut y = screen.bottom() - 12.0;
        let mut dismiss: Option<usize> = None;
        for (i, toast) in self.toasts.iter().enumerate().rev() {
            let color = [TEXT, SUCCESS, WARNING, DANGER][toast.kind as usize];
            y -= 50.0;
            egui::Area::new(egui::Id::unique(("toast", i)))
                .fixed_pos(egui::pos2(screen.right() - 332.0, y))
                .order(egui::Order::Foreground)
                .show(ctx, |ui| {
                    egui::Frame::new()
                        .fill(color)
                        .corner_radius(6.0)
                        .inner_margin(egui::Margin::symmetric(12, 10))
                        .show(ui, |ui| {
                            ui.set_width(296.0);
                            let resp = ui.add(
                                egui::Label::new(
                                    egui::RichText::new(&toast.text).color(TITLEBAR).size(13.0),
                                )
                                .sense(egui::Sense::click()),
                            );
                            if resp.clicked() {
                                ui.ctx().copy_text(toast.text.clone());
                                dismiss = Some(i);
                            }
                        });
                });
        }
        if let Some(i) = dismiss {
            self.toasts.remove(i);
        }
    }
}
