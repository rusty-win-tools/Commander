use crate::{
    browser::{self, Entry, Listing, Location, Sort, Tab, View},
    work::Task,
};
use anyhow::{Result, ensure};
use pulse_ui::{self as suite, Palette, egui::*};
use std::path::{Path, PathBuf};

const MAX_TABS: usize = 96;
const LINE: f32 = 31.;

pub enum Nav {
    Go(PathBuf),
    Jump(usize),
    Up,
    Back,
    Forward,
    NewTab,
    CloseTab,
    Switch(usize),
    Reload,
    Address,
    Filter,
    Hidden,
    SelectAll,
    Walk(bool, bool),
}

pub enum Command {
    Navigate(Nav),
    Resolve(PathBuf),
    Pick,
    Favorite,
    Enter,
    Preview,
    Windows,
    Transfer(bool),
    Clipboard(bool),
    Paste,
    CopyPaths,
    Rename,
    Folder,
    Recycle,
    Find,
}

pub struct Pane {
    pub tabs: Vec<Tab>,
    pub tab: usize,
    pub view: View,
    task: Option<Task<Listing>>,
    error: Option<String>,
    address: Option<String>,
    focus_address: bool,
    focus_filter: bool,
    reveal_tab: bool,
    revision: u64,
}

pub fn icon(ui: &mut Ui, glyph: &str, tip: &str, enabled: bool, active: bool) -> Response {
    ui.add_enabled(
        enabled,
        Button::new(RichText::new(glyph).font(suite::symbol(15.)))
            .min_size(vec2(26., 27.))
            .selected(active),
    )
    .on_hover_text(tip)
}

impl Pane {
    pub fn new(ctx: &Context, path: PathBuf) -> Self {
        let mut pane = Self {
            tabs: vec![Tab::new(Location::folder(path))],
            tab: 0,
            view: View::default(),
            task: None,
            error: None,
            address: None,
            focus_address: false,
            focus_filter: false,
            reveal_tab: true,
            revision: 0,
        };
        pane.refresh(ctx);
        pane
    }

    pub fn path(&self) -> &Path {
        self.tabs[self.tab].path()
    }

    pub fn ready(&self) -> bool {
        self.task.is_none() && self.error.is_none()
    }

    pub fn refresh(&mut self, ctx: &Context) {
        self.address = None;
        self.error = None;
        self.view = View::default();
        self.revision = self.revision.wrapping_add(1);
        self.reveal_tab = true;
        let path = self.path().to_owned();
        self.task = Some(Task::start(ctx, "Opening folder", move |p| {
            browser::list(&path, p)
        }));
    }

    pub fn poll(&mut self) {
        let Some(result) = self.task.as_ref().and_then(Task::take) else {
            return;
        };
        self.task = None;
        match result {
            Ok(listing) => self.view = View::load(listing, &mut self.tabs[self.tab]),
            Err(err) => self.error = Some(format!("{err:#}")),
        }
    }

    pub fn open(&mut self, ctx: &Context, locations: Vec<Location>) -> Result<()> {
        ensure!(
            self.tabs.len() + locations.len().saturating_sub(1) <= MAX_TABS,
            "Close tabs first. Each pane supports {MAX_TABS} tabs"
        );
        let mut locations = locations.into_iter();
        if let Some(first) = locations.next() {
            self.tabs[self.tab].go(first);
            self.tabs.extend(locations.map(Tab::new));
            self.refresh(ctx);
        }
        Ok(())
    }

