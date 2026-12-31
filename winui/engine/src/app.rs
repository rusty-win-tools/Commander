use anyhow::{Context, Result, bail, ensure};
use rusty_commander_engine::{
    browser::{self, Entry, Kind, Listing, Query, Sort, Tab, View},
    files::Operation,
    guard, support,
    work::Progress,
};
use serde_json::{Value, json};
use std::{
    collections::HashSet,
    path::{Component, Path, PathBuf, Prefix},
    sync::atomic::Ordering,
    thread::{self, JoinHandle},
};

#[path = "sample.rs"]
mod sample;

const PAGE: usize = 150;

struct Pane {
    revision: u64,
    tab: Tab,
    view: View,
    page: usize,
}

struct Clipboard {
    entries: Vec<Entry>,
    moving: bool,
}

enum Outcome {
    Search(Listing),
    Changed(Vec<PathBuf>),
}

struct Job {
    worker: JoinHandle<Result<Outcome>>,
    progress: Progress,
    clear_clip: bool,
}

#[derive(Default)]
pub struct Engine {
    panes: [Option<Pane>; 2],
    revision: u64,
    clip: Option<Clipboard>,
    job: Option<Job>,
    matches: Option<Listing>,
}

fn text<'a>(r: &'a Value, key: &str) -> Result<&'a str> {
    r[key].as_str().with_context(|| format!("Missing {key}"))
}

fn side(r: &Value) -> Result<usize> {
    Ok(r["side"]
        .as_u64()
        .filter(|n| *n < 2)
        .context("Choose a pane")? as usize)
}

fn row(entry: &Entry) -> Value {
    json!({
        "path":entry.path.to_string_lossy(), "name":entry.name, "dir":entry.dir,
        "blocked":entry.blocked() || entry.path.to_str().is_none(), "detail":entry.detail(),
        "kind":entry.kind(), "modified":browser::date(entry.modified), "bytes":entry.bytes,
    })
}

fn page_index(r: &Value, count: usize) -> usize {
    (r["page"].as_u64().unwrap_or(0) as usize).min(count.saturating_sub(1) / PAGE)
}

fn local_drive(path: &Path) -> Result<()> {
    use windows_sys::Win32::{
        Storage::FileSystem::GetDriveTypeW,
        System::WindowsProgramming::{DRIVE_CDROM, DRIVE_FIXED, DRIVE_RAMDISK, DRIVE_REMOVABLE},
    };
    guard::validate(path)?;
    let Some(Component::Prefix(prefix)) = path.components().next() else {
        bail!("Choose a local drive")
    };
    let Prefix::Disk(letter) = prefix.kind() else {
        bail!("Network and device paths cannot be handed off")
    };
    let root = [letter as u16, 58, 92, 0];
    ensure!(
        matches!(
            unsafe { GetDriveTypeW(root.as_ptr()) },
            DRIVE_FIXED | DRIVE_REMOVABLE | DRIVE_RAMDISK | DRIVE_CDROM
        ),
        "Choose an available local drive"
    );
    Ok(())
}

impl Pane {
    fn page_items(&self) -> &[usize] {
        let ids = &self.view.visible;
        &ids[self.page * PAGE..ids.len().min((self.page + 1) * PAGE)]
    }

    fn position(&self, id: &Value) -> Result<usize> {
        let id = id.as_u64().context("Choose a file or folder")?;
        self.view
            .visible
            .iter()
            .position(|&index| index as u64 == id)
            .context("The selected item is no longer visible")
    }

