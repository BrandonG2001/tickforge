//! Right-hand panel for editing the selected task.

use std::borrow::Cow;
use std::num::NonZeroU16;

use eframe::egui::{
    Align, ComboBox, DragValue, Key, Layout, Role, ScrollArea, TextEdit, Ui, WidgetInfo,
};
use egui_extras::DatePickerButton;
use jiff::civil::{Date, DateTime, DateTimeRound, Time, time};
use jiff::tz::TimeZone;
use jiff::{RoundMode, ToSpan, Unit, Zoned};

use super::{Confirm, TodoApp};
use crate::model::{Recurrence, Reminder, Step, Task};
use crate::widgets::star_toggle;

/// Display format for dates in the details panel.
const DATE_FORMAT: &str = "%a, %b %-d, %Y";

/// Day count first offered when "Every N days" is picked.
const DEFAULT_CUSTOM_DAYS: NonZeroU16 = NonZeroU16::new(2).expect("2 is not zero");

/// Time of day a new reminder gets on its task's due date.
const DEFAULT_REMINDER_TIME: Time = time(9, 0, 0, 0);

/// When a new reminder should go off: 9:00 on the due date while that is still ahead,
/// otherwise the first full hour at least 30 minutes from now.
///
/// # Arguments
///
/// * `due` - The task's due date, if any
/// * `now` - Current local date and time
///
/// # Returns
///
/// The reminder time, or `None` past the last supported date
fn default_reminder_time(due: Option<Date>, now: DateTime) -> Option<DateTime> {
    let on_due_date = due
        .map(|due| due.to_datetime(DEFAULT_REMINDER_TIME))
        .filter(|&at| at > now);
    if on_due_date.is_some() {
        return on_due_date;
    }
    let next_hour = DateTimeRound::new()
        .smallest(Unit::Hour)
        .mode(RoundMode::Ceil);
    now.checked_add(30.minutes()).ok()?.round(next_hour).ok()
}

/// "Remind me" button, or the reminder's date and time with a "Remove" button.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `task` - Task being edited
/// * `now` - Current local date and time, for a new reminder's default
///
/// # Returns
///
/// Whether the task changed
fn reminder_picker(ui: &mut Ui, task: &mut Task, now: DateTime) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label("Reminder");
        let Some(reminder) = task.reminder else {
            if ui.button("Remind me").clicked()
                && let Some(at) = default_reminder_time(task.due, now)
            {
                task.reminder = Some(Reminder::new(at));
                changed = true;
            }
            return;
        };
        let mut day = reminder.at.date();
        let (mut hour, mut minute) = (reminder.at.hour(), reminder.at.minute());
        ui.add(
            DatePickerButton::new(&mut day)
                .id_salt("reminder_date")
                .format(DATE_FORMAT)
                .show_icon(false),
        );
        ui.add(DragValue::new(&mut hour).range(0..=23));
        ui.label(":");
        ui.add(
            DragValue::new(&mut minute)
                .range(0..=59)
                .custom_formatter(|value, _| format!("{value:02}")),
        );
        // The ranges above keep the time valid; `Time::new` only re-checks it.
        if let Ok(clock) = Time::new(hour, minute, 0, 0) {
            let at = day.to_datetime(clock);
            if at != reminder.at {
                // A moved reminder goes off again.
                task.reminder = Some(Reminder::new(at));
                changed = true;
            }
        }
        if reminder.notified {
            ui.weak("Shown");
        }
        if ui.button("Remove").clicked() {
            task.reminder = None;
            changed = true;
        }
    });
    changed
}

/// "Repeat" dropdown, plus a day count for a custom interval.
///
/// # Arguments
///
/// * `ui` - Where to draw
/// * `task` - Task being edited
/// * `today` - Due date given to a task that starts repeating without one
///
/// # Returns
///
/// Whether the task changed
fn repeat_picker(ui: &mut Ui, task: &mut Task, today: Date) -> bool {
    let mut repeat = task.recurrence;
    ui.horizontal_wrapped(|ui| {
        let label = ui.label("Repeat");
        let selected = repeat.map_or(Cow::Borrowed("Never"), Recurrence::label);
        ComboBox::from_id_salt("repeat")
            .selected_text(selected)
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut repeat, None, "Never");
                for choice in Recurrence::PRESETS {
                    ui.selectable_value(&mut repeat, Some(choice), choice.label());
                }
                // Keep the current count when the custom entry is already selected.
                let days = match repeat {
                    Some(Recurrence::EveryDays(days)) => days,
                    _ => DEFAULT_CUSTOM_DAYS,
                };
                ui.selectable_value(
                    &mut repeat,
                    Some(Recurrence::EveryDays(days)),
                    "Every N days",
                );
            })
            .response
            .labelled_by(label.id);
        if let Some(Recurrence::EveryDays(days)) = &mut repeat {
            let mut count = days.get();
            ui.add(DragValue::new(&mut count).range(1..=999).suffix(" days"));
            // The range keeps `count` at 1 or more, so this only guards the type.
            *days = NonZeroU16::new(count).unwrap_or(*days);
        }
    });
    if repeat == task.recurrence {
        return false;
    }
    task.recurrence = repeat;
    // Like Microsoft To Do, a repeating task always has a due date to count from.
    if repeat.is_some() {
        task.due.get_or_insert(today);
    }
    true
}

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
        let id = task.id();
        let mut changed = false;
        let mut done = task.is_done();
        let mut done_clicked = false;
        ui.horizontal(|ui| {
            let checkbox = ui.checkbox(&mut done, "");
            // A bare checkbox has no text, so give it an explicit name for screen readers.
            checkbox.widget_info(|| WidgetInfo::selected(Role::CheckBox, true, done, "Completed"));
            done_clicked = checkbox.changed();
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
        // Applied after the row: completing a repeating task adds a new task to the data.
        if done_clicked {
            self.set_done(id, done);
        }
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
                            // Its calendar emoji is not in egui's fonts and would draw as a box.
                            .show_icon(false)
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
        changed |= repeat_picker(ui, task, today);
        changed |= reminder_picker(ui, task, Zoned::now().datetime());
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

#[cfg(test)]
mod tests {
    use jiff::civil::date;

    use super::*;

    #[test]
    fn default_reminder_is_nine_on_a_future_due_date() {
        let now = date(2026, 1, 5).at(14, 10, 0, 0);

        assert_eq!(
            default_reminder_time(Some(date(2026, 1, 6)), now),
            Some(date(2026, 1, 6).at(9, 0, 0, 0))
        );
    }

    #[test]
    fn default_reminder_is_the_next_full_hour_otherwise() {
        let now = date(2026, 1, 5).at(14, 10, 0, 0);

        // Due today at 9:00 has passed, so fall back to a full hour 30+ minutes away.
        assert_eq!(
            default_reminder_time(Some(date(2026, 1, 5)), now),
            Some(date(2026, 1, 5).at(15, 0, 0, 0))
        );
        assert_eq!(
            default_reminder_time(None, date(2026, 1, 5).at(23, 45, 0, 0)),
            Some(date(2026, 1, 6).at(1, 0, 0, 0))
        );
    }
}