    pub fn navigate(&mut self, ctx: &Context, nav: Nav) -> Result<()> {
        match nav {
            Nav::Go(path) => self.tabs[self.tab].go(Location::folder(path)),
            Nav::Jump(index) => self.tabs[self.tab].jump(index),
            Nav::Back | Nav::Forward => {
                let tab = &mut self.tabs[self.tab];
                if matches!(nav, Nav::Back) && tab.index > 0 {
                    tab.jump(tab.index - 1);
                } else if matches!(nav, Nav::Forward) && tab.index + 1 < tab.history.len() {
                    tab.jump(tab.index + 1);
                } else {
                    return Ok(());
                }
            }
            Nav::Up => {
                let Some(parent) = self.path().parent().map(Path::to_owned) else {
                    return Ok(());
                };
                self.tabs[self.tab].go(Location::folder(parent));
            }
            Nav::NewTab => {
                ensure!(
                    self.tabs.len() < MAX_TABS,
                    "Close a tab first (limit {MAX_TABS})"
                );
                self.tabs
                    .push(Tab::new(Location::folder(self.path().to_owned())));
                self.tab = self.tabs.len() - 1;
            }
            Nav::CloseTab => {
                if self.tabs.len() == 1 {
                    return Ok(());
                }
                self.tabs.remove(self.tab);
                self.tab = self.tab.min(self.tabs.len() - 1);
            }
            Nav::Switch(index) => self.tab = index % self.tabs.len(),
            Nav::Reload => {}
            Nav::Address => {
                self.address = Some(self.path().display().to_string());
                self.focus_address = true;
                return Ok(());
            }
            Nav::Hidden => {
                let tab = &mut self.tabs[self.tab];
                tab.hidden = !tab.hidden;
                self.view.arrange(tab);
                return Ok(());
            }
            Nav::Filter => {
                self.focus_filter = true;
                return Ok(());
            }
            Nav::SelectAll => {
                self.view.all();
                return Ok(());
            }
            Nav::Walk(down, shift) => {
                self.view.walk(down, shift);
                return Ok(());
            }
        }
        self.refresh(ctx);
        Ok(())
    }

    fn tab_bar(
        &mut self,
        ui: &mut Ui,
        t: Palette,
        side: usize,
        active: bool,
        command: &mut Option<Command>,
    ) {
        ui.horizontal(|ui| {
            let letter = if side == 0 { "L" } else { "R" };
            ui.label(
                RichText::new(letter)
                    .font(suite::bold(14.))
                    .color(if active { t.accent } else { t.sub }),
            );
            let width = (ui.available_width() - 66.).max(64.);
            ScrollArea::horizontal()
                .id_salt("tabs")
                .max_width(width)
                .auto_shrink([false, true])
                .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
                .show(ui, |ui| {
                    ui.horizontal(|ui| {
                        for (i, tab) in self.tabs.iter().enumerate() {
                            let name = browser::title(tab.path());
                            let label = if name.chars().count() > 18 {
                                format!("{}…", name.chars().take(17).collect::<String>())
                            } else {
                                name
                            };
                            let r = ui
                                .selectable_label(i == self.tab, label)
                                .on_hover_text(tab.path().display().to_string());
                            if self.reveal_tab && i == self.tab {
                                r.scroll_to_me(None);
                            }
                            if r.clicked() && i != self.tab {
                                *command = Some(Command::Navigate(Nav::Switch(i)));
                            }
                        }
                    });
                });
            self.reveal_tab = false;
            if icon(ui, "\u{e710}", "New tab   Ctrl+T", true, false).clicked() {
                *command = Some(Command::Navigate(Nav::NewTab));
            }
            if icon(
                ui,
                "\u{e711}",
                "Close tab   Ctrl+W",
                self.tabs.len() > 1,
                false,
            )
            .clicked()
            {
                *command = Some(Command::Navigate(Nav::CloseTab));
            }
        });
    }

