use crate::{
    browser::{self, Entry, Location},
    files::Operation,
    guard,
    pages::{Finder, Inspector, Journal, Pick},
    pane::{Command, Nav, Pane},
    prompt::Prompt,
    work::Task,
};
use anyhow::{Context as _, Result, ensure};
use pulse_ui::{self as suite, Palette, Shell, eframe, egui::*};
use std::{
    path::PathBuf,
    time::{Duration, Instant},
};

const FILES: usize = 0;
const PLACES: usize = 1;
const FIND: usize = 2;
const PREVIEW: usize = 3;
const ACTIVITY: usize = 4;
const PAGES: &[(&str, &str)] = &[
    ("\u{e8b7}", "Files"),
    ("\u{e734}", "Places"),
    ("\u{e721}", "Find files"),
    ("\u{e7b3}", "Preview"),
    ("\u{e81c}", "Activity"),
];

struct Clip {
    entries: Vec<Entry>,
    moving: bool,
}

struct OperationTask {
    name: &'static str,
    start: Instant,
    transfer: bool,
    refresh: bool,
    task: Task<Vec<PathBuf>>,
}

pub struct Commander {
    shell: Shell,
    page: usize,
    active: usize,
    panes: [Pane; 2],
    favorites: Vec<PathBuf>,
    drives: Vec<PathBuf>,
    home: PathBuf,
    finder: Finder,
    preview: Inspector,
    journal: Journal,
    clip: Option<Clip>,
    resolving: Option<(usize, Task<Vec<Location>>)>,
    prompt: Option<Prompt>,
    operation: Option<OperationTask>,
    error: Option<String>,
}

