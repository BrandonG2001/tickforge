//! Left sidebar: search, smart views, and user lists.

use eframe::egui::{Key, ScrollArea, TextEdit, Ui};
use rfd::FileDialog;

use super::{Confirm, TodoApp};
use crate::model::View;
use crate::widgets::nav_row;

impl TodoApp {
    /// Draw the sidebar.
    pub(super) fn sidebar(&mut self, ui: &mut Ui) {
        ui.add_space(6.0);
        ui.heading("Tickforge");
        ui.add_space(6.0);

        let search = ui.add(
            TextEdit::singleline(&mut self.search)
                .hint_text("Search (Ctrl+F)")
                .desired_width(f32::INFINITY),
        );
        if std::mem::take(&mut self.focus_search) {
            search.request_focus();
        }
        ui.separator();

        ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                let searching = self.is_searching();
                for view in View::SMART {
                    let count = self.counts_cache.counts.get(view, &self.data);
                    let selected = !searching && self.view == view;
                    if nav_row(ui, selected, self.view_title(view), count).clicked() {
                        self.select_view(view);
                    }
                }
                ui.separator();
                // Index loop (rather than iterating `lists()`) so the body may mutate `self`.
                for index in 0..self.data.lists().len() {
                    self.list_row(ui, index, searching);
                }
                ui.add_space(6.0);
                self.new_list_input(ui);
                ui.add_space(6.0);
                if ui.button("Import from Microsoft To Do...").clicked() {
                    // A native, modal "open file" dialog; it blocks until the user picks.
                    let picked = FileDialog::new()
                        .set_title("Import a Microsoft To Do export")
                        .add_filter("Microsoft To Do export", &["json"])
                        .pick_file();
                    if let Some(path) = picked {
                        self.import_file(&path);
                    }
                }
            });
    }

    fn list_row(&mut self, ui: &mut Ui, index: usize, searching: bool) {
        let list = &self.data.lists()[index];
        let id = list.id();

        // `if let ... && ...` (a "let chain") matches and tests in one condition.
        if let Some((renaming_id, name)) = &mut self.renaming
            && *renaming_id == id
        {
            let response = ui.add(TextEdit::singleline(name).desired_width(f32::INFINITY));
            if response.lost_focus() {
                let new_name = name.trim();
                if ui.input(|input| input.key_pressed(Key::Enter)) && !new_name.is_empty() {
                    if let Err(error) = self.data.rename_list(id, new_name) {
                        self.notice = Some(error.to_string());
                    }
                    self.mark_changed();
                }
                self.renaming = None;
            } else if !response.has_focus() {
                // First frame of renaming: move the keyboard focus into the box.
                response.request_focus();
            }
            return;
        }

        let count = self
            .counts_cache
            .counts
            .per_list
            .get(index)
            .copied()
            .unwrap_or(0);
        let selected = !searching && self.view == View::List(id);
        let is_inbox = id == self.data.inbox();
        let response = nav_row(ui, selected, &list.name, count);

        // Closures capture only the fields they use, so these borrows do not conflict.
        response.context_menu(|ui| {
            if ui.button("Rename list").clicked() {
                self.renaming = Some((id, list.name.clone()));
                ui.close();
            }
            if !is_inbox && ui.button("Delete list").clicked() {
                self.confirm = Some(Confirm::DeleteList(id));
                ui.close();
            }
        });
        if response.clicked() {
            self.select_view(View::List(id));
        }
    }

    fn new_list_input(&mut self, ui: &mut Ui) {
        let response = ui.add(
            TextEdit::singleline(&mut self.drafts.list)
                .hint_text("+ New list")
                .desired_width(f32::INFINITY),
        );
        if !(response.lost_focus() && ui.input(|input| input.key_pressed(Key::Enter))) {
            return;
        }
        let name = self.drafts.list.trim();
        if name.is_empty() {
            return;
        }
        let id = self.data.add_list(name);
        self.drafts.list.clear();
        self.select_view(View::List(id));
        self.mark_changed();
    }
}