    fn navigation(
        &mut self,
        ui: &mut Ui,
        favorites: &[PathBuf],
        drives: &[PathBuf],
        command: &mut Option<Command>,
    ) {
        let tab = &self.tabs[self.tab];
        ui.horizontal(|ui| {
            for (glyph, tip, ready, nav) in [
                ("\u{e72b}", "Back   Alt+Left", tab.index != 0, Nav::Back),
                (
                    "\u{e72a}",
                    "Forward   Alt+Right",
                    tab.index + 1 < tab.history.len(),
                    Nav::Forward,
                ),
                (
                    "\u{e74a}",
                    "Parent   Alt+Up",
                    tab.path().parent().is_some(),
                    Nav::Up,
                ),
                ("\u{e72c}", "Refresh   Ctrl+R", true, Nav::Reload),
            ] {
                if icon(ui, glyph, tip, ready, false).clicked() {
                    *command = Some(Command::Navigate(nav));
                }
            }
            let saved = favorites.iter().any(|dir| browser::same(dir, self.path()));
            if icon(
                ui,
                if saved { "\u{e735}" } else { "\u{e734}" },
                "Toggle favorite",
                self.ready(),
                saved,
            )
            .clicked()
            {
                *command = Some(Command::Favorite);
            }
            if icon(ui, "\u{e8da}", "Choose folder", true, false).clicked() {
                *command = Some(Command::Pick);
            }
            ui.menu_button("Places", |ui| {
                ui.set_max_width(360.);
                ScrollArea::vertical().max_height(310.).show(ui, |ui| {
                    for (title, paths) in [("Favorites", favorites), ("Drives", drives)] {
                        if !paths.is_empty() {
                            ui.label(suite::section(title));
                            for path in paths {
                                let text = path.display().to_string();
                                if ui
                                    .add(Button::new(&text).truncate())
                                    .on_hover_text(&text)
                                    .clicked()
                                {
                                    *command = Some(Command::Navigate(Nav::Go(path.clone())));
                                    ui.close();
                                }
                            }
                        }
                    }
                });
            });
        });
        if let Some(value) = &mut self.address {
            let mut close = false;
            ui.horizontal(|ui| {
                let response = ui.add(
                    TextEdit::singleline(value)
                        .desired_width((ui.available_width() - 72.).max(64.)),
                );
                if self.focus_address {
                    response.request_focus();
                    self.focus_address = false;
                    if let Some(mut state) = TextEdit::load_state(ui.ctx(), response.id) {
                        state.cursor.set_char_range(Some(text::CCursorRange::two(
                            text::CCursor::new(0),
                            text::CCursor::new(value.chars().count()),
                        )));
                        state.store(ui.ctx(), response.id);
                    }
                }
                if (response.lost_focus() && ui.input(|i| i.key_pressed(Key::Enter)))
                    || icon(ui, "\u{e72a}", "Go to path", true, false).clicked()
                {
                    *command = Some(Command::Resolve(PathBuf::from(
                        value.trim().trim_matches('"'),
                    )));
                    close = true;
                }
                close |= icon(ui, "\u{e711}", "Show breadcrumbs", true, false).clicked()
                    || ui.input(|i| i.key_pressed(Key::Escape));
            });
            if close {
                self.address = None;
            }
        } else {
            ui.horizontal(|ui| {
                if icon(ui, "\u{e70f}", "Edit address   Ctrl+L", true, false).clicked() {
                    *command = Some(Command::Navigate(Nav::Address));
                }
                ScrollArea::horizontal()
                    .id_salt(("crumbs", self.revision))
                    .scroll_bar_visibility(scroll_area::ScrollBarVisibility::AlwaysHidden)
                    .stick_to_right(true)
                    .show(ui, |ui| {
                        ui.horizontal(|ui| {
                            let mut paths: Vec<_> = tab.path().ancestors().collect();
                            paths.reverse();
                            for path in paths {
                                if ui
                                    .button(browser::title(path))
                                    .on_hover_text(path.display().to_string())
                                    .clicked()
                                {
                                    *command = Some(Command::Navigate(Nav::Go(path.to_owned())));
                                }
                            }
                        });
                    });
            });
        }
    }

