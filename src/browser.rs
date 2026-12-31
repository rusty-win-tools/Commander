use crate::{guard, work::Progress};
use anyhow::{Context, Result, ensure};
use std::{
    collections::{BTreeSet, HashSet},
    fs::{self, Metadata},
    io::Read,
    os::windows::fs::MetadataExt,
    path::{Path, PathBuf},
    time::SystemTime,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, FILE_ATTRIBUTE_SYSTEM};

const DIRECTORY_LIMIT: usize = 200_000;
const MATCH_LIMIT: usize = 10_000;
const SEARCH_LIMIT: usize = 500_000;

pub fn title(path: &Path) -> String {
    path.file_name()
        .unwrap_or(path.as_os_str())
        .to_string_lossy()
        .into_owned()
}

pub fn same(a: &Path, b: &Path) -> bool {
    a == b || a.to_string_lossy().to_uppercase() == b.to_string_lossy().to_uppercase()
}

pub fn date(time: Option<SystemTime>) -> String {
    time.map(|t| {
        chrono::DateTime::<chrono::Local>::from(t)
            .format("%Y-%m-%d %H:%M")
            .to_string()
    })
    .unwrap_or_else(|| "Unknown".into())
}

#[derive(Clone, Debug)]
pub struct Entry {
    pub path: PathBuf,
    pub name: String,
    pub dir: bool,
    pub bytes: u64,
    pub modified: Option<SystemTime>,
    pub created: Option<SystemTime>,
    pub attrs: u32,
    pub extension: String,
    key: String,
}

impl Entry {
    pub fn read(path: &Path) -> Result<Self> {
        let meta = fs::symlink_metadata(path).with_context(|| path.display().to_string())?;
        Ok(Self::new(path.to_owned(), &meta))
    }

    pub fn new(path: PathBuf, meta: &Metadata) -> Self {
        let name = title(&path);
        let key = name.to_lowercase();
        let extension = path
            .extension()
            .unwrap_or_default()
            .to_string_lossy()
            .to_lowercase();
        Self {
            path,
            name,
            key,
            extension,
            dir: meta.is_dir(),
            bytes: if meta.is_dir() { 0 } else { meta.len() },
            modified: meta.modified().ok(),
            created: meta.created().ok(),
            attrs: meta.file_attributes(),
        }
    }

    pub fn hidden(&self) -> bool {
        self.attrs & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0
    }

    pub fn blocked(&self) -> bool {
        guard::blocked(self.attrs)
    }

    pub fn kind(&self) -> String {
        if self.blocked() {
            "Link or offline".into()
        } else if self.dir {
            "Folder".into()
        } else if self.extension.is_empty() {
            "File".into()
        } else {
            format!("{} file", self.extension.to_uppercase())
        }
    }

    pub fn detail(&self) -> String {
        if self.dir || self.blocked() {
            self.kind()
        } else {
            pulse_ui::bytes(self.bytes)
        }
    }

    pub fn check(&self) -> Result<()> {
        guard::validate(&self.path)?;
        let now = Self::read(&self.path)?;
        ensure!(
            !self.blocked() && !now.blocked(),
            "Link or offline entry: {}",
            self.path.display()
        );
        ensure!(
            self.dir == now.dir
                && self.created == now.created
                && self.modified == now.modified
                && self.bytes == now.bytes,
            "Item changed. Refresh before acting: {}",
            self.path.display()
        );
        Ok(())
    }
}

#[derive(Default)]
pub struct Listing {
    pub items: Vec<Entry>,
    pub skipped: usize,
    pub limited: bool,
    pub free: Option<u64>,
}

pub fn list(dir: &Path, progress: &Progress) -> Result<Listing> {
    let _pins = guard::tree(dir)?;
    let mut listing = Listing::default();
    for child in fs::read_dir(dir).with_context(|| format!("Cannot read {}", dir.display()))? {
        progress.check()?;
        if listing.items.len() == DIRECTORY_LIMIT {
            listing.limited = true;
            break;
        }
        match child.and_then(|entry| Ok(Entry::new(entry.path(), &entry.metadata()?))) {
            Ok(entry) => listing.items.push(entry),
            Err(_) => listing.skipped += 1,
        }
    }
    listing.free = guard::available(dir);
    Ok(listing)
}

#[derive(Debug)]
pub struct Location {
    pub folder: PathBuf,
    pub highlight: Vec<PathBuf>,
}

impl Location {
    pub fn folder(folder: PathBuf) -> Self {
        Self {
            folder,
            highlight: vec![],
        }
    }
}