    // The native list owns only its current page. Never let a stale page replace
    // marks from another page or silently add entries hidden by the last filter.
    fn remember(&mut self, r: &Value) -> Result<()> {
        if r["pageSelection"].is_null() {
            return Ok(());
        }
        let ids: Vec<usize> = serde_json::from_value(r["pageSelection"].clone())?;
        ensure!(
            r["fromPage"].as_u64() == Some(self.page as u64)
                && ids.len() <= PAGE
                && ids.iter().all(|i| self.page_items().contains(i)),
            "This page changed. Select the items again."
        );
        if let Some(down) = r["walk"]["down"].as_bool() {
            let cursor = self.position(&r["walk"]["cursor"])?;
            ensure!(cursor / PAGE == self.page, "The focused item changed");
            let extend = !r["walk"]["anchor"].is_null();
            let start = if extend {
                self.position(&r["walk"]["anchor"])?
            } else {
                cursor
            };
            self.view.choose(start, false, false);
            self.view.cursor = Some(self.view.visible[cursor]);
            self.view.walk(down, extend);
            return Ok(());
        }
        if r["range"].is_array() {
            let start = self.position(&r["range"][0])?;
            let end = self.position(&r["range"][1])?;
            ensure!(end / PAGE == self.page, "The range endpoint changed");
            if r["appendRange"] == true {
                self.view.selected.extend(ids);
                self.view
                    .selected
                    .extend(&self.view.visible[start.min(end)..=start.max(end)]);
                self.view.cursor = Some(self.view.visible[end]);
            } else {
                self.view.choose(start, false, false);
                self.view.choose(end, false, true);
            }
            return Ok(());
        }
        if r["replaceSelection"] == true {
            self.view.selected.clear();
        } else {
            for i in self.page_items().to_vec() {
                self.view.selected.remove(&i);
            }
        }
        self.view.selected.extend(ids);
        Ok(())
    }

    fn selection(&mut self, r: &Value) -> Result<Value> {
        self.remember(r)?;
        let entries = self.view.visible.iter().filter(|i| self.view.selected.contains(i)).map(|&i| {
            let entry = &self.view.listing.items[i];
            json!({"index":i,"name":entry.name,"path":entry.path.to_string_lossy(),"bytes":entry.bytes,
                "dir":entry.dir,"blocked":entry.blocked() || entry.path.to_str().is_none()})
        }).collect();
        Ok(Value::Array(entries))
    }

    fn arrange(&mut self, r: &Value, highlight: bool) -> Value {
        let sort = match r["sort"].as_str() {
            Some("Size") => Sort::Size,
            Some("Date") => Sort::Modified,
            Some("Type") => Sort::Type,
            _ => Sort::Name,
        };
        let descending = r["descending"] == true;
        let filter = r["filter"].as_str().unwrap_or_default();
        let hidden = r["hidden"] == true || (highlight && self.tab.hidden);
        if self.tab.sort != sort
            || self.tab.descending != descending
            || self.tab.filter != filter
            || self.tab.hidden != hidden
        {
            self.tab.sort = sort;
            self.tab.descending = descending;
            self.tab.filter = filter.to_owned();
            self.tab.hidden = hidden;
            self.view.arrange(&self.tab);
        }
        match r["marks"].as_str() {
            Some("all") => self.view.all(),
            Some("clear") => self.view.selected.clear(),
            _ => {}
        }
        let count = self.view.visible.len();
        self.page = page_index(r, count);
        if (highlight || r["walk"].is_object())
            && let Some(i) = self.view.current().and_then(|current| {
                self.view
                    .visible
                    .iter()
                    .position(|&idx| self.view.listing.items[idx].path == current.path)
            })
        {
            self.page = i / PAGE;
        }
        let listing = &self.view.listing;
        let focus = self.view.cursor.filter(|i| self.view.selected.contains(i));
        let anchor = if highlight
            || r["marks"] == "all"
            || r["walk"].is_object() && r["walk"]["anchor"].is_null()
        {
            focus
        } else {
            r["anchor"]
                .as_u64()
                .map(|i| i as usize)
                .filter(|i| self.view.selected.contains(i))
        };
        let here: HashSet<_> = self.page_items().iter().copied().collect();
        let mut other = 0;
        let mut folders = 0;
        let mut bytes = 0u128;
        for &i in &self.view.selected {
            if !here.contains(&i) {
                other += 1;
                folders += usize::from(listing.items[i].dir);
                bytes += u128::from(listing.items[i].bytes);
            }
        }
        let rows: Vec<_> = self
            .page_items()
            .iter()
            .map(|&i| {
                let mut data = row(&listing.items[i]);
                data["index"] = json!(i);
                data["selected"] = json!(self.view.selected.contains(&i));
                data
            })
            .collect();
        json!({
            "revision":self.revision, "path":self.tab.path(), "parent":self.tab.path().parent(),
            "hidden":self.tab.hidden, "rows":rows, "count":count, "page":self.page, "anchor":anchor, "focus":focus,
            "otherCount":other,"otherFolders":folders,"otherBytes":bytes.to_string(),
            "pages":count.div_ceil(PAGE).max(1), "skipped":listing.skipped, "limited":listing.limited,
            "free":listing.free.map(support::bytes),
        })
    }