    fn controls(&mut self, ui: &mut Ui) {
        let tab = &mut self.tabs[self.tab];
        ui.horizontal(|ui| {
            let before = (tab.hidden, tab.sort, tab.descending);
            let field = ui.add(
                TextEdit::singleline(&mut tab.filter)
                    .hint_text("Filter   Ctrl+F")
                    .desired_width((ui.available_width() - 190.).max(40.)),
            );
            if self.focus_filter {
                field.request_focus();
                self.focus_filter = false;
            }
            let clear = icon(
                ui,
                "\u{e711}",
                "Clear filter",
                !tab.filter.is_empty(),
                false,
            )
            .clicked()
                || (field.lost_focus() && ui.input(|i| i.key_pressed(Key::Escape)));
            if clear {
                tab.filter.clear();
            }
            ComboBox::from_id_salt("sort")
                .width(75.)
                .selected_text(tab.sort.label())
                .show_ui(ui, |ui| {
                    for sort in [Sort::Name, Sort::Size, Sort::Modified, Sort::Type] {
                        ui.selectable_value(&mut tab.sort, sort, sort.label());
                    }
                });
            if icon(
                ui,
                if tab.descending {
                    "\u{e70d}"
                } else {
                    "\u{e70e}"
                },
                "Reverse sort",
                true,
                false,
            )
            .clicked()
            {
                tab.descending = !tab.descending;
            }
            if icon(
                ui,
                "\u{e7b3}",
                "Show hidden and system items   Ctrl+H",
                true,
                tab.hidden,
            )
            .clicked()
            {
                tab.hidden = !tab.hidden;
            }
            if field.changed() || clear || before != (tab.hidden, tab.sort, tab.descending) {
                self.view.arrange(tab);
                self.view.scroll = Some(0);
            }
        });
    }

    fn listing(&mut self, ui: &mut Ui, t: Palette, command: &mut Option<Command>) {
        let height = (ui.available_height() - 32.).max(75.);
        let mut scroll = ScrollArea::vertical()
            .id_salt(("entries", self.revision))
            .max_height(height)
            .auto_shrink([false, false]);
        if let Some(row) = self.view.scroll.take() {
            scroll = scroll.vertical_scroll_offset(
                (row as f32 * (LINE + ui.spacing().item_spacing.y) - height * 0.4).max(0.),
            );
        }
        if self.task.is_some() || self.error.is_some() || self.view.visible.is_empty() {
            scroll.show(ui, |ui| {
                ui.add_space(16.);
                if let Some(err) = &self.error {
                    ui.colored_label(t.danger, err);
                    if ui.button("Try again").clicked() {
                        *command = Some(Command::Navigate(Nav::Reload));
                    }
                } else if let Some(task) = &self.task {
                    ui.horizontal(|ui| {
                        ui.spinner();
                        ui.label("Reading folder…");
                        if ui.small_button("Cancel").clicked() {
                            task.cancel();
                        }
                    });
                } else {
                    ui.vertical_centered(|ui| {
                        ui.label(suite::small(
                            t,
                            if self.tabs[self.tab].filter.is_empty() {
                                "No visible items"
                            } else {
                                "No filter matches"
                            },
                        ));
                    });
                }
            });
        } else {
            scroll.show_rows(ui, LINE, self.view.visible.len(), |ui, range| {
                for row in range {
                    let index = self.view.visible[row];
                    let selected = self.view.selected.contains(&index);
                    let item = &self.view.listing.items[index];
                    let response = file_row(ui, t, item, selected);
                    if response.secondary_clicked() && !selected {
                        self.view.choose(row, false, false);
                    }
                    if response.double_clicked() {
                        self.view.choose(row, false, false);
                        *command = Some(Command::Enter);
                    } else if response.clicked() {
                        let mods = ui.input(|i| i.modifiers);
                        self.view.choose(row, mods.ctrl, mods.shift);
                    }
                    response.context_menu(|ui| {
                        ui.spacing_mut().button_padding = vec2(10., 6.);
                        for (label, action) in [
                            ("Browse / preview", Command::Enter),
                            ("Open in Windows", Command::Windows),
                            ("Copy to…   F5", Command::Transfer(false)),
                            ("Move to…   F6", Command::Transfer(true)),
                            ("Rename   F2", Command::Rename),
                            ("Copy paths", Command::CopyPaths),
                            ("Recycle…   Del", Command::Recycle),
                        ] {
                            if ui.button(label).clicked() {
                                *command = Some(action);
                                ui.close();
                            }
                        }
                    });
                }
            });
        }
        let view = &self.view;
        let mut status = format!(
            "{} of {}   ·   {} selected",
            view.visible.len(),
            view.listing.items.len(),
            view.selected.len()
        );
        if view.listing.limited {
            status.push_str("   ·   first 200,000 only");
        } else if view.listing.skipped > 0 {
            status.push_str(&format!("   ·   {} unreadable", view.listing.skipped));
        } else if !view.selected.is_empty() {
            let sum = view
                .selected
                .iter()
                .map(|&i| view.listing.items[i].bytes)
                .fold(0u64, u64::saturating_add);
            status.push_str(&format!("   ·   {}", suite::bytes(sum)));
        } else if let Some(free) = view.listing.free {
            status.push_str(&format!("   ·   {} free", suite::bytes(free)));
        }
        ui.add(Label::new(suite::small(t, &status)).truncate())
            .on_hover_text(status);
    }

