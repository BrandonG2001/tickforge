//! Central pane: header, "add a task" box, and the task rows.

use std::cmp::Ordering;

use eframe::egui::{
    Align, CollapsingHeader, ComboBox, CursorIcon, Frame, Key, Label, Layout, Margin, Response,
    RichText, ScrollArea, Sense, TextEdit, Ui, UiBuilder, vec2,
};
use jiff::Timestamp;

use super::TodoApp;
use crate::model::{SortOrder, View};
use crate::theme::ThemeChoice;
use crate::widgets::{relative_date, star_toggle};

/// Vertical space between task rows, in points.
const ROW_GAP: f32 = 4.0;

/// A finished drag: the task shown at row `from` was dropped on row `to`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct DraggedRow {
    from: usize,
    to: usize,
}

/// Handle drag and drop for one row: start a drag from it, show where a dragged row would
/// land, and report a drop on it.
///
/// # Arguments
///
/// * `ui` - Where to paint the drop marker
/// * `response` - The row's response
/// * `row` - The row's position in the shown list
///
/// # Returns
///
/// The finished move if a dragged row was released on this one
fn drag_and_drop(ui: &Ui, response: &Response, row: usize) -> Option<DraggedRow> {
    // The payload is the dragged row's position; egui keeps it until the mouse is released.
    response.dnd_set_drag_payload(row);
    if response.dragged() {
        ui.ctx().set_cursor_icon(CursorIcon::Grabbing);
    }
    // `Arc<usize>` is returned; `*` reads the number out of it.
    if let Some(from) = response.dnd_hover_payload::<usize>().map(|from| *from) {
        // The dragged task takes this row's place, so mark the side it will end up on.
        let rect = response.rect;
        let y = match from.cmp(&row) {
            Ordering::Greater => rect.top() - ROW_GAP / 2.0,
            Ordering::Less => rect.bottom() + ROW_GAP / 2.0,
            Ordering::Equal => return None,
        };
        ui.painter()
            .hline(rect.x_range(), y, ui.visuals().selection.stroke);
    }
    let from = *response.dnd_release_payload::<usize>()?;
    (from != row).then_some(DraggedRow { from, to: row })
}

/// Which section of the cached view a row comes from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Section {
    Primary,
    Completed,
}

