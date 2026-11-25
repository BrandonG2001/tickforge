//! Central pane: header, "add a task" box, and the task rows.

use eframe::egui::{
    Align, CollapsingHeader, ComboBox, Frame, Key, Label, Layout, Margin, RichText, ScrollArea,
    Sense, TextEdit, Ui, UiBuilder, vec2,
};
use jiff::Timestamp;

use super::TodoApp;
use crate::model::{SortOrder, View};
use crate::theme::ThemeChoice;
use crate::widgets::{relative_date, star_toggle};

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
        let settings = *self.data.settings();
        let (mut theme, mut sort) = (settings.theme, settings.sort);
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
        if (theme, sort) != (settings.theme, settings.sort) {
            let settings = self.data.settings_mut();
            settings.theme = theme;
            settings.sort = sort;
            self.mark_dirty();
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
        // Copy each index out before drawing so the cache is not borrowed while `self` is
        // mutated by the row.
        for position in 0..count {
            let index = match section {
                Section::Primary => self.view_cache.tasks.primary[position],
                Section::Completed => self.view_cache.tasks.completed[position],
            };
            self.task_row(ui, index);
            ui.add_space(4.0);
        }
    }

    fn task_row(&mut self, ui: &mut Ui, index: usize) {
        let task = &self.data.tasks()[index];
        let id = task.id();
        let selected = self.selected == Some(id);
        let show_list = self.is_searching() || !matches!(self.view, View::List(_));
        let today = self.today;
        let mut done = task.is_done();
        let mut toggle_star = false;

        // A sensing scope makes the whole row clickable while the checkbox and star inside it
        // still receive their own clicks.
        let row = ui.scope_builder(UiBuilder::new().id_salt(id).sense(Sense::click()), |ui| {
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
        let task = &mut self.data.tasks_mut()[index];
        let mut changed = false;
        if done != task.is_done() {
            task.set_done(done, Timestamp::now());
            changed = true;
        }
        if toggle_star {
            task.important = !task.important;
            changed = true;
        }
        if changed {
            self.mark_changed();
        }
    }

    /// Small grey line under a task title: list, My Day, due date, steps, notes.
    fn subtitle(&self, ui: &mut Ui, index: usize, show_list: bool, today: jiff::civil::Date) {
        let task = &self.data.tasks()[index];
        let has_due = task.due.is_some();
        let has_steps = !task.steps.is_empty();
        let in_my_day = task.is_in_my_day(today) && self.view != View::MyDay;
        if !(show_list || has_due || has_steps || in_my_day || !task.notes.is_empty()) {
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