    pub fn draw(
        &mut self,
        ui: &mut Ui,
        t: Palette,
        side: usize,
        active: bool,
        favorites: &[PathBuf],
        drives: &[PathBuf],
    ) -> (bool, Option<Command>) {
        let mut command = None;
        let frame = suite::card(t)
            .inner_margin(Margin::same(8))
            .stroke(Stroke::new(1_f32, if active { t.accent } else { t.line }));
        let response = frame
            .show(ui, |ui| {
                ui.set_min_width(ui.available_width());
                ui.spacing_mut().item_spacing = vec2(4., 5.);
                ui.spacing_mut().button_padding = vec2(6., 4.);
                ui.spacing_mut().interact_size = vec2(26., 27.);
                self.tab_bar(ui, t, side, active, &mut command);
                self.navigation(ui, favorites, drives, &mut command);
                self.controls(ui);
                ui.separator();
                ui.spacing_mut().item_spacing.y = 1.;
                self.listing(ui, t, &mut command);
            })
            .response;
        let focus = command.is_some()
            || (response.contains_pointer() && ui.input(|i| i.pointer.any_pressed()));
        (focus, command)
    }
}

fn file_row(ui: &mut Ui, t: Palette, item: &Entry, selected: bool) -> Response {
    let (rect, r) = ui.allocate_exact_size(vec2(ui.available_width(), LINE), Sense::click());
    r.widget_info(|| {
        WidgetInfo::selected(
            WidgetType::SelectableLabel,
            ui.is_enabled(),
            selected,
            &item.name,
        )
    });
    if selected || r.hovered() || r.has_focus() {
        ui.painter()
            .rect_filled(rect, 6, if selected { t.hover } else { t.surface });
    }
    let glyph = if item.blocked() {
        "\u{e71b}"
    } else if item.dir {
        "\u{e8b7}"
    } else {
        "\u{e8a5}"
    };
    let color = if item.dir { t.accent } else { t.sub };
    ui.painter().text(
        pos2(rect.left() + 14., rect.center().y),
        Align2::CENTER_CENTER,
        glyph,
        suite::symbol(15.),
        color,
    );
    let w = if rect.width() > 510. { 143. } else { 0. };
    let mut name = rect.shrink2(vec2(6., 0.));
    name.min.x += 23.;
    name.max.x -= 87. + w;
    let ink = if selected {
        t.accent
    } else if item.hidden() {
        t.sub
    } else {
        t.ink
    };
    suite::text(
        ui,
        name,
        &item.name,
        FontId::proportional(14.),
        ink,
        Align::Min,
    );
    let mut detail = name;
    detail.min.x = name.right() + 4.;
    detail.max.x = detail.min.x + 83.;
    suite::text(
        ui,
        detail,
        &item.detail(),
        FontId::proportional(13.),
        t.sub,
        Align::Max,
    );
    let date = browser::date(item.modified);
    if w > 0. {
        detail.min.x = detail.max.x + 6.;
        detail.max.x = rect.right() - 6.;
        suite::text(
            ui,
            detail,
            &date,
            FontId::proportional(13.),
            t.sub,
            Align::Max,
        );
    }
    r.on_hover_text(format!(
        "{}\n{}   ·   {}",
        item.path.display(),
        item.kind(),
        date
    ))
}