    fn selected(&self, r: &Value) -> Result<Vec<Entry>> {
        let paths = r["paths"].as_array().context("Select at least one item")?;
        let requested: HashSet<_> = paths.iter().filter_map(Value::as_str).collect();
        ensure!(
            !paths.is_empty()
                && requested.len() == paths.len()
                && paths.len() <= self.view.visible.len(),
            "Choose distinct items from the current filtered listing."
        );
        let entries: Vec<_> = self
            .view
            .visible
            .iter()
            .map(|&idx| &self.view.listing.items[idx])
            .filter(|entry| {
                entry
                    .path
                    .to_str()
                    .is_some_and(|path| requested.contains(path))
            })
            .cloned()
            .collect();
        ensure!(
            paths.len() == entries.len(),
            "Selection changed. Refresh this pane."
        );
        ensure!(
            !entries.iter().any(Entry::blocked),
            "Links and offline items are not supported."
        );
        Ok(entries)
    }
}

fn one(mut entries: Vec<Entry>) -> Result<Entry> {
    ensure!(entries.len() == 1, "Select exactly one item");
    Ok(entries.remove(0))
}

impl Engine {
    fn pane(&mut self, r: &Value) -> Result<&mut Pane> {
        let pane = self.panes[side(r)?]
            .as_mut()
            .context("Open a folder first")?;
        ensure!(
            r["revision"].as_u64() == Some(pane.revision),
            "Folder changed. Refresh this pane."
        );
        Ok(pane)
    }

    fn browse(&mut self, r: &Value) -> Result<Value> {
        let side = side(r)?;
        let progress = Progress::default();
        let path = PathBuf::from(text(r, "path")?);
        let location = if r["highlights"].is_array() {
            let paths: Vec<PathBuf> = serde_json::from_value(r["highlights"].clone())?;
            ensure!(
                (1..=64).contains(&paths.len())
                    && paths
                        .iter()
                        .all(|p| p.parent().is_some_and(|dir| browser::same(dir, &path))),
                "Choose entries from the displayed folder."
            );
            for item in &paths {
                guard::validate(item)?;
            }
            browser::Location {
                folder: path,
                highlight: paths,
            }
        } else {
            browser::locations(vec![path], &progress)?.remove(0)
        };
        let highlight = !location.highlight.is_empty();
        let mut tab = Tab::new(location);
        let listing = browser::list(tab.path(), &progress)?;
        if highlight {
            let mut missing: HashSet<_> = tab
                .highlight
                .iter()
                .map(|item| browser::title(item).to_uppercase())
                .collect();
            for entry in listing.items.iter().filter(|item| !item.blocked()) {
                missing.remove(&entry.name.to_uppercase());
                if missing.is_empty() {
                    break;
                }
            }
            ensure!(
                missing.is_empty(),
                "A selected item is unavailable or outside the listing limit. Refresh this folder."
            );
        }
        let view = View::load(listing, &mut tab);
        self.revision += 1;
        let mut pane = Pane {
            revision: self.revision,
            tab,
            view,
            page: 0,
        };
        let data = pane.arrange(r, highlight);
        self.panes[side] = Some(pane);
        Ok(data)
    }