impl TodoApp {
    /// Draw the central pane.
    pub(super) fn task_pane(&mut self, ui: &mut Ui) {
        self.header(ui);
        ui.add_space(8.0);
        if !self.is_searching() && self.view != View::Completed {
            self.new_task_input(ui);
            ui.add_space(8.0);
        }

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let tasks = &self.view_cache.tasks;
                if tasks.primary.is_empty() && tasks.completed.is_empty() {
                    ui.weak(if self.is_searching() {
                        "No matching tasks."
                    } else {
                        "No tasks here yet."
                    });
                    return;
                }
                self.rows(ui, Section::Primary);
                let completed = self.view_cache.tasks.completed.len();
                if completed > 0 {
                    ui.add_space(8.0);
                    CollapsingHeader::new(format!("Completed  {completed}"))
                        .id_salt("completed_section")
                        .show(ui, |ui| self.rows(ui, Section::Completed));
                }
            });
    }

    fn header(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        let heading = if self.is_searching() {
            RichText::new(format!("Searching for \"{}\"", self.search.trim()))
        } else {
            RichText::new(self.view_title(self.view))
        };
        // Truncate rather than widen the pane when the window is narrow or zoomed in.
        ui.add(Label::new(heading.heading()).truncate());
        if self.view == View::MyDay && !self.is_searching() {
            ui.weak(self.today.strftime("%A, %B %-d").to_string());
        }

        // Wrapping toolbar so the controls never force the pane wider than the window.
        let (old_theme, old_sort) = (self.data.settings().theme, self.data.sort_for(self.view));
        let (mut theme, mut sort) = (old_theme, old_sort);
        ui.horizontal_wrapped(|ui| {
            // `labelled_by` links each dropdown to its visible label for screen readers.
            let label = ui.label("Sort");
            ComboBox::from_id_salt("sort")
                .selected_text(sort.label())
                .show_ui(ui, |ui| {
                    for choice in SortOrder::ALL {
                        ui.selectable_value(&mut sort, choice, choice.label());
                    }
                })
                .response
                .labelled_by(label.id);
            ui.add_space(12.0);
            let label = ui.label("Theme");
            ComboBox::from_id_salt("theme")
                .selected_text(theme.label())
                .show_ui(ui, |ui| {
                    for choice in ThemeChoice::ALL {
                        ui.selectable_value(&mut theme, choice, choice.label());
                    }
                })
                .response
                .labelled_by(label.id);
        });
        if self.tray.is_some() {
            let mut close_to_tray = self.data.settings().close_to_tray;
            let toggled = ui
                .checkbox(&mut close_to_tray, "Keep running in tray")
                .on_hover_text("Closing the window hides it to the tray, so reminders still fire")
                .changed();
            if toggled {
                self.data.settings_mut().close_to_tray = close_to_tray;
                self.mark_dirty();
            }
        }
        if theme != old_theme {
            self.data.settings_mut().theme = theme;
            self.mark_dirty();
        }
        if sort != old_sort {
            match self.data.set_sort(self.view, sort) {
                Ok(()) => self.mark_dirty(),
                Err(error) => self.notice = Some(error.to_string()),
            }
        }
    }

    fn new_task_input(&mut self, ui: &mut Ui) {
        let response = ui.add(
            TextEdit::singleline(&mut self.drafts.task)
                .hint_text("+ Add a task (Ctrl+N)")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus_new_task) {
            response.request_focus();
        }
        if !(response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))) {
            return;
        }
        // Keep focus in the box so several tasks can be typed in a row.
        response.request_focus();

        let title = self.drafts.task.trim();
        if title.is_empty() {
            return;
        }
        let list = match self.view {
            View::List(id) => id,
            View::MyDay | View::Important | View::Planned | View::All | View::Completed => {
                self.data.inbox()
            }
        };
        let (view, today) = (self.view, self.today);
        match self.data.add_task(list, title, Timestamp::now()) {
            // Tasks added from a smart view get that view's property so they show up in it.
            Ok(task) => match view {
                View::MyDay => task.my_day = Some(today),
                View::Important => task.important = true,
                View::Planned => task.due = Some(today),
                View::All | View::Completed | View::List(_) => {}
            },
            Err(error) => self.notice = Some(error.to_string()),
        }
        self.drafts.task.clear();
        self.mark_changed();
    }

    fn rows(&mut self, ui: &mut Ui, section: Section) {
        let count = match section {
            Section::Primary => self.view_cache.tasks.primary.len(),
            Section::Completed => self.view_cache.tasks.completed.len(),
        };
        // Open tasks can be dragged into place in manual order (not in search results, which
        // mix tasks from every list).
        let draggable = section == Section::Primary
            && !self.is_searching()
            && self.data.sort_for(self.view) == SortOrder::Manual;
        let mut dropped = None;
        // Copy each index out before drawing so the cache is not borrowed while `self` is
        // mutated by the row.
        for row in 0..count {
            let index = match section {
                Section::Primary => self.view_cache.tasks.primary[row],
                Section::Completed => self.view_cache.tasks.completed[row],
            };
            let response = self.task_row(ui, index, draggable);
            ui.add_space(ROW_GAP);
            if draggable {
                dropped = dropped.or_else(|| drag_and_drop(ui, &response, row));
            }
        }
        if let Some(DraggedRow { from, to }) = dropped {
            match self
                .data
                .move_shown_task(&self.view_cache.tasks.primary, from, to)
            {
                Ok(()) => self.mark_changed(),
                Err(error) => self.notice = Some(error.to_string()),
            }
        }
    }

    /// Draw one task row.
    ///
    /// # Returns
    ///
    /// The whole row's response, for drag and drop
    fn task_row(&mut self, ui: &mut Ui, index: usize, draggable: bool) -> Response {
        let task = &self.data.tasks()[index];
        let id = task.id();
        let selected = self.selected == Some(id);
        let show_list = self.is_searching() || !matches!(self.view, View::List(_));
        let today = self.today;
        let mut done = task.is_done();
        let mut toggle_star = false;

        // A sensing scope makes the whole row clickable while the checkbox and star inside it
        // still receive their own clicks.
        let sense = if draggable {
            Sense::click_and_drag()
        } else {
            Sense::click()
        };
        let row = ui.scope_builder(UiBuilder::new().id_salt(id).sense(sense), |ui| {
            let visuals = ui.visuals();
            let fill = if selected {
                visuals.selection.bg_fill.gamma_multiply(0.45)
            } else if ui.response().hovered() {
                visuals.widgets.hovered.weak_bg_fill
            } else {
                visuals.faint_bg_color
            };
            Frame::new()
                .fill(fill)
                .corner_radius(6)
                .inner_margin(Margin::symmetric(10, 6))
                .show(ui, |ui| {
                    ui.set_width(ui.available_width());
                    ui.horizontal(|ui| {
                        let checkbox = ui.checkbox(&mut done, "");
                        let star_width = ui.spacing().interact_size.y + ui.spacing().item_spacing.x;
                        let text_width = (ui.available_width() - star_width).max(0.0);
                        ui.allocate_ui_with_layout(
                            vec2(text_width, 0.0),
                            Layout::top_down(Align::Min),
                            |ui| {
                                // Claim the full width so the star is pushed to the far right.
                                ui.set_min_width(text_width);
                                let mut title = RichText::new(&task.title);
                                if task.is_done() {
                                    title = title.strikethrough().weak();
                                }
                                let title = ui.add(Label::new(title).selectable(false).truncate());
                                // Name the bare checkbox after the task for screen readers.
                                checkbox.labelled_by(title.id);
                                self.subtitle(ui, index, show_list, today);
                            },
                        );
                        toggle_star = star_toggle(ui, task.important).clicked();
                    });
                });
        });

        if row.response.clicked() {
            self.select_task(id);
        }
        if toggle_star {
            let task = &mut self.data.tasks_mut()[index];
            task.important = !task.important;
            self.mark_changed();
        }
        if done != self.data.tasks()[index].is_done() {
            self.set_done(id, done);
        }
        row.response
    }

    /// Small grey line under a task title: list, My Day, due date, steps, notes.
    fn subtitle(&self, ui: &mut Ui, index: usize, show_list: bool, today: jiff::civil::Date) {
        let task = &self.data.tasks()[index];
        let has_due = task.due.is_some();
        let has_steps = !task.steps.is_empty();
        let in_my_day = task.is_in_my_day(today) && self.view != View::MyDay;
        // Only reminders still to come are worth a line.
        let reminder = task
            .reminder
            .filter(|reminder| !reminder.notified && !task.is_done());
        let has_extras = task.recurrence.is_some() || reminder.is_some() || !task.notes.is_empty();
        if !(show_list || has_due || has_steps || in_my_day || has_extras) {
            return;
        }

        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 10.0;
            let small = |text: &str| RichText::new(text).small().weak();
            if show_list && let Some(name) = self.data.list_name(task.list_id()) {
                ui.label(small(name));
            }
            if in_my_day {
                ui.label(small("My Day"));
            }
            if let Some(due) = task.due {
                let text = RichText::new(format!("Due {}", relative_date(due, today))).small();
                let text = if task.is_overdue(today) {
                    text.color(ui.visuals().error_fg_color)
                } else {
                    text.weak()
                };
                ui.label(text);
            }
            if let Some(reminder) = reminder {
                ui.label(small(&format!(
                    "Reminder {} {}",
                    relative_date(reminder.at.date(), today),
                    reminder.at.strftime("%-H:%M")
                )));
            }
            if let Some(recurrence) = task.recurrence {
                ui.label(small(&format!("Repeats: {}", recurrence.label())));
            }
            if has_steps {
                ui.label(small(&format!(
                    "{} of {}",
                    task.steps_done(),
                    task.steps.len()
                )));
            }
            if !task.notes.is_empty() {
                ui.label(small("Note"));
            }
        });
    }
}
