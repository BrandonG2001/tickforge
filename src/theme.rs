//! Colour themes.

use eframe::egui::{Color32, Context, Theme, Visuals};
use serde::{Deserialize, Serialize};

/// Colour used for the "important" star.
pub const STAR_COLOR: Color32 = Color32::from_rgb(242, 184, 48);

/// User-selectable colour theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum ThemeChoice {
    /// Standard dark theme.
    #[default]
    Dark,
    /// Standard light theme.
    Light,
    /// Dark theme with navy tones.
    DarkBlue,
    /// Mid-gray, lower-contrast theme.
    Gray,
}

/// Fill colours for a custom dark-based theme.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Palette {
    panel: Color32,
    window: Color32,
    extreme: Color32,
    faint: Color32,
    widget: Color32,
    hovered: Color32,
    active: Color32,
    selection: Color32,
}

impl ThemeChoice {
    /// All variants, in the order shown in the UI.
    pub const ALL: [Self; 4] = [Self::Dark, Self::Light, Self::DarkBlue, Self::Gray];

    /// Human readable label.
    pub fn label(self) -> &'static str {
        match self {
            Self::Dark => "Dark",
            Self::Light => "Light",
            Self::DarkBlue => "Dark blue",
            Self::Gray => "Gray",
        }
    }

    /// Build the egui visuals for this theme.
    pub fn visuals(self) -> Visuals {
        match self {
            Self::Dark => Visuals::dark(),
            Self::Light => Visuals::light(),
            Self::DarkBlue => Palette {
                panel: Color32::from_rgb(17, 24, 39),
                window: Color32::from_rgb(23, 32, 51),
                extreme: Color32::from_rgb(10, 15, 26),
                faint: Color32::from_rgb(26, 37, 58),
                widget: Color32::from_rgb(36, 50, 78),
                hovered: Color32::from_rgb(48, 66, 102),
                active: Color32::from_rgb(62, 86, 130),
                selection: Color32::from_rgb(37, 99, 178),
            }
            .into_visuals(),
            Self::Gray => Palette {
                panel: Color32::from_rgb(58, 58, 62),
                window: Color32::from_rgb(66, 66, 70),
                extreme: Color32::from_rgb(44, 44, 47),
                faint: Color32::from_rgb(68, 68, 73),
                widget: Color32::from_rgb(80, 80, 86),
                hovered: Color32::from_rgb(94, 94, 101),
                active: Color32::from_rgb(110, 110, 118),
                selection: Color32::from_rgb(88, 110, 142),
            }
            .into_visuals(),
        }
    }

    /// Apply this theme to the egui context.
    ///
    /// # Arguments
    ///
    /// * `ctx` - egui context whose style is replaced
    pub fn apply(self, ctx: &Context) {
        let visuals = self.visuals();
        // egui keeps separate styles for its light and dark modes; pin the mode so the OS
        // light/dark setting does not override the user's choice, then install our visuals.
        let mode = if visuals.dark_mode {
            Theme::Dark
        } else {
            Theme::Light
        };
        ctx.set_theme(mode);
        ctx.set_visuals_of(mode, visuals);
    }
}

impl Palette {
    fn into_visuals(self) -> Visuals {
        let mut visuals = Visuals::dark();
        visuals.panel_fill = self.panel;
        visuals.window_fill = self.window;
        visuals.extreme_bg_color = self.extreme;
        visuals.faint_bg_color = self.faint;
        visuals.selection.bg_fill = self.selection;

        let widgets = &mut visuals.widgets;
        widgets.noninteractive.bg_fill = self.panel;
        widgets.noninteractive.weak_bg_fill = self.panel;
        for (state, fill) in [
            (&mut widgets.inactive, self.widget),
            (&mut widgets.hovered, self.hovered),
            (&mut widgets.active, self.active),
            (&mut widgets.open, self.hovered),
        ] {
            state.bg_fill = fill;
            state.weak_bg_fill = fill;
        }
        visuals
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_theme_has_a_unique_label() {
        let mut labels: Vec<_> = ThemeChoice::ALL.iter().map(|theme| theme.label()).collect();

        // `dedup` only removes adjacent duplicates, so sort first.
        labels.sort_unstable();
        labels.dedup();

        assert_eq!(labels.len(), ThemeChoice::ALL.len());
    }

    #[test]
    fn only_light_theme_is_light() {
        for theme in ThemeChoice::ALL {
            assert_eq!(theme.visuals().dark_mode, theme != ThemeChoice::Light);
        }
    }

    #[test]
    fn custom_themes_override_panel_fill() {
        let dark = Visuals::dark().panel_fill;

        assert_ne!(ThemeChoice::DarkBlue.visuals().panel_fill, dark);
        assert_ne!(ThemeChoice::Gray.visuals().panel_fill, dark);
    }
}