    fn start(&mut self, r: &Value) -> Result<Value> {
        ensure!(
            self.job.is_none(),
            "Wait for the current operation to finish"
        );
        let action = text(r, "action")?;
        let progress = Progress::default();
        let worker_progress = progress.clone();
        let mut clear_clip = false;
        let worker = if action == "Search" {
            let query = Query {
                root: text(r, "root")?.to_owned(),
                term: text(r, "term")?.to_owned(),
                kind: match r["kind"].as_str() {
                    Some("Files") => Kind::Files,
                    Some("Folders") => Kind::Folders,
                    _ => Kind::All,
                },
                hidden: r["hidden"] == true,
                recursive: r["recursive"] == true,
            };
            self.matches = None;
            thread::spawn(move || browser::search(query, &worker_progress).map(Outcome::Search))
        } else {
            ensure!(r["confirmed"] == true, "Review and confirm this operation");
            let operation = match action {
                "Paste" => {
                    self.pane(r)?;
                    let clip = self
                        .clip
                        .as_ref()
                        .context("Copy or cut a selection first")?;
                    let paths: HashSet<PathBuf> = serde_json::from_value(r["paths"].clone())?;
                    ensure!(
                        r["moving"].as_bool() == Some(clip.moving)
                            && paths.len() == clip.entries.len()
                            && clip.entries.iter().all(|entry| paths.contains(&entry.path)),
                        "The pending selection changed. Review it again before pasting."
                    );
                    clear_clip = clip.moving;
                    Operation::Transfer {
                        entries: clip.entries.clone(),
                        destination: text(r, "destination")?.into(),
                        moving: clip.moving,
                        keep_both: r["keepBoth"] == true,
                    }
                }
                "New folder" => Operation::Folder(
                    self.pane(r)?.tab.path().to_owned(),
                    text(r, "name")?.to_owned(),
                ),
                _ => {
                    let entries = self.pane(r)?.selected(r)?;
                    match action {
                        "Rename" => Operation::Rename(one(entries)?, text(r, "name")?.to_owned()),
                        "Recycle" => Operation::Recycle(entries, r["reviewed"] == true),
                        "Open in Windows" => Operation::Open(one(entries)?),
                        "Copy" | "Move" => Operation::Transfer {
                            entries,
                            destination: text(r, "destination")?.into(),
                            moving: action == "Move",
                            keep_both: r["keepBoth"] == true,
                        },
                        _ => bail!("Unknown operation"),
                    }
                }
            };
            thread::spawn(move || operation.run(&worker_progress).map(Outcome::Changed))
        };
        self.job = Some(Job {
            worker,
            progress,
            clear_clip,
        });
        Ok(json!({}))
    }

    fn results(&self, r: &Value) -> Result<Value> {
        let list = self.matches.as_ref().context("Run a search first")?;
        let count = list.items.len();
        let page = page_index(r, count);
        let rows: Vec<_> = list
            .items
            .iter()
            .skip(page * PAGE)
            .take(PAGE)
            .map(row)
            .collect();
        Ok(
            json!({"finished":true, "rows":rows, "page":page, "pages":count.div_ceil(PAGE).max(1),
            "count":count, "skipped":list.skipped, "limited":list.limited}),
        )
    }

    fn poll(&mut self) -> Result<Value> {
        let job = self.job.as_ref().context("No operation is running")?;
        if !job.worker.is_finished() {
            let stats = job
                .progress
                .stats
                .lock()
                .map_err(|_| anyhow::anyhow!("Operation stopped"))?;
            return Ok(json!({"finished":false, "stats":*stats}));
        }
        let job = self.job.take().context("No operation is running")?;
        match job
            .worker
            .join()
            .map_err(|_| anyhow::anyhow!("Operation stopped unexpectedly"))??
        {
            Outcome::Search(list) => {
                self.matches = Some(list);
                self.results(&Value::Null)
            }
            Outcome::Changed(paths) => {
                if job.clear_clip {
                    self.clip = None;
                }
                Ok(json!({"finished":true, "targets":paths}))
            }
        }
    }