impl Commander {
    pub fn new(ctx: &Context, shell: Shell) -> Self {
        let home = std::env::var_os("USERPROFILE")
            .map(PathBuf::from)
            .unwrap_or_else(|| PathBuf::from(r"C:\"));
        let root = home.ancestors().last().unwrap_or(&home).to_owned();
        let favorites = browser::load_favorites(&shell.dir.join("favorites.json"));
        let error = favorites
            .as_ref()
            .err()
            .map(|e| format!("Cannot load favorites: {e:#}"));
        Self {
            shell,
            page: FILES,
            active: 0,
            panes: [Pane::new(ctx, home.clone()), Pane::new(ctx, root)],
            favorites: favorites.unwrap_or_default(),
            drives: guard::drives(),
            home,
            finder: Finder::default(),
            preview: Inspector::default(),
            journal: Journal::default(),
            clip: None,
            resolving: None,
            prompt: None,
            operation: None,
            error,
        }
    }

    fn resolve(&mut self, ctx: &Context, paths: Vec<PathBuf>) {
        self.resolving = Some((
            self.active,
            Task::start(ctx, "Checking paths", move |p| browser::locations(paths, p)),
        ));
    }

    fn pick(&mut self, ctx: &Context, pick: Pick) -> Result<()> {
        match pick {
            Pick::Reveal(entry) => {
                let folder = entry.path.parent().context("Missing parent")?.to_owned();
                self.panes[self.active].open(
                    ctx,
                    vec![Location {
                        folder,
                        highlight: vec![entry.path],
                    }],
                )?;
                self.page = FILES;
            }
            Pick::Preview(entry) => {
                self.preview.start(ctx, entry);
                self.page = PREVIEW;
            }
            Pick::Open(entry) => self.propose(Operation::Open(entry))?,
        }
        Ok(())
    }

    fn propose(&mut self, operation: Operation) -> Result<()> {
        ensure!(
            self.operation.is_none(),
            "Wait for the current file operation"
        );
        self.prompt = Some(Prompt::new(operation));
        Ok(())
    }

    fn begin(&mut self, ctx: &Context, operation: Operation) {
        let name = operation.label();
        let transfer = matches!(operation, Operation::Transfer { .. });
        let refresh = !matches!(operation, Operation::Open(_));
        self.operation = Some(OperationTask {
            name,
            transfer,
            refresh,
            start: Instant::now(),
            task: Task::start(ctx, name, move |p| operation.run(p)),
        });
    }

    fn poll(&mut self, ctx: &Context) {
        self.finder.poll();
        self.preview.poll(ctx);
        for pane in &mut self.panes {
            pane.poll();
        }
        if let Some((side, task)) = &self.resolving
            && let Some(result) = task.take()
        {
            let side = *side;
            self.resolving = None;
            match result.and_then(|locations| self.panes[side].open(ctx, locations)) {
                Ok(()) => {
                    self.active = side;
                    self.page = FILES;
                }
                Err(e) => self.error = Some(format!("{e:#}")),
            }
        }
        let Some(result) = self.operation.as_ref().and_then(|op| op.task.take()) else {
            return;
        };
        let op = self.operation.take().unwrap();
        let stats = op.task.progress.stats.lock().unwrap().clone();
        let elapsed = op.start.elapsed().as_secs_f32();
        let mut highlight = vec![];
        match result {
            Ok(paths) => {
                let count = if paths.is_empty() {
                    String::new()
                } else {
                    format!("{} items · ", paths.len())
                };
                let summary = format!("{} complete · {count}{elapsed:.1}s", op.name);
                let names = paths
                    .iter()
                    .take(12)
                    .map(|path| path.display().to_string())
                    .collect::<Vec<_>>()
                    .join("\n");
                self.journal
                    .record(op.name, format!("{summary}\n{names}"), false);
                self.shell.notice(summary);
                highlight = paths;
            }
            Err(e) => {
                let message = if op.transfer {
                    format!(
                        "{} stopped · {} of {} items finished.\n{e:#}",
                        op.name, stats.done, stats.total
                    )
                } else {
                    format!("{}: {e:#}", op.name)
                };
                self.journal.record(op.name, message.clone(), true);
                self.error = Some(message);
            }
        }
        if op.refresh {
            for pane in &mut self.panes {
                if let Some(dir) = highlight.first().and_then(|path| path.parent())
                    && browser::same(pane.path(), dir)
                {
                    pane.tabs[pane.tab].highlight = highlight.clone();
                }
                pane.refresh(ctx);
            }
            self.preview = Inspector::default();
            if self.clip.as_ref().is_some_and(|clip| clip.moving) {
                self.clip = None;
            }
        }
    }

    fn dispatch(&mut self, ctx: &Context, command: Command) -> Result<()> {
        let side = self.active;
        let pane = &self.panes[side];
        let selected = || -> Result<Vec<Entry>> {
            ensure!(
                !pane.view.selected.is_empty(),
                "Select files or folders first"
            );
            Ok(pane.view.selected())
        };
        let current = || pane.view.current().cloned().context("Select an item first");
        match command {
            Command::Navigate(nav) => {
                self.resolving = None;
                self.panes[side].navigate(ctx, nav)?;
                self.page = FILES;
            }
            Command::Resolve(path) => self.resolve(ctx, vec![path]),
            Command::Pick => {
                if let Some(path) = rfd::FileDialog::new()
                    .set_title("Open folder in pane")
                    .pick_folder()
                {
                    self.resolve(ctx, vec![path]);
                }
            }
            Command::Favorite => {
                browser::toggle_favorite(
                    &self.shell.dir.join("favorites.json"),
                    &mut self.favorites,
                    pane.path(),
                )?;
            }
            Command::Enter => {
                let item = current()?;
                if item.dir {
                    self.panes[side].navigate(ctx, Nav::Go(item.path))?;
                } else {
                    self.pick(ctx, Pick::Preview(item))?;
                }
            }
            Command::Preview => self.pick(ctx, Pick::Preview(current()?))?,
            Command::Windows => self.pick(ctx, Pick::Open(current()?))?,
            Command::Transfer(moving) => {
                self.propose(Operation::Transfer {
                    entries: selected()?,
                    destination: self.panes[1 - side].path().to_owned(),
                    moving,
                    keep_both: false,
                })?;
            }
            Command::Clipboard(moving) => {
                let entries = selected()?;
                self.shell.notice(format!(
                    "{} items ready to {}. Use Ctrl+V in the destination pane.",
                    entries.len(),
                    if moving { "move" } else { "copy" }
                ));
                self.clip = Some(Clip { entries, moving });
            }
            Command::Paste => {
                let clip = self
                    .clip
                    .as_ref()
                    .context("Copy or cut items in Commander first")?;
                self.propose(Operation::Transfer {
                    entries: clip.entries.clone(),
                    destination: pane.path().to_owned(),
                    moving: clip.moving,
                    keep_both: false,
                })?;
            }
            Command::CopyPaths => {
                let paths = selected()?
                    .into_iter()
                    .map(|e| e.path.display().to_string())
                    .collect::<Vec<_>>();
                ctx.copy_text(paths.join("\r\n"));
                self.shell.notice("Paths copied to the Windows clipboard.");
            }
            Command::Rename => {
                ensure!(
                    pane.view.selected.len() == 1,
                    "Select exactly one item to rename"
                );
                let item = current()?;
                let name = item.name.clone();
                self.propose(Operation::Rename(item, name))?;
            }
            Command::Folder => {
                ensure!(pane.ready(), "Open a folder first");
                self.propose(Operation::Folder(pane.path().to_owned(), String::new()))?;
            }
            Command::Recycle => self.propose(Operation::Recycle(selected()?, false))?,
            Command::Find => {
                self.finder
                    .use_folder(pane.path(), pane.tabs[pane.tab].hidden);
                self.page = FIND;
            }
        }
        Ok(())
    }

    fn keyboard(&mut self, ctx: &Context) -> Option<Command> {
        if self.prompt.is_some()
            || self.error.is_some()
            || Popup::is_any_open(ctx)
            || ctx.memory(|m| m.top_modal_layer().is_some())
        {
            return None;
        }
        if self.page == PREVIEW && ctx.input_mut(|i| i.consume_key(Modifiers::NONE, Key::Escape)) {
            self.page = FILES;
            return None;
        }
        if self.page != FILES || ctx.wants_keyboard_input() {
            return None;
        }
        let mut tab_focus = false;
        let command = ctx.input_mut(|i| {
            let ctrl = Modifiers::CTRL;
            let alt = Modifiers::ALT;
            let shift = Modifiers::SHIFT;
            let none = Modifiers::NONE;
            // egui-winit translates clipboard key presses before delivering ordinary keys.
            for event in &i.events {
                match event {
                    Event::Copy if i.modifiers.shift => return Some(Command::CopyPaths),
                    Event::Copy => return Some(Command::Clipboard(false)),
                    Event::Cut => return Some(Command::Clipboard(true)),
                    Event::Paste(_) => return Some(Command::Paste),
                    // Empty/non-text Windows clipboards don't generate a Paste event.
                    Event::Key {
                        key: Key::V,
                        pressed: false,
                        modifiers,
                        ..
                    } if modifiers.ctrl && self.clip.is_some() => return Some(Command::Paste),
                    _ => {}
                }
            }
            for (mods, key, cmd) in [
                (ctrl | shift, Key::F, Command::Find),
                (ctrl | shift, Key::N, Command::Folder),
                (ctrl | shift, Key::C, Command::CopyPaths),
                (ctrl, Key::T, Command::Navigate(Nav::NewTab)),
                (ctrl, Key::W, Command::Navigate(Nav::CloseTab)),
                (
                    ctrl,
                    Key::Tab,
                    Command::Navigate(Nav::Switch(self.panes[self.active].tab + 1)),
                ),
                (ctrl, Key::L, Command::Navigate(Nav::Address)),
                (ctrl, Key::F, Command::Navigate(Nav::Filter)),
                (ctrl, Key::R, Command::Navigate(Nav::Reload)),
                (ctrl, Key::H, Command::Navigate(Nav::Hidden)),
                (ctrl, Key::A, Command::Navigate(Nav::SelectAll)),
                (ctrl, Key::C, Command::Clipboard(false)),
                (ctrl, Key::X, Command::Clipboard(true)),
                (ctrl, Key::V, Command::Paste),
                (alt, Key::ArrowLeft, Command::Navigate(Nav::Back)),
                (alt, Key::ArrowRight, Command::Navigate(Nav::Forward)),
                (alt, Key::ArrowUp, Command::Navigate(Nav::Up)),
                (none, Key::Backspace, Command::Navigate(Nav::Up)),
                (
                    shift,
                    Key::ArrowUp,
                    Command::Navigate(Nav::Walk(false, true)),
                ),
                (
                    shift,
                    Key::ArrowDown,
                    Command::Navigate(Nav::Walk(true, true)),
                ),
                (
                    none,
                    Key::ArrowUp,
                    Command::Navigate(Nav::Walk(false, false)),
                ),
                (
                    none,
                    Key::ArrowDown,
                    Command::Navigate(Nav::Walk(true, false)),
                ),
                (none, Key::F2, Command::Rename),
                (none, Key::F3, Command::Preview),
                (none, Key::F4, Command::Windows),
                (none, Key::F5, Command::Transfer(false)),
                (none, Key::F6, Command::Transfer(true)),
                (none, Key::F7, Command::Folder),
                (none, Key::Delete, Command::Recycle),
                (none, Key::Enter, Command::Enter),
            ] {
                if i.consume_key(mods, key) {
                    tab_focus = key == Key::Tab;
                    return Some(cmd);
                }
            }
            if i.consume_key(none, Key::Tab) {
                tab_focus = true;
                self.active = 1 - self.active;
            }
            if i.consume_key(none, Key::Escape) {
                self.clip = None;
                self.panes[self.active].view.selected.clear();
            }
            None
        });
        if tab_focus {
            ctx.memory_mut(|m| m.move_focus(FocusDirection::None));
        }
        command
    }

    fn toolbar(&mut self, ui: &mut Ui, t: Palette) -> Option<Command> {
        let mut command = None;
        suite::header(ui, "Files", |ui| {
            if suite::glyph_button(ui, "\u{e721}", "Find files   Ctrl+Shift+F").clicked() {
                command = Some(Command::Find);
            }
            if suite::glyph_button(ui, "\u{e8ab}", "Swap panes").clicked() {
                self.panes.swap(0, 1);
                self.active = 1 - self.active;
                self.resolving = None;
            }
            if let Some(clip) = &self.clip {
                let label = format!(
                    "Paste {} ({})",
                    if clip.moving { "move" } else { "copy" },
                    clip.entries.len()
                );
                if ui
                    .button(label)
                    .on_hover_text("Paste into active pane   Ctrl+V · Esc clears")
                    .clicked()
                {
                    command = Some(Command::Paste);
                }
            }
            suite::badge(
                ui,
                t,
                if self.active == 0 {
                    "Left → Right"
                } else {
                    "Right → Left"
                },
            );
        });
        let selected = self.panes[self.active].view.selected.len();
        let free = self.operation.is_none();
        ui.horizontal_wrapped(|ui| {
            ui.spacing_mut().item_spacing.x = 6.;
            ui.spacing_mut().button_padding.x = 9.;
            for (title, tooltip, enabled, cmd) in [
                (
                    "Copy",
                    "Copy to folder   F5",
                    free && selected > 0,
                    Command::Transfer(false),
                ),
                (
                    "Move",
                    "Move to folder   F6",
                    free && selected > 0,
                    Command::Transfer(true),
                ),
                ("New folder", "New folder   F7", free, Command::Folder),
                (
                    "Rename",
                    "Rename   F2",
                    free && selected == 1,
                    Command::Rename,
                ),
                (
                    "Recycle",
                    "Send to Recycle Bin   Del",
                    free && selected > 0,
                    Command::Recycle,
                ),
                (
                    "Preview",
                    "Preview selection   F3",
                    selected > 0,
                    Command::Preview,
                ),
            ] {
                if ui
                    .add_enabled(enabled, Button::new(title))
                    .on_hover_text(tooltip)
                    .clicked()
                {
                    command = Some(cmd);
                }
            }
            ui.menu_button("More", |ui| {
                for (text, cmd) in [
                    ("Select all   Ctrl+A", Command::Navigate(Nav::SelectAll)),
                    ("Copy   Ctrl+C", Command::Clipboard(false)),
                    ("Cut   Ctrl+X", Command::Clipboard(true)),
                    ("Paste   Ctrl+V", Command::Paste),
                    ("Copy paths   Ctrl+Shift+C", Command::CopyPaths),
                    ("Open in Windows…   F4", Command::Windows),
                    ("Find files   Ctrl+Shift+F", Command::Find),
                ] {
                    if ui.button(text).clicked() {
                        command = Some(cmd);
                        ui.close();
                    }
                }
            });
        });
        command
    }

    fn files(&mut self, ui: &mut Ui, t: Palette) -> Option<Command> {
        let mut command = self.toolbar(ui, t);
        ui.columns(2, |columns| {
            for (side, column) in columns.iter_mut().enumerate() {
                column.push_id(side, |ui| {
                    let (focus, action) = self.panes[side].draw(
                        ui,
                        t,
                        side,
                        side == self.active,
                        &self.favorites,
                        &self.drives,
                    );
                    if focus && command.is_none() {
                        self.active = side;
                        command = action;
                    }
                });
            }
        });
        command
    }

    fn places(&mut self, ui: &mut Ui, t: Palette) -> Option<Command> {
        let mut command = None;
        suite::header(ui, "Places", |ui| {
            if ui.button("Refresh drives").clicked() {
                self.drives = guard::drives();
            }
            ui.selectable_value(&mut self.active, 1, "Right pane");
            ui.selectable_value(&mut self.active, 0, "Left pane");
        });
        let pane = &self.panes[self.active];
        let tab = &pane.tabs[pane.tab];
        let mut remove = None;
        ScrollArea::vertical().id_salt("places").show(ui, |ui| {
            suite::panel(ui, t, |ui| {
                ui.label(suite::section("This PC"));
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .button("Home")
                        .on_hover_text(self.home.display().to_string())
                        .clicked()
                    {
                        command = Some(Command::Navigate(Nav::Go(self.home.clone())));
                    }
                    for drive in &self.drives {
                        if ui.button(drive.display().to_string()).clicked() {
                            command = Some(Command::Navigate(Nav::Go(drive.clone())));
                        }
                    }
                    if ui.button("Browse…").clicked() {
                        command = Some(Command::Pick);
                    }
                });
            });
            suite::panel(ui, t, |ui| {
                ui.horizontal(|ui| {
                    ui.label(suite::section("Favorites"));
                    if ui
                        .add_enabled(pane.ready(), Button::new("Toggle current"))
                        .clicked()
                    {
                        command = Some(Command::Favorite);
                    }
                    ui.add(
                        Label::new(suite::small(t, pane.path().display().to_string())).truncate(),
                    );
                });
                if self.favorites.is_empty() {
                    ui.label(suite::small(
                        t,
                        "Use the star above a pane to save its folder.",
                    ));
                }
                for path in &self.favorites {
                    ui.horizontal(|ui| {
                        if suite::glyph_button(ui, "\u{e711}", "Remove favorite").clicked() {
                            remove = Some(path.clone());
                        }
                        let text = path.display().to_string();
                        if suite::item(
                            ui,
                            t,
                            &browser::title(path),
                            &text,
                            browser::same(path, pane.path()),
                        )
                        .on_hover_text(text)
                        .clicked()
                        {
                            command = Some(Command::Navigate(Nav::Go(path.clone())));
                        }
                    });
                }
            });
            suite::panel(ui, t, |ui| {
                ui.label(suite::section("History · current tab"));
                for (index, path) in tab.history.iter().enumerate().rev() {
                    let text = path.display().to_string();
                    if suite::item(ui, t, &browser::title(path), &text, tab.index == index)
                        .on_hover_text(text)
                        .clicked()
                    {
                        command = Some(Command::Navigate(Nav::Jump(index)));
                    }
                }
            });
        });
        if let Some(path) = remove
            && let Err(e) = browser::toggle_favorite(
                &self.shell.dir.join("favorites.json"),
                &mut self.favorites,
                &path,
            )
        {
            self.error = Some(format!("{e:#}"));
        }
        command
    }

