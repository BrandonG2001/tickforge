//! Right-hand panel for editing the selected task.

use eframe::egui::{Align, ComboBox, Key, Layout, Role, ScrollArea, TextEdit, Ui, WidgetInfo};
use egui_extras::DatePickerButton;
use jiff::tz::TimeZone;
use jiff::{Timestamp, ToSpan};

use super::{Confirm, TodoApp};
use crate::model::Step;
use crate::widgets::star_toggle;

/// Display format for dates in the details panel.
const DATE_FORMAT: &str = "%a, %b %-d, %Y";

impl TodoApp {
    /// Draw the details panel for the task at `index`.
    pub(super) fn details(&mut self, ui: &mut Ui, index: usize) {
        let mut changed = false;
        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.add_space(8.0);
                changed |= self.title_row(ui, index);
                ui.separator();
                changed |= self.steps_editor(ui, index);
                ui.separator();
                changed |= self.planning(ui, index);
                ui.separator();
                changed |= self.list_picker(ui, index);
                ui.separator();
                let notes = TextEdit::multiline(&mut self.data.tasks_mut()[index].notes)
                    .hint_text("Add note")
                    .desired_rows(6)
                    .desired_width(f32::INFINITY);
                changed |= ui.add(notes).changed();
                ui.add_space(8.0);
                self.footer(ui, index);
            });
        if changed {
            self.mark_changed();
        }
    }

    fn title_row(&mut self, ui: &mut Ui, index: usize) -> bool {
        let task = &mut self.data.tasks_mut()[index];
        let mut changed = false;
        ui.horizontal(|ui| {
            let mut done = task.is_done();
            let checkbox = ui.checkbox(&mut done, "");
            // A bare checkbox has no text, so give it an explicit name for screen readers.
            checkbox.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, done, "Completed"));
            if checkbox.changed() {
                task.set_done(done, Timestamp::now());
                changed = true;
            }
            let star_width = ui.spacing().interact_size.y + ui.spacing().item_spacing.x;
            let title = TextEdit::singleline(&mut task.title)
                .hint_text("Task title")
                .desired_width((ui.available_width() - star_width).max(0.0));
            changed |= ui.add(title).changed();
            if star_toggle(ui, task.important).clicked() {
                task.important = !task.important;
                changed = true;
            }
        });
        changed
    }

    fn steps_editor(&mut self, ui: &mut Ui, index: usize) -> bool {
        let task = &mut self.data.tasks_mut()[index];
        let mut changed = false;
        let mut remove = None;

        for (position, step) in task.steps.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                let checkbox = ui.checkbox(&mut step.done, "");
                let step_done = step.done;
                checkbox.widget_info(|| {
                    WidgetInfo::selected(Role::CheckBox, true, step_done, "Step completed")
                });
                changed |= checkbox.changed();
                let remove_width = ui.spacing().interact_size.y + ui.spacing().item_spacing.x;
                let title = TextEdit::singleline(&mut step.title)
                    .hint_text("Step")
                    .desired_width((ui.available_width() - remove_width).max(0.0));
                changed |= ui.add(title).changed();
                if ui.small_button("x").on_hover_text("Delete step").clicked() {
                    remove = Some(position);
                }
            });
        }
        if let Some(position) = remove {
            task.steps.remove(position);
            changed = true;
        }

        let response = ui.add(
            TextEdit::singleline(&mut self.drafts.step)
                .hint_text("+ Add step")
                .desired_width(f32::INFINITY),
        );
        if response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter)) {
            let title = self.drafts.step.trim();
            if !title.is_empty() {
                task.steps.push(Step {
                    title: title.to_owned(),
                    done: false,
                });
                self.drafts.step.clear();
                changed = true;
            }
            response.request_focus();
        }
        changed
    }

    /// My Day toggle and due date.
    fn planning(&mut self, ui: &mut Ui, index: usize) -> bool {
        let today = self.today;
        let task = &mut self.data.tasks_mut()[index];
        let mut changed = false;

        let in_my_day = task.is_in_my_day(today);
        let label = if in_my_day {
            "Remove from My Day"
        } else {
            "Add to My Day"
        };
        if ui.button(label).clicked() {
            task.my_day = (!in_my_day).then_some(today);
            changed = true;
        }

        ui.horizontal_wrapped(|ui| {
            ui.label("Due");
            match &mut task.due {
                Some(due) => {
                    let before = *due;
                    ui.add(
                        DatePickerButton::new(due)
                            .id_salt("due_date")
                            .format(DATE_FORMAT),
                    );
                    changed |= *due != before;
                    if ui.button("Remove").clicked() {
                        task.due = None;
                        changed = true;
                    }
                }
                None => {
                    // `checked_add` returns an error only past year 9999, so ignore such
                    // shortcuts rather than offering an impossible date.
                    let shortcuts = [
                        ("Today", Some(today)),
                        ("Tomorrow", today.tomorrow().ok()),
                        ("Next week", today.checked_add(7.days()).ok()),
                    ];
                    for (text, date) in shortcuts {
                        if let Some(date) = date
                            && ui.button(text).clicked()
                        {
                            task.due = Some(date);
                            changed = true;
                        }
                    }
                }
            }
        });
        changed
    }

    fn list_picker(&mut self, ui: &mut Ui, index: usize) -> bool {
        let task = &self.data.tasks()[index];
        let (task_id, current) = (task.id(), task.list_id());
        let mut target = current;

        ui.horizontal(|ui| {
            let label = ui.label("List");
            ComboBox::from_id_salt("move_to_list")
                .selected_text(self.data.list_name(current).unwrap_or(""))
                .show_ui(ui, |ui| {
                    for list in self.data.lists() {
                        ui.selectable_value(&mut target, list.id(), &list.name);
                    }
                })
                .response
                .labelled_by(label.id);
        });

        if target == current {
            return false;
        }
        if let Err(error) = self.data.move_task(task_id, target) {
            self.notice = Some(error.to_string());
        }
        true
    }

    fn footer(&mut self, ui: &mut Ui, index: usize) {
        let task = &self.data.tasks()[index];
        let id = task.id();
        let system = TimeZone::system();
        let created = task.created_at().to_zoned(system.clone());
        ui.weak(format!("Created {}", created.strftime(DATE_FORMAT)));
        if let Some(completed) = task.completed_at() {
            let completed = completed.to_zoned(system);
            ui.weak(format!("Completed {}", completed.strftime(DATE_FORMAT)));
        }
        ui.add_space(8.0);
        ui.with_layout(Layout::left_to_right(Align::Center), |ui| {
            if ui.button("Close").clicked() {
                self.selected = None;
            }
            if ui.button("Delete task").clicked() {
                self.confirm = Some(Confirm::DeleteTask(id));
            }
        });
    }
}