    pub fn handle(&mut self, r: &Value) -> Result<Value> {
        match text(r, "op")? {
            "locations" => {
                let paths: Vec<PathBuf> = serde_json::from_value(r["paths"].clone())?;
                if r["localOnly"] == true {
                    for path in &paths {
                        ensure!(
                            path.as_os_str().len() <= 4096,
                            "Handoff paths must fit 4,096 UTF-8 bytes."
                        );
                        local_drive(path)?;
                    }
                }
                let locations = browser::locations(paths, &Progress::default())?;
                Ok(Value::Array(
                    locations
                        .into_iter()
                        .map(|group| json!({"folder":group.folder,"highlights":group.highlight}))
                        .collect(),
                ))
            }
            "browse" => self.browse(r),
            "arrange" => {
                let pane = self.pane(r)?;
                pane.remember(r)?;
                Ok(pane.arrange(r, false))
            }
            "selection" => self.pane(r)?.selection(r),
            "shellItems" => {
                let entries = self.pane(r)?.selected(r)?;
                let parent = entries[0].path.parent().context("Missing parent folder")?;
                local_drive(parent)?;
                let _pins = guard::tree(parent)?;
                for entry in &entries {
                    entry.check()?;
                }
                Ok(json!(true))
            }
            "preview" => sample::read(&one(self.pane(r)?.selected(r)?)?),
            "places" => {
                let file = crate::data_dir()?.join("favorites.json");
                let _pins = guard::tree(file.parent().context("No favorites folder")?)?;
                let mut favorites = browser::load_favorites(&file)?;
                if let Some(path) = r["toggle"].as_str() {
                    browser::toggle_favorite(&file, &mut favorites, Path::new(path))?;
                }
                Ok(json!({"favorites":favorites,"drives":guard::drives()}))
            }
            "stash" => {
                ensure!(
                    self.job.is_none(),
                    "Wait for the current operation to finish"
                );
                self.clip = Some(Clipboard {
                    entries: self.pane(r)?.selected(r)?,
                    moving: r["moving"] == true,
                });
                Ok(json!({}))
            }
            "clear" => {
                self.clip = None;
                Ok(json!({}))
            }
            "start" => self.start(r),
            "poll" => self.poll(),
            "cancel" => {
                if let Some(job) = self.job.as_ref() {
                    job.progress.stopped.store(true, Ordering::Relaxed);
                }
                Ok(json!({}))
            }
            "results" => self.results(r),
            _ => bail!("Unknown Commander command"),
        }
    }
}