    fn progress(&mut self, ui: &mut Ui, t: Palette) {
        if let Some((_, task)) = &self.resolving {
            ui.horizontal(|ui| {
                ui.spinner();
                if ui.button("Cancel").clicked() {
                    task.cancel();
                }
                ui.add(Label::new(task.progress.stats.lock().unwrap().label.clone()).truncate());
            });
        }
        if let Some(op) = &self.operation {
            ui.ctx().request_repaint_after(Duration::from_millis(100));
            let stats = op.task.progress.stats.lock().unwrap().clone();
            ui.horizontal(|ui| {
                ui.spinner();
                if op.transfer {
                    if ui
                        .add_enabled(!op.task.progress.cancelled(), Button::new("Cancel"))
                        .clicked()
                    {
                        op.task.cancel();
                    }
                    ui.label(format!(
                        "{}/{}  ·  {}",
                        stats.done,
                        stats.total,
                        suite::bytes(stats.bytes)
                    ));
                }
                ui.add(Label::new(suite::small(t, &stats.label)).truncate())
                    .on_hover_text(stats.label);
            });
            if op.transfer {
                let fraction = if stats.size > 0 {
                    stats.current as f32 / stats.size as f32
                } else {
                    stats.done as f32 / stats.total.max(1) as f32
                };
                suite::meter(ui, t, fraction, t.accent);
            }
        }
    }