// Hub, Worksets and drops only produce locations. Files become highlights, never shell commands.
pub fn locations(paths: Vec<PathBuf>, progress: &Progress) -> Result<Vec<Location>> {
    ensure!(
        (1..=64).contains(&paths.len()),
        "Choose 1–64 files or folders"
    );
    let mut groups: Vec<Location> = vec![];
    for path in paths {
        progress.at("Checking", &path)?;
        guard::validate(&path)?;
        let _pins = guard::tree(path.parent().unwrap_or(&path))?;
        let meta = fs::symlink_metadata(&path).with_context(|| path.display().to_string())?;
        guard::ordinary(&meta).with_context(|| path.display().to_string())?;
        let folder = if meta.is_dir() {
            &path
        } else {
            path.parent().context("Missing parent")?
        };
        let index = if let Some(i) = groups.iter().position(|g| same(&g.folder, folder)) {
            i
        } else {
            groups.push(Location::folder(folder.to_owned()));
            groups.len() - 1
        };
        if !meta.is_dir() {
            groups[index].highlight.push(path);
        }
    }
    Ok(groups)
}

#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Sort {
    Name,
    Size,
    Modified,
    Type,
}

impl Sort {
    pub fn label(self) -> &'static str {
        match self {
            Self::Name => "Name",
            Self::Size => "Size",
            Self::Modified => "Date",
            Self::Type => "Type",
        }
    }
}

pub struct Tab {
    pub history: Vec<PathBuf>,
    pub index: usize,
    pub hidden: bool,
    pub filter: String,
    pub sort: Sort,
    pub descending: bool,
    pub highlight: Vec<PathBuf>,
}

impl Tab {
    pub fn new(location: Location) -> Self {
        Self {
            history: vec![location.folder],
            index: 0,
            hidden: false,
            filter: String::new(),
            sort: Sort::Name,
            descending: false,
            highlight: location.highlight,
        }
    }

    pub fn path(&self) -> &Path {
        &self.history[self.index]
    }

    pub fn go(&mut self, location: Location) {
        if !same(self.path(), &location.folder) {
            self.history.truncate(self.index + 1);
            self.history.push(location.folder);
            if self.history.len() > 64 {
                self.history.remove(0);
            }
            self.index = self.history.len() - 1;
        }
        self.filter.clear();
        self.highlight = location.highlight;
    }

    pub fn jump(&mut self, index: usize) {
        if index < self.history.len() {
            self.filter.clear();
            self.highlight.clear();
            self.index = index;
        }
    }
}

#[derive(Default)]
pub struct View {
    pub listing: Listing,
    pub visible: Vec<usize>,
    pub selected: BTreeSet<usize>,
    pub cursor: Option<usize>,
    pub scroll: Option<usize>,
    anchor: Option<usize>,
}

impl View {
    pub fn load(listing: Listing, tab: &mut Tab) -> Self {
        let mut view = Self {
            listing,
            ..Self::default()
        };
        let names = tab
            .highlight
            .drain(..)
            .map(|p| title(&p).to_uppercase())
            .collect::<HashSet<_>>();
        if !names.is_empty() {
            tab.hidden |= view
                .listing
                .items
                .iter()
                .any(|item| item.hidden() && names.contains(&item.name.to_uppercase()));
        }
        view.arrange(tab);
        if !names.is_empty() {
            for (row, &index) in view.visible.iter().enumerate() {
                if names.contains(&view.listing.items[index].name.to_uppercase()) {
                    view.selected.insert(index);
                    view.cursor.get_or_insert(index);
                    view.scroll.get_or_insert(row);
                }
            }
            view.anchor = view.cursor;
        }
        view
    }

    pub fn arrange(&mut self, tab: &Tab) {
        let query = tab.filter.to_lowercase();
        let items = &self.listing.items;
        let show = |item: &Entry| (tab.hidden || !item.hidden()) && item.key.contains(&query);
        self.visible = items
            .iter()
            .enumerate()
            .filter_map(|(i, item)| show(item).then_some(i))
            .collect();
        self.visible.sort_unstable_by(|&a, &b| {
            let (a, b) = (&items[a], &items[b]);
            b.dir.cmp(&a.dir).then_with(|| {
                let cmp = match tab.sort {
                    Sort::Name => a.key.cmp(&b.key),
                    Sort::Size => a.bytes.cmp(&b.bytes),
                    Sort::Modified => a.modified.cmp(&b.modified),
                    Sort::Type => a.extension.cmp(&b.extension),
                }
                .then_with(|| a.key.cmp(&b.key))
                .then_with(|| a.name.cmp(&b.name));
                if tab.descending { cmp.reverse() } else { cmp }
            })
        });
        self.selected.retain(|&index| show(&items[index]));
        self.cursor = self.cursor.filter(|&i| show(&items[i]));
        self.anchor = self.anchor.filter(|&i| show(&items[i]));
    }

    pub fn choose(&mut self, row: usize, ctrl: bool, shift: bool) {
        let Some(&index) = self.visible.get(row) else {
            return;
        };
        self.cursor = Some(index);
        if !ctrl {
            self.selected.clear();
        }
        if shift
            && let Some(start) = self
                .anchor
                .and_then(|i| self.visible.iter().position(|&j| j == i))
        {
            self.selected
                .extend(&self.visible[start.min(row)..=start.max(row)]);
        } else {
            self.anchor = Some(index);
            if !self.selected.insert(index) {
                self.selected.remove(&index);
            }
        }
    }

