use crate::{
    browser::{self, Entry, Kind, Listing, Query},
    preview::{self, Preview},
    work::Task,
};
use pulse_ui::{self as suite, Palette, egui::*};
use std::{collections::VecDeque, path::Path, time::Duration};

pub enum Pick {
    Reveal(Entry),
    Preview(Entry),
    Open(Entry),
}

#[derive(Default)]
pub struct Finder {
    query: Query,
    task: Option<Task<Listing>>,
    results: Option<Listing>,
    error: Option<String>,
    selected: Option<usize>,
    focus: bool,
    scanned: usize,
}

impl Finder {
    pub fn use_folder(&mut self, folder: &Path, hidden: bool) {
        self.query.root = folder.display().to_string();
        self.query.recursive = true;
        self.query.hidden = hidden;
        self.focus = true;
        self.clear();
    }

    fn clear(&mut self) {
        self.results = None;
        self.selected = None;
        self.error = None;
        self.task = None;
    }

    pub fn poll(&mut self) {
        let Some(task) = &self.task else { return };
        self.scanned = task.progress.stats.lock().unwrap().scanned;
        if let Some(result) = task.take() {
            self.task = None;
            match result {
                Ok(items) => {
                    self.selected = (!items.items.is_empty()).then_some(0);
                    self.results = Some(items);
                }
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
    }

    pub fn draw(&mut self, ui: &mut Ui, t: Palette, current: &Path, hidden: bool) -> Option<Pick> {
        let mut pick = None;
        suite::header(ui, "Find files", |ui| {
            if ui.button("Use active pane").clicked() {
                self.use_folder(current, hidden);
            }
        });
        if self.query.root.is_empty() && !ui.ctx().wants_keyboard_input() {
            self.use_folder(current, hidden);
        }
        let height = (ui.available_height() - 220.).max(124.);
        ScrollArea::vertical().id_salt("find-page").show(ui, |ui| {
            suite::panel(ui, t, |ui| {
                let mut start = false;
                let before = self.query.clone();
                ui.add_enabled_ui(self.task.is_none(), |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Browse").clicked()
                            && let Some(dir) = rfd::FileDialog::new().set_title("Search folder").pick_folder() {
                            self.query.root = dir.display().to_string();
                        }
                        ui.add(TextEdit::singleline(&mut self.query.root).desired_width(f32::INFINITY).hint_text("Folder to search"));
                    });
                    ui.horizontal(|ui| {
                        let response = suite::search(ui, &mut self.query.term, "Part of a file or folder name", ui.available_width() - 119.);
                        if self.focus {
                            response.request_focus();
                            self.focus = false;
                        }
                        start = suite::primary(ui, t, "Search").clicked()
                            || response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter));
                    });
                    ui.horizontal_wrapped(|ui| {
                        for (kind, label) in [(Kind::All, "All"), (Kind::Files, "Files"), (Kind::Folders, "Folders")] {
                            ui.selectable_value(&mut self.query.kind, kind, label);
                        }
                        ui.checkbox(&mut self.query.recursive, "Subfolders");
                        ui.checkbox(&mut self.query.hidden, "Hidden");
                    });
                });
                if self.query != before {
                    self.clear();
                }
                if start {
                    self.clear();
                    let query = self.query.clone();
                    self.task = Some(Task::start(ui.ctx(), "Searching", move |p| browser::search(query, p)));
                }
                if let Some(task) = &self.task {
                    ui.ctx().request_repaint_after(Duration::from_millis(100));
                    ui.horizontal(|ui| {
                        ui.spinner();
                        if ui.button("Cancel").clicked() {
                            task.cancel();
                        }
                        ui.label(format!("{} examined", self.scanned));
                        let label = task.progress.stats.lock().unwrap().label.clone();
                        ui.add(Label::new(&label).truncate()).on_hover_text(label);
                    });
                }
            });
            if let Some(error) = &self.error {
                ui.colored_label(t.danger, error);
            } else if let Some(found) = &self.results {
                ui.horizontal_wrapped(|ui| {
                    suite::badge(ui, t, &format!("{} matches", found.items.len()));
                    ui.label(suite::small(t, format!("{} examined · {} skipped", self.scanned, found.skipped)));
                    if let Some(i) = self.selected {
                        let entry = &found.items[i];
                        if ui.button("Show in pane").clicked() {
                            pick = Some(Pick::Reveal(entry.clone()));
                        }
                        if ui.button("Preview").clicked() {
                            pick = Some(Pick::Preview(entry.clone()));
                        }
                    }
                });
                if found.limited {
                    ui.colored_label(t.warning, "Search limit reached. Narrow the folder or query.");
                }
                ScrollArea::vertical().id_salt("hits").max_height(height).show_rows(ui, 62., found.items.len(), |ui, rows| {
                    for i in rows {
                        let item = &found.items[i];
                        let detail = format!("{}   ·   {}", item.detail(), item.path.display());
                        let response = suite::item(ui, t, &item.name, &detail, self.selected == Some(i)).on_hover_text(detail);
                        if response.clicked() {
                            self.selected = Some(i);
                        }
                        if response.double_clicked() {
                            pick = Some(Pick::Reveal(item.clone()));
                        }
                    }
                });
            } else if self.task.is_none() {
                suite::empty(ui, t, "\u{e721}", "Search inside a folder", "Matches names without regard to case. Double-click a result to select it in Files. Links and offline entries are skipped.");
            }
        });
        pick
    }
}

