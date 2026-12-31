use crate::{browser::Entry, files::Operation, guard};
use pulse_ui::{self as suite, Palette, egui::*};
use std::path::PathBuf;

pub struct Prompt {
    pub operation: Operation,
    target: String,
    focus: bool,
    error: Option<String>,
}

fn paths(ui: &mut Ui, t: Palette, entries: &[Entry]) {
    let bytes = entries
        .iter()
        .map(|e| e.bytes)
        .fold(0u64, u64::saturating_add);
    let folders = entries.iter().filter(|e| e.dir).count();
    ui.label(suite::small(
        t,
        format!(
            "{} items · {folders} folders · {} excluding folder contents",
            entries.len(),
            suite::bytes(bytes)
        ),
    ));
    ScrollArea::vertical()
        .id_salt("sources")
        .max_height(106.)
        .show_rows(ui, 22., entries.len(), |ui, range| {
            for index in range {
                let text = entries[index].path.display().to_string();
                ui.add_sized(
                    [ui.available_width(), 22.],
                    Label::new(&text).truncate().halign(Align::Min),
                )
                .on_hover_text(text);
            }
        });
}

impl Prompt {
    pub fn new(operation: Operation) -> Self {
        let target = match &operation {
            Operation::Transfer { destination, .. } => destination.display().to_string(),
            _ => String::new(),
        };
        Self {
            operation,
            target,
            focus: true,
            error: None,
        }
    }

    pub fn show(&mut self, ctx: &Context, t: Palette) -> Option<bool> {
        let label = self.operation.label();
        let mut accept = false;
        let mut cancel = false;
        let modal = Modal::new("file-action".into()).frame(suite::card(t)).show(ctx, |ui| {
            ui.set_width(485.);
            ui.label(suite::section(label));
            let mut enabled = true;
            ScrollArea::vertical().max_height((ctx.content_rect().height() - 170.).max(120.)).show(ui, |ui| {
                match &mut self.operation {
                    Operation::Transfer { entries, moving, keep_both, .. } => {
                        paths(ui, t, entries);
                        ui.label("Destination folder");
                        ui.horizontal(|ui| {
                            if ui.button("Browse").clicked()
                                && let Some(dir) = rfd::FileDialog::new().set_title("Destination folder").pick_folder() {
                                self.target = dir.display().to_string();
                            }
                            ui.add(TextEdit::singleline(&mut self.target).desired_width(f32::INFINITY));
                        });
                        ui.checkbox(keep_both, "Keep both · number incoming names on collision");
                        ui.label(suite::small(t, "No overwrite or folder merge. By default, a name collision stops the batch."));
                        if *moving {
                            ui.colored_label(t.warning, "Move removes the originals from this location. Across drives they are removed only after the copies are verified.");
                        }
                    }
                    Operation::Folder(parent, name) => {
                        ui.label(parent.display().to_string());
                        accept = name_field(ui, name, self.focus);
                    }
                    Operation::Rename(entry, name) => {
                        ui.label(entry.path.display().to_string());
                        accept = name_field(ui, name, self.focus);
                        ui.label(suite::small(t, "Include the extension. Existing names are never replaced."));
                    }
                    Operation::Recycle(entries, confirmed) => {
                        paths(ui, t, entries);
                        ui.colored_label(t.warning, "Send these items, including all contents of selected folders, to the Windows Recycle Bin?");
                        ui.label("Only local fixed drives. If Windows offers permanent deletion instead, cancel its prompt.");
                        ui.checkbox(confirmed, "I reviewed these items");
                        enabled = *confirmed;
                    }
                    Operation::Open(entry) => {
                        ui.label(entry.path.display().to_string());
                        ui.colored_label(t.warning, "Use the default Windows action? This may run a program or script. Open only files you trust.");
                    }
                }
                if let Some(error) = &self.error {
                    ui.colored_label(t.danger, error);
                }
            });
            self.focus = false;
            ui.horizontal(|ui| {
                cancel = ui.button("Cancel").clicked();
                ui.add_enabled_ui(enabled, |ui| {
                    accept |= suite::primary(ui, t, label).clicked();
                });
            });
        });
        if cancel || modal.should_close() {
            return Some(false);
        }
        if accept {
            let valid = match &mut self.operation {
                Operation::Folder(_, name) | Operation::Rename(_, name) => guard::component(name),
                Operation::Transfer { destination, .. } => {
                    *destination = PathBuf::from(self.target.trim().trim_matches('"'));
                    guard::validate(destination)
                }
                _ => Ok(()),
            };
            if let Err(e) = valid {
                self.error = Some(format!("{e:#}"));
            } else {
                return Some(true);
            }
        }
        None
    }
}

fn name_field(ui: &mut Ui, value: &mut String, focus: bool) -> bool {
    let field = ui.add(
        TextEdit::singleline(value)
            .hint_text("New name")
            .desired_width(f32::INFINITY),
    );
    if focus {
        field.request_focus();
        if let Some(mut state) = TextEdit::load_state(ui.ctx(), field.id) {
            state.cursor.set_char_range(Some(text::CCursorRange::two(
                text::CCursor::new(0),
                text::CCursor::new(value.chars().count()),
            )));
            state.store(ui.ctx(), field.id);
        }
    }
    field.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter))
}