    fn modals(&mut self, ctx: &Context) {
        let t = self.shell.t;
        if let Some(error) = &self.error {
            if suite::dialog(ctx, t, "Commander", |ui| {
                ScrollArea::vertical().max_height(260.).show(ui, |ui| {
                    ui.add(Label::new(error).wrap().selectable(true));
                });
                ui.button("Close").clicked()
            }) {
                self.error = None;
            }
        } else if let Some(prompt) = &mut self.prompt
            && let Some(confirmed) = prompt.show(ctx, t)
        {
            let prompt = self.prompt.take().unwrap();
            if confirmed {
                self.begin(ctx, prompt.operation);
            }
        }
    }
}

impl eframe::App for Commander {
    fn update(&mut self, ctx: &Context, _: &mut eframe::Frame) {
        self.poll(ctx);
        if let Some(command) = self.keyboard(ctx)
            && let Err(e) = self.dispatch(ctx, command)
        {
            self.shell.notice(format!("{e:#}"));
        }
        self.shell.nav(
            ctx,
            &mut self.page,
            PAGES,
            "Tab   Switch pane\nCtrl+B   Sidebar",
        );
        let inputs = suite::dropped(ctx);
        if !inputs.is_empty() {
            if self.prompt.is_some() || self.error.is_some() {
                self.shell.notice("Close the dialog and drop again.");
            } else {
                self.resolve(ctx, inputs);
            }
        }
        let t = self.shell.t;
        let mut command = None;
        let mut pick = None;
        suite::body(t).show(ctx, |ui| {
            self.progress(ui, t);
            match self.page {
                FILES => command = self.files(ui, t),
                PLACES => command = self.places(ui, t),
                FIND => {
                    let pane = &self.panes[self.active];
                    pick = self
                        .finder
                        .draw(ui, t, pane.path(), pane.tabs[pane.tab].hidden);
                }
                PREVIEW => {
                    pick = self
                        .preview
                        .draw(ui, t, self.panes[self.active].view.current())
                }
                ACTIVITY => self.journal.draw(ui, t),
                _ => unreachable!(),
            }
        });
        if let Some(command) = command
            && let Err(e) = self.dispatch(ctx, command)
        {
            self.shell.notice(format!("{e:#}"));
        }
        if let Some(pick) = pick
            && let Err(e) = self.pick(ctx, pick)
        {
            self.shell.notice(format!("{e:#}"));
        }
        self.modals(ctx);
        self.shell.finish(ctx);
    }
}

impl Drop for Commander {
    fn drop(&mut self) {
        if let Some(op) = self.operation.as_mut() {
            op.task.stop_and_wait();
        }
    }
}
