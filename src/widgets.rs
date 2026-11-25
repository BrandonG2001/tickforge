//! Small reusable UI pieces.

use std::borrow::Cow;
use std::f32::consts::{FRAC_PI_2, PI};

use eframe::egui::{
    Button, Mesh, Pos2, Response, Role, Sense, Shape, Stroke, Ui, Vec2, WidgetInfo, vec2,
};
use jiff::civil::Date;

use crate::theme::STAR_COLOR;

/// Number of outer plus inner corners of the star outline.
const STAR_POINTS: usize = 10;

/// A clickable star that is filled when `on` is true. The caller toggles the value on click.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `on` - Whether the star is currently filled
///
/// # Returns
///
/// The click response
pub fn star_toggle(ui: &mut Ui, on: bool) -> Response {
    let size = ui.spacing().interact_size.y;
    let (rect, response) = ui.allocate_exact_size(Vec2::splat(size), Sense::click());
    // Describe the custom-painted widget to the accessibility tree (screen readers, tests).
    response.widget_info(|| WidgetInfo::selected(Role::CheckBox, ui.is_enabled(), on, "Important"));

    if ui.is_rect_visible(rect) {
        let center = rect.center();
        let outer = size * 0.45;
        let inner = outer * 0.45;
        // `std::array::from_fn` builds a fixed-size array on the stack from a closure,
        // similar to a list comprehension but with no heap allocation.
        let points: [Pos2; STAR_POINTS] = std::array::from_fn(|corner| {
            let radius = if corner % 2 == 0 { outer } else { inner };
            let angle = -FRAC_PI_2 + corner as f32 * PI / 5.0;
            center + radius * Vec2::angled(angle)
        });
        let widgets = &ui.visuals().widgets;
        let color = match (on, response.hovered()) {
            (true, _) => STAR_COLOR,
            (false, true) => widgets.hovered.fg_stroke.color,
            (false, false) => widgets.inactive.fg_stroke.color,
        };
        let painter = ui.painter();
        if on {
            // A star is not convex, so fill it as a fan of triangles around its centre.
            let mut mesh = Mesh::default();
            mesh.colored_vertex(center, color);
            for point in points {
                mesh.colored_vertex(point, color);
            }
            for corner in 0..STAR_POINTS as u32 {
                mesh.add_triangle(0, 1 + corner, 1 + (corner + 1) % STAR_POINTS as u32);
            }
            painter.add(mesh);
        }
        painter.add(Shape::closed_line(points.to_vec(), Stroke::new(1.5, color)));
    }

    response.on_hover_text(if on {
        "Remove importance"
    } else {
        "Mark as important"
    })
}

/// A full-width selectable sidebar row with a right-aligned count badge (hidden when zero).
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `selected` - Whether the row is highlighted as the current view
/// * `label` - Row text
/// * `count` - Badge number; 0 hides the badge
///
/// # Returns
///
/// The click response
pub fn nav_row(ui: &mut Ui, selected: bool, label: &str, count: usize) -> Response {
    let button = Button::selectable(selected, label).min_size(vec2(ui.available_width(), 0.0));
    // Only format the badge when it is shown, so empty rows allocate nothing per frame.
    let button = if count == 0 {
        button
    } else {
        button.right_text(count.to_string())
    };
    ui.add(button)
}

/// Friendly due-date text: "Today", "Tomorrow", "Yesterday", or a short date.
///
/// Returns a `Cow` so the common relative labels need no allocation; only formatted dates
/// allocate a `String`.
///
/// # Arguments
///
/// * `due` - The date to describe
/// * `today` - Current local date
///
/// # Returns
///
/// A relative label within one day of `today`, otherwise a short date that includes the year
/// only when it differs from the current one
///
/// # Examples
///
/// ```
/// use tickforge::widgets::relative_date;
///
/// let today = "2026-11-23".parse()?;
/// assert_eq!(relative_date("2026-11-24".parse()?, today), "Tomorrow");
/// assert_eq!(relative_date("2026-12-25".parse()?, today), "Fri, Dec 25");
/// # Ok::<(), jiff::Error>(())
/// ```
pub fn relative_date(due: Date, today: Date) -> Cow<'static, str> {
    if due == today {
        return Cow::Borrowed("Today");
    }
    if today.tomorrow().is_ok_and(|tomorrow| tomorrow == due) {
        return Cow::Borrowed("Tomorrow");
    }
    if today.yesterday().is_ok_and(|yesterday| yesterday == due) {
        return Cow::Borrowed("Yesterday");
    }
    let format = if due.year() == today.year() {
        "%a, %b %-d"
    } else {
        "%a, %b %-d, %Y"
    };
    Cow::Owned(due.strftime(format).to_string())
}

#[cfg(test)]
mod tests {
    use egui_kittest::Harness;
    use egui_kittest::kittest::Queryable as _;

    use super::*;

    #[test]
    fn star_toggle_flips_state_on_click() {
        // The harness runs the closure every frame with a mutable reference to `state`.
        let mut harness = Harness::new_ui_state(
            |ui, important: &mut bool| {
                if star_toggle(ui, *important).clicked() {
                    *important = !*important;
                }
            },
            false,
        );

        // Finding it by role proves it is exposed to screen readers as a checkbox.
        harness
            .get_by_role_and_label(Role::CheckBox, "Important")
            .click();
        harness.run();

        assert!(*harness.state());
    }

    #[test]
    fn nav_row_reports_clicks_and_shows_count() {
        let mut harness = Harness::new_ui_state(
            |ui, clicks: &mut u32| {
                if nav_row(ui, false, "Groceries", 3).clicked() {
                    *clicks += 1;
                }
            },
            0,
        );

        harness.get_by_label_contains("Groceries").click();
        harness.run();

        assert_eq!(*harness.state(), 1);
        assert!(harness.query_by_label_contains("3").is_some());
    }

    fn date(text: &str) -> Date {
        text.parse().expect("valid test date")
    }

    #[test]
    fn relative_labels() {
        let today = date("2026-11-23");

        assert_eq!(relative_date(today, today), "Today");
        assert_eq!(relative_date(date("2026-11-24"), today), "Tomorrow");
        assert_eq!(relative_date(date("2026-11-22"), today), "Yesterday");
    }

    #[test]
    fn other_dates_include_year_only_when_different() {
        let today = date("2026-11-23");

        assert_eq!(relative_date(date("2026-12-01"), today), "Tue, Dec 1");
        assert_eq!(relative_date(date("2027-01-05"), today), "Tue, Jan 5, 2027");
    }
}