#[derive(Default)]
pub struct Inspector {
    item: Option<Entry>,
    task: Option<Task<Preview>>,
    content: Option<Preview>,
    texture: Option<TextureHandle>,
    error: Option<String>,
}

impl Inspector {
    pub fn start(&mut self, ctx: &Context, entry: Entry) {
        let item = entry.clone();
        *self = Self {
            item: Some(item),
            task: Some(Task::start(ctx, "Loading preview", move |p| {
                preview::read(&entry, p)
            })),
            ..Self::default()
        };
    }

    pub fn poll(&mut self, ctx: &Context) {
        let Some(result) = self.task.as_ref().and_then(Task::take) else {
            return;
        };
        self.task = None;
        match result {
            Ok(mut content) => {
                if let Preview::Picture { pixels, .. } = &mut content {
                    let pixels = std::mem::replace(pixels, ColorImage::new([0, 0], vec![]));
                    self.texture =
                        Some(ctx.load_texture("file-preview", pixels, TextureOptions::LINEAR));
                }
                self.content = Some(content);
            }
            Err(e) => self.error = Some(format!("{e:#}")),
        }
    }

    pub fn draw(&self, ui: &mut Ui, t: Palette, selected: Option<&Entry>) -> Option<Pick> {
        let mut pick = None;
        suite::header(ui, "Preview", |ui| {
            if let Some(entry) = selected
                && ui.button("Load selection").clicked()
            {
                pick = Some(Pick::Preview(entry.clone()));
            }
            if let Some(item) = &self.item
                && ui.button("Show in pane").clicked()
            {
                pick = Some(Pick::Reveal(item.clone()));
            }
        });
        let Some(item) = &self.item else {
            suite::empty(
                ui,
                t,
                "\u{e7b3}",
                "Read without opening",
                "Select a file or folder in Files, then press F3. Text, images, hex and folder summaries are supported.",
            );
            return pick;
        };
        ScrollArea::vertical()
            .id_salt(("preview", &item.path))
            .show(ui, |ui| {
                suite::panel(ui, t, |ui| {
                    ui.horizontal(|ui| {
                        if ui.button("Copy path").clicked() {
                            ui.ctx().copy_text(item.path.display().to_string());
                        }
                        if ui.button("Open in Windows…").clicked() {
                            pick = Some(Pick::Open(item.clone()));
                        }
                        ui.add(Label::new(suite::section(&item.name)).truncate())
                            .on_hover_text(&item.name);
                    });
                    ui.add(
                        Label::new(suite::small(t, item.path.display().to_string()))
                            .wrap()
                            .selectable(true),
                    );
                    ui.horizontal_wrapped(|ui| {
                        suite::badge(ui, t, &item.kind());
                        if !item.dir {
                            ui.label(format!("{} bytes", item.bytes));
                        }
                        ui.label(suite::small(
                            t,
                            format!(
                                "Modified {}   ·   Created {}",
                                browser::date(item.modified),
                                browser::date(item.created)
                            ),
                        ));
                    });
                });
                if let Some(err) = &self.error {
                    ui.colored_label(t.danger, err);
                }
                if self.task.is_some() {
                    ui.spinner();
                }
                match &self.content {
                    Some(Preview::Sample {
                        kind,
                        text,
                        limited,
                    }) => {
                        suite::panel(ui, t, |ui| {
                            ui.horizontal(|ui| {
                                suite::badge(ui, t, kind);
                                if *limited {
                                    ui.label(suite::small(t, "Beginning only"));
                                }
                                if ui.button("Copy sample").clicked() {
                                    ui.ctx().copy_text(text.clone());
                                }
                            });
                            if text.is_empty() {
                                ui.label(suite::small(t, "Empty file"));
                            } else {
                                ScrollArea::horizontal().show(ui, |ui| {
                                    ui.add(
                                        Label::new(RichText::new(text).monospace())
                                            .extend()
                                            .selectable(true),
                                    );
                                });
                            }
                        });
                    }
                    Some(Preview::Picture { width, height, .. }) => {
                        ui.label(suite::small(
                            t,
                            format!("{width} × {height} px  ·  first frame"),
                        ));
                        if let Some(image) = &self.texture {
                            ui.add(
                                Image::new(image)
                                    .shrink_to_fit()
                                    .max_width(ui.available_width()),
                            );
                        }
                    }
                    Some(Preview::Folder {
                        files,
                        dirs,
                        bytes,
                        names,
                        limited,
                    }) => {
                        suite::panel(ui, t, |ui| {
                            ui.label(suite::section(format!(
                                "{files} files   ·   {dirs} folders   ·   {}",
                                suite::bytes(*bytes)
                            )));
                            ui.label(suite::small(
                                t,
                                if *limited {
                                    "First 20,000 direct children only · showing 40 names"
                                } else {
                                    "Direct children including hidden items · first 40 names"
                                },
                            ));
                            for name in names {
                                ui.add(Label::new(name).truncate()).on_hover_text(name);
                            }
                        });
                    }
                    None => {}
                }
            });
        pick
    }
}