impl Drop for Engine {
    fn drop(&mut self) {
        if let Some(job) = self.job.take() {
            job.progress.stopped.store(true, Ordering::Relaxed);
            let _ = job.worker.join();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn wait(engine: &mut Engine) -> Result<Value> {
        while !engine.job.as_ref().unwrap().worker.is_finished() {
            thread::yield_now();
        }
        engine.poll()
    }

    #[test]
    fn independent_panes_and_transfer_preflight() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let (left, right) = (dir.path().join("source"), dir.path().join("destination"));
        fs::create_dir(&left)?;
        fs::create_dir(&right)?;
        let file = left.join("item.txt");
        fs::write(&file, b"fresh")?;
        fs::write(right.join("item.txt"), b"older")?;
        let mut e = Engine::default();
        let a = e.handle(&json!({"op":"browse","side":0,"path":file}))?;
        assert_eq!(a["rows"][0]["selected"], true);
        let b = e.handle(&json!({"op":"browse","side":1,"path":right}))?;
        assert_ne!(a["path"], b["path"]);
        let mut transfer = json!({"op":"start","action":"Copy","side":0,"revision":a["revision"],
            "paths":[file],"destination":right,"confirmed":true});
        e.handle(&transfer)?;
        assert!(wait(&mut e).is_err());
        transfer["keepBoth"] = json!(true);
        e.handle(&transfer)?;
        wait(&mut e)?;
        assert_eq!(fs::read(right.join("item (2).txt"))?, b"fresh");
        assert_eq!(fs::read(right.join("item.txt"))?, b"older");
        assert!(file.is_file());
        Ok(())
    }

    #[test]
    fn marks_follow_entries_across_pages_and_sort_but_not_past_a_filter() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let source = dir.path().join("from");
        let target = dir.path().join("to");
        fs::create_dir(&source)?;
        fs::create_dir(&target)?;
        for i in 0..PAGE + 3 {
            fs::write(source.join(format!("sample-{i:03}.txt")), b"test")?;
        }
        let mut engine = Engine::default();
        let first = engine.handle(&json!({"op":"browse","side":0,"path":source}))?;
        let revision = first["revision"].clone();
        let start = &first["rows"][0];
        let last = engine.handle(&json!({"op":"arrange","side":0,"revision":revision,
            "fromPage":0,"pageSelection":[start["index"]],"page":1}))?;
        assert_eq!(last["otherCount"], 1);
        assert_eq!(last["otherBytes"], "4");
        let end = &last["rows"][2];
        let marked = engine.handle(&json!({"op":"selection","side":0,"revision":revision,
            "fromPage":1,"pageSelection":[end["index"]]}))?;
        let paths: Vec<_> = marked
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["path"].clone())
            .collect();
        assert_eq!(paths, vec![start["path"].clone(), end["path"].clone()]);
        let reversed = engine
            .handle(&json!({"op":"arrange","side":0,"revision":revision,"descending":true}))?;
        assert_eq!(reversed["rows"][0]["selected"], true);
        assert_eq!(reversed["otherCount"], 1);
        engine.handle(
            &json!({"op":"start","side":0,"revision":revision,"paths":paths,
            "action":"Copy","destination":target,"confirmed":true}),
        )?;
        wait(&mut engine)?;
        assert!(target.join("sample-000.txt").is_file());
        assert!(target.join(format!("sample-{:03}.txt", PAGE + 2)).is_file());
        let filtered =
            engine.handle(&json!({"op":"arrange","side":0,"revision":revision,"filter":"000"}))?;
        assert_eq!(filtered["otherCount"], 0);
        assert!(
            engine
                .handle(&json!({"op":"shellItems","side":0,"revision":revision,"paths":paths}))
                .is_err()
        );
        let cleared = engine.handle(&json!({"op":"arrange","side":0,"revision":revision}))?;
        assert_eq!(cleared["rows"][0]["selected"], true);
        assert_eq!(cleared["otherCount"], 0);
        assert!(
            engine
                .handle(&json!({"op":"selection","side":0,"revision":revision,
            "fromPage":0,"pageSelection":[end["index"]]}))
                .is_err()
        );
        let range = engine.handle(&json!({"op":"arrange","side":0,"revision":revision,
            "fromPage":0,"pageSelection":[],"range":[last["rows"][0]["index"],start["index"]]}))?;
        assert_eq!(range["otherCount"], 1);
        let boundary = &first["rows"][PAGE - 1]["index"];
        let across = engine.handle(&json!({"op":"arrange","side":0,"revision":revision,
            "fromPage":0,"pageSelection":[boundary],"anchor":boundary,
            "walk":{"cursor":boundary,"anchor":boundary,"down":true}}))?;
        assert_eq!(across["page"], 1);
        assert_eq!(across["otherCount"], 1);
        assert_eq!(across["rows"][0]["selected"], true);
        assert_eq!(across["focus"], last["rows"][0]["index"]);
        let back = engine.handle(&json!({"op":"arrange","side":0,"revision":revision,
            "fromPage":1,"pageSelection":[across["focus"]],"anchor":boundary,
            "walk":{"cursor":across["focus"],"anchor":boundary,"down":false}}))?;
        assert_eq!(back["page"], 0);
        assert_eq!(back["otherCount"], 0);
        assert_eq!(back["focus"], *boundary);
        let replaced = engine.handle(&json!({"op":"arrange","side":0,"revision":revision,
            "fromPage":0,"pageSelection":[boundary],"walk":{"cursor":boundary,"down":true}}))?;
        assert_eq!(replaced["otherCount"], 0);
        assert_eq!(replaced["anchor"], across["focus"]);
        let all =
            engine.handle(&json!({"op":"arrange","side":0,"revision":revision,"marks":"all"}))?;
        assert_eq!(all["otherCount"], 3);
        let none =
            engine.handle(&json!({"op":"arrange","side":0,"revision":revision,"marks":"clear"}))?;
        assert_eq!(none["otherCount"], 0);
        assert_eq!(none["rows"][0]["selected"], false);
        Ok(())
    }

    #[test]
    fn shell_handoff_is_local_and_rechecks_the_selected_entries() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let path = dir.path().join("file.txt");
        fs::write(&path, b"old")?;
        let mut engine = Engine::default();
        assert!(
            engine
                .handle(
                    &json!({"op":"locations","localOnly":true,"paths":[path,r"\\example\share"]})
                )
                .is_err()
        );
        let pane = engine.handle(&json!({"op":"browse","side":0,"path":path}))?;
        let request =
            json!({"op":"shellItems","side":0,"revision":pane["revision"],"paths":[path]});
        engine.handle(&request)?;
        fs::write(&path, b"new contents")?;
        assert!(engine.handle(&request).is_err());
        Ok(())
    }

    #[test]
    fn grouped_drops_only_select_files_within_their_own_folder() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let nested = dir.path().join("more");
        fs::create_dir(&nested)?;
        let first = dir.path().join("first.txt");
        let second = dir.path().join("second.txt");
        let third = nested.join("third.txt");
        for path in [&first, &second, &third] {
            fs::write(path, b"unchanged")?;
        }
        let mut engine = Engine::default();
        let groups =
            engine.handle(&json!({"op":"locations","paths":[first,third,second,nested]}))?;
        assert_eq!(groups.as_array().unwrap().len(), 2);
        let mut request = json!({"op":"browse","side":0,"path":groups[0]["folder"],"highlights":groups[0]["highlights"]});
        let listing = engine.handle(&request)?;
        let selected: Vec<_> = listing["rows"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|row| row["selected"] == true)
            .map(|row| row["path"].clone())
            .collect();
        assert_eq!(selected, vec![json!(first), json!(second)]);
        request["highlights"] = groups[1]["highlights"].clone();
        assert!(engine.handle(&request).is_err());
        request["highlights"] = json!([first, dir.path().join("missing.txt")]);
        assert!(engine.handle(&request).is_err());
        let continued =
            engine.handle(&json!({"op":"selection","side":0,"revision":listing["revision"]}))?;
        assert_eq!(continued.as_array().unwrap().len(), 2);
        assert_eq!(fs::read(third)?, b"unchanged");
        Ok(())
    }

    #[test]
    fn rejects_unreviewed_hidden_and_stale_selection() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let file = dir.path().join("item.txt");
        fs::write(&file, b"before")?;
        let mut e = Engine::default();
        let a = e.handle(&json!({"op":"browse","side":0,"path":dir.path()}))?;
        let mut request = json!({"op":"start","action":"Rename","side":0,"revision":a["revision"],
            "paths":[file],"name":"other.txt"});
        assert!(e.handle(&request).is_err());
        request["confirmed"] = json!(true);
        fs::write(&file, b"different")?;
        e.handle(&request)?;
        assert!(wait(&mut e).is_err());
        e.handle(&json!({"op":"arrange","side":0,"revision":a["revision"],"filter":"absent"}))?;
        assert!(e.handle(&request).is_err());
        assert_eq!(fs::read(file)?, b"different");
        Ok(())
    }

    #[test]
    fn paste_cannot_switch_from_copy_to_move_after_review() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let source = dir.path().join("item.txt");
        let target = dir.path().join("target");
        fs::write(&source, b"data")?;
        fs::create_dir(&target)?;
        let mut engine = Engine::default();
        let from = engine.handle(&json!({"op":"browse","side":0,"path":source}))?;
        let to = engine.handle(&json!({"op":"browse","side":1,"path":target}))?;
        let mut stash = json!({"op":"stash","side":0,"revision":from["revision"],"paths":[source],"moving":false});
        engine.handle(&stash)?;
        let request = json!({"op":"start","action":"Paste","side":1,"revision":to["revision"],"paths":[source],
            "moving":false,"confirmed":true,"destination":target});
        stash["moving"] = json!(true);
        engine.handle(&stash)?;
        assert!(engine.handle(&request).is_err());
        assert!(source.is_file());
        assert!(!target.join("item.txt").exists());
        stash["moving"] = json!(false);
        engine.handle(&stash)?;
        engine.handle(&request)?;
        wait(&mut engine)?;
        assert_eq!(fs::read(target.join("item.txt"))?, b"data");
        assert!(source.is_file());
        Ok(())
    }

    #[test]
    fn preview_never_opens_binary_or_follows_relative_paths() -> Result<()> {
        let dir = tempfile::tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let file = dir.path().join("bytes.bin");
        fs::write(&file, [0; 5000])?;
        let mut e = Engine::default();
        let a = e.handle(&json!({"op":"browse","side":1,"path":file}))?;
        let preview =
            e.handle(&json!({"op":"preview","side":1,"revision":a["revision"],"paths":[file]}))?;
        assert_eq!(preview["kind"], "Hex");
        assert_eq!(preview["limited"], true);
        assert!(
            e.handle(&json!({"op":"browse","side":1,"path":"..\\other"}))
                .is_err()
        );
        Ok(())
    }
}