    pub fn walk(&mut self, down: bool, shift: bool) {
        if self.visible.is_empty() {
            return;
        }
        let end = self.visible.len() - 1;
        let current = self
            .cursor
            .and_then(|i| self.visible.iter().position(|&j| j == i));
        let row = match current {
            Some(i) if down => (i + 1).min(end),
            Some(i) => i.saturating_sub(1),
            None if down => 0,
            None => end,
        };
        self.choose(row, false, shift);
        self.scroll = Some(row);
    }

    pub fn all(&mut self) {
        self.selected = self.visible.iter().copied().collect();
        self.cursor = self.visible.first().copied();
        self.anchor = self.cursor;
    }

    pub fn selected(&self) -> Vec<Entry> {
        self.selected
            .iter()
            .map(|&i| self.listing.items[i].clone())
            .collect()
    }

    pub fn current(&self) -> Option<&Entry> {
        self.cursor
            .filter(|i| self.selected.contains(i))
            .or_else(|| self.selected.first().copied())
            .map(|index| &self.listing.items[index])
    }
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
pub enum Kind {
    #[default]
    All,
    Files,
    Folders,
}

#[derive(Clone, Default, PartialEq, Eq)]
pub struct Query {
    pub root: String,
    pub term: String,
    pub kind: Kind,
    pub hidden: bool,
    pub recursive: bool,
}

pub fn search(query: Query, progress: &Progress) -> Result<Listing> {
    let term = query.term.trim().to_lowercase();
    ensure!(!term.is_empty(), "Enter part of a name");
    let root = PathBuf::from(&query.root);
    let _pins = guard::tree(&root)?;
    let mut out = Listing::default();
    let mut pending = vec![(root.clone(), 0usize)];
    let mut count = 0;
    'tree: while let Some((dir, depth)) = pending.pop() {
        progress.at("Searching", &dir)?;
        let Ok(_chain) = guard::tree(&dir) else {
            out.skipped += 1;
            continue;
        };
        let children = match fs::read_dir(&dir) {
            Ok(children) => children,
            Err(e) if dir == root => return Err(e.into()),
            Err(_) => {
                out.skipped += 1;
                continue;
            }
        };
        for child in children {
            progress.check()?;
            count += 1;
            progress.stats.lock().unwrap().scanned = count;
            if count > SEARCH_LIMIT || out.items.len() == MATCH_LIMIT {
                out.limited = true;
                break 'tree;
            }
            let Ok(entry) = child.and_then(|e| Ok(Entry::new(e.path(), &e.metadata()?))) else {
                out.skipped += 1;
                continue;
            };
            if entry.hidden() && !query.hidden {
                continue;
            }
            if entry.blocked() {
                out.skipped += 1;
                continue;
            }
            if entry.dir && query.recursive {
                if depth < 95 {
                    pending.push((entry.path.clone(), depth + 1));
                } else {
                    out.skipped += 1;
                }
            }
            if entry.key.contains(&term)
                && (query.kind == Kind::All || entry.dir == (query.kind == Kind::Folders))
            {
                out.items.push(entry);
            }
        }
    }
    out.items
        .sort_unstable_by(|a, b| a.key.cmp(&b.key).then_with(|| a.path.cmp(&b.path)));
    Ok(out)
}

pub fn load_favorites(path: &Path) -> Result<Vec<PathBuf>> {
    if !guard::exists(path)? {
        return Ok(vec![]);
    }
    let mut data = vec![];
    guard::open(path, false, false)?
        .take(1024 * 1024 + 1)
        .read_to_end(&mut data)?;
    ensure!(data.len() <= 1024 * 1024, "Favorites file is too large");
    let paths: Vec<PathBuf> = serde_json::from_slice(&data)?;
    ensure!(paths.len() <= 128, "Too many saved favorites");
    for dir in &paths {
        guard::validate(dir)?;
    }
    Ok(paths)
}

pub fn toggle_favorite(file: &Path, items: &mut Vec<PathBuf>, dir: &Path) -> Result<()> {
    guard::validate(dir)?;
    let mut next = items.clone();
    if let Some(index) = next.iter().position(|p| same(p, dir)) {
        next.remove(index);
    } else {
        ensure!(next.len() < 128, "Remove a favorite first (limit 128)");
        next.push(dir.to_owned());
    }
    let data = serde_json::to_vec(&next)?;
    ensure!(data.len() <= 1024 * 1024, "Favorites exceed 1 MiB");
    ensure!(
        &load_favorites(file)? == items,
        "Favorites changed outside the app. Reopen to reload"
    );
    pulse_ui::save(file, data)?;
    *items = next;
    Ok(())
}