struct Record {
    title: String,
    detail: String,
    failed: bool,
}

#[derive(Default)]
pub struct Journal {
    rows: VecDeque<Record>,
}

impl Journal {
    pub fn record(&mut self, action: &str, detail: String, failed: bool) {
        let title = format!("{}   ·   {action}", chrono::Local::now().format("%H:%M:%S"));
        self.rows.push_front(Record {
            title,
            detail,
            failed,
        });
        self.rows.truncate(100);
    }

    pub fn draw(&mut self, ui: &mut Ui, t: Palette) {
        suite::header(ui, "Activity", |ui| {
            if ui.button("Clear session log").clicked() {
                self.rows.clear();
            }
        });
        ui.label(suite::small(
            t,
            "Last 100 file operations in this session. No history is written to disk.",
        ));
        ScrollArea::vertical().show(ui, |ui| {
            if self.rows.is_empty() {
                suite::empty(
                    ui,
                    t,
                    "\u{e81c}",
                    "No operations yet",
                    "Completed transfers, actions and errors appear here.",
                );
            }
            for row in &self.rows {
                suite::panel(ui, t, |ui| {
                    ui.colored_label(if row.failed { t.danger } else { t.accent }, &row.title);
                    ui.add(Label::new(&row.detail).wrap().selectable(true));
                });
            }
        });
    }
}
