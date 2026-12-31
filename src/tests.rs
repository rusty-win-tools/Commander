use crate::{
    browser::{self, Entry, Kind, Location, Query, Sort, Tab, View},
    files::{self, Operation},
    guard,
    preview::{self, Preview},
    work::Progress,
};
use anyhow::Result;
use std::{
    fs,
    path::{Path, PathBuf},
    sync::atomic::Ordering,
};
use windows_sys::Win32::Storage::FileSystem::{FILE_ATTRIBUTE_HIDDEN, SetFileAttributesW};

struct Folders {
    _dir: tempfile::TempDir,
    left: PathBuf,
    right: PathBuf,
}

impl Folders {
    fn new() -> Result<Self> {
        let dir = tempfile::Builder::new()
            .prefix(".commander-test-")
            .tempdir_in(env!("CARGO_MANIFEST_DIR"))?;
        let left = dir.path().join("Source");
        let right = dir.path().join("Target");
        fs::create_dir(&left)?;
        fs::create_dir(&right)?;
        Ok(Self {
            _dir: dir,
            left,
            right,
        })
    }
}

fn transfer(source: &Path, target: &Path, moving: bool, keep_both: bool) -> Result<Vec<PathBuf>> {
    Operation::Transfer {
        entries: vec![Entry::read(source)?],
        destination: target.to_owned(),
        moving,
        keep_both,
    }
    .run(&Progress::default())
}

#[test]
fn copy_rename_move_and_create_folder_round_trip() -> Result<()> {
    let folders = Folders::new()?;
    let progress = Progress::default();
    let dir = Operation::Folder(folders.left.clone(), "Nested 💼".into())
        .run(&progress)?
        .remove(0);
    fs::create_dir(dir.join("Empty"))?;
    let contents = vec![0x4d; 768 * 1024 + 1];
    fs::write(dir.join("data.bin"), &contents)?;
    let copy = transfer(&dir, &folders.right, false, false)?.remove(0);
    assert!(copy.join("Empty").is_dir());
    assert_eq!(fs::read(copy.join("data.bin"))?, contents);
    assert!(dir.join("data.bin").is_file());
    let renamed = Operation::Rename(Entry::read(&copy)?, "Renamed".into())
        .run(&progress)?
        .remove(0);
    assert!(!copy.exists());
    let moved = transfer(&renamed, &folders.left, true, false)?.remove(0);
    assert!(!renamed.exists());
    assert_eq!(fs::read(moved.join("data.bin"))?, contents);
    assert_eq!(fs::read_dir(folders.right)?.count(), 0);
    Ok(())
}

#[test]
fn cross_device_move_algorithm_verifies_files_before_cleanup() -> Result<()> {
    let folders = Folders::new()?;
    let src = folders.left.join("tree");
    fs::create_dir_all(src.join("empty"))?;
    fs::write(src.join("a"), "sample")?;
    fs::write(src.join("b"), b"")?;
    let dst = folders.right.join("tree");
    files::staged(&Entry::read(&src)?, &dst, true, &Progress::default())?;
    assert!(!src.exists());
    assert_eq!(fs::read(dst.join("a"))?, b"sample");
    assert_eq!(fs::metadata(dst.join("b"))?.len(), 0);
    assert!(dst.join("empty").is_dir());
    Ok(())
}

#[test]
fn collisions_do_not_overwrite_or_partially_start_a_batch() -> Result<()> {
    let folders = Folders::new()?;
    let a = folders.left.join("a.txt");
    let b = folders.left.join("b.txt");
    let existing = folders.right.join("b.txt");
    fs::write(&a, "first")?;
    fs::write(&b, "incoming")?;
    fs::write(&existing, "existing")?;
    let batch = Operation::Transfer {
        entries: vec![Entry::read(&a)?, Entry::read(&b)?],
        destination: folders.right.clone(),
        moving: true,
        keep_both: false,
    };
    assert!(batch.run(&Progress::default()).is_err());
    assert!(a.exists() && !folders.right.join("a.txt").exists());
    assert!(
        Operation::Rename(Entry::read(&a)?, "b.txt".into())
            .run(&Progress::default())
            .is_err()
    );
    assert!(files::staged(&Entry::read(&b)?, &existing, true, &Progress::default()).is_err());
    assert_eq!(fs::read(&existing)?, b"existing");
    assert_eq!(fs::read(&b)?, b"incoming");
    let copy = transfer(&b, &folders.right, false, true)?.remove(0);
    assert_eq!(copy.file_name().unwrap(), "b (2).txt");
    assert_eq!(fs::read(copy)?, b"incoming");
    assert_eq!(fs::read(existing)?, b"existing");
    Ok(())
}

#[test]
fn refuses_unsafe_names_stale_selection_cancel_and_unconfirmed_recycle() -> Result<()> {
    let folders = Folders::new()?;
    let path = folders.left.join("keep.txt");
    fs::write(&path, "initial")?;
    for name in [
        "",
        ".",
        "..",
        "CON.txt",
        "COM³",
        "LPT1.abc",
        "NUL",
        "file.",
        "x ",
        r"..\escaped",
        r"C:\target",
        "x:other",
        "x*y",
        "a/b",
        "x\n",
    ] {
        assert!(
            Operation::Rename(Entry::read(&path)?, name.into())
                .run(&Progress::default())
                .is_err()
        );
        assert!(
            Operation::Folder(folders.left.clone(), name.into())
                .run(&Progress::default())
                .is_err()
        );
    }
    let old = Entry::read(&path)?;
    fs::write(&path, "new contents")?;
    assert!(
        Operation::Rename(old, "other".into())
            .run(&Progress::default())
            .is_err()
    );
    let stopped = Progress::default();
    stopped.stopped.store(true, Ordering::Relaxed);
    assert!(
        files::staged(
            &Entry::read(&path)?,
            &folders.right.join("new"),
            false,
            &stopped
        )
        .is_err()
    );
    assert!(
        Operation::Recycle(vec![Entry::read(&path)?], false)
            .run(&Progress::default())
            .is_err()
    );
    assert_eq!(fs::read(&path)?, b"new contents");
    assert_eq!(fs::read_dir(&folders.left)?.count(), 1);
    assert_eq!(fs::read_dir(&folders.right)?.count(), 0);
    Ok(())
}

#[test]
fn nested_targets_and_junction_loops_never_recurse_or_escape() -> Result<()> {
    let folders = Folders::new()?;
    let tree = folders.left.join("top");
    let child = tree.join("child");
    fs::create_dir_all(&child)?;
    fs::write(child.join("match.txt"), "original")?;
    assert!(transfer(&tree, &child, false, false).is_err());
    assert!(transfer(&tree, &tree, true, true).is_err());
    let loop_path = child.join("loop");
    junction::create(&tree, &loop_path)?;
    assert!(transfer(&tree, &folders.right, false, false).is_err());
    assert!(transfer(&child.join("match.txt"), &loop_path, false, false).is_err());
    let results = browser::search(
        Query {
            root: tree.display().to_string(),
            term: "MATCH".into(),
            recursive: true,
            kind: Kind::Files,
            hidden: true,
        },
        &Progress::default(),
    )?;
    assert_eq!(results.items.len(), 1);
    assert_eq!(results.skipped, 1);
    assert_eq!(fs::read_dir(&folders.right)?.count(), 0);
    junction::delete(loop_path)?;
    Ok(())
}

#[test]
fn browse_only_handoff_groups_files_and_filter_clears_invisible_selection() -> Result<()> {
    let f = Folders::new()?;
    let a = f.left.join("A.txt");
    let b = f.left.join("B.md");
    let c = f.left.join("C.txt");
    fs::write(&a, "a")?;
    fs::write(&b, "bbbb")?;
    fs::write(&c, "cc")?;
    assert_ne!(
        unsafe { SetFileAttributesW(guard::wide(&c).as_ptr(), FILE_ATTRIBUTE_HIDDEN) },
        0
    );
    let progress = Progress::default();
    let mut places = browser::locations(vec![a.clone(), b.clone(), f.right.clone()], &progress)?;
    assert_eq!(places.len(), 2);
    assert_eq!(places[0].folder, f.left);
    let mut tab = Tab::new(places.remove(0));
    let mut view = View::load(browser::list(&f.left, &progress)?, &mut tab);
    assert_eq!(view.selected.len(), 2);
    tab.hidden = false;
    tab.sort = Sort::Size;
    tab.descending = true;
    view.arrange(&tab);
    assert_eq!(view.visible.len(), 2);
    assert_eq!(view.listing.items[view.visible[0]].name, "B.md");
    tab.hidden = true;
    view.arrange(&tab);
    view.choose(0, false, false);
    view.choose(2, false, true);
    assert_eq!(view.selected.len(), 3);
    view.choose(1, true, false);
    assert_eq!(view.selected.len(), 2);
    tab.filter = ".TXT".into();
    view.arrange(&tab);
    assert_eq!(
        view.selected()
            .iter()
            .map(|item| &item.path)
            .collect::<Vec<_>>(),
        [&a]
    );
    assert_eq!(fs::read(&b)?, b"bbbb");
    assert_eq!(fs::read_dir(&f.right)?.count(), 0);
    Ok(())
}

#[test]
fn independent_tab_history_branching_and_persistent_favorites() -> Result<()> {
    let f = Folders::new()?;
    let mut tab = Tab::new(Location::folder(f.left.clone()));
    let other = Tab::new(Location::folder(f.right.clone()));
    tab.go(Location::folder(f.right.clone()));
    tab.jump(0);
    tab.go(Location::folder(f.left.join("Branch")));
    assert_eq!(tab.history, [f.left.clone(), f.left.join("Branch")]);
    assert_eq!(other.path(), f.right);
    let file = f.left.join("favorites.json");
    let mut items = browser::load_favorites(&file)?;
    browser::toggle_favorite(&file, &mut items, &f.right)?;
    assert_eq!(
        browser::load_favorites(&file)?,
        std::slice::from_ref(&f.right)
    );
    browser::toggle_favorite(&file, &mut items, &f.right)?;
    assert!(browser::load_favorites(&file)?.is_empty());
    Ok(())
}

#[test]
fn preview_reads_only_bounded_text_hex_images_and_directory_metadata() -> Result<()> {
    let f = Folders::new()?;
    let text = f.left.join("notes.txt");
    fs::write(&text, "α".repeat(40_000))?;
    let preview = |path: &Path| preview::read(&Entry::read(path)?, &Progress::default());
    let Preview::Sample {
        text: sample,
        limited,
        ..
    } = preview(&text)?
    else {
        panic!()
    };
    assert!(limited);
    assert_eq!(sample.len(), 64 * 1024);
    let raw = f.left.join("raw.bin");
    fs::write(&raw, [0, 1, 255])?;
    assert!(matches!(preview(&raw)?, Preview::Sample {text, ..} if text.contains("00 01 FF")));
    let picture = f.left.join("test.png");
    image::RgbaImage::new(8, 4).save(&picture)?;
    assert!(matches!(
        preview(&picture)?,
        Preview::Picture {
            width: 8,
            height: 4,
            ..
        }
    ));
    assert!(matches!(
        preview(&f.left)?,
        Preview::Folder {
            files: 3,
            dirs: 0,
            ..
        }
    ));
    Ok(())
}

#[test]
fn narrow_panes_fit_and_switch_tabs_without_sharing_navigation() -> Result<()> {
    use crate::pane::{Nav, Pane};
    use pulse_ui::{Palette, egui::*};
    let f = Folders::new()?;
    fs::write(
        f.left
            .join("A particularly long filename to fit in a narrow column.txt"),
        "ok",
    )?;
    let ctx = Context::default();
    let t = Palette::new(false, "Commander");
    let mut fonts = FontDefinitions::default();
    for name in ["Semibold", "Glyphs"] {
        fonts.families.insert(
            FontFamily::Name(name.into()),
            fonts.families[&FontFamily::Proportional].clone(),
        );
    }
    ctx.set_fonts(fonts);
    t.apply(&ctx, false);
    let mut panes = [
        Pane::new(&ctx, f.left.clone()),
        Pane::new(&ctx, f.right.clone()),
    ];
    panes[1].navigate(&ctx, Nav::NewTab)?;
    panes[1].navigate(&ctx, Nav::Go(f.left.clone()))?;
    panes[1].navigate(&ctx, Nav::Switch(0))?;
    let start = std::time::Instant::now();
    while panes.iter().any(|p| !p.ready()) {
        for pane in &mut panes {
            pane.poll();
        }
        assert!(
            start.elapsed().as_secs() < 5,
            "Could not read fixture folders"
        );
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    assert_eq!(panes[0].path(), f.left);
    assert_eq!(panes[1].path(), f.right);
    assert_eq!(panes[0].tabs.len(), 1);
    for _ in 0..2 {
        let screen = Rect::from_min_size(Pos2::ZERO, vec2(650., 390.));
        let _ = ctx.run(
            RawInput {
                screen_rect: Some(screen),
                ..Default::default()
            },
            |ctx| {
                CentralPanel::default().show(ctx, |ui| {
                    ui.columns(2, |columns| {
                        for (side, column) in columns.iter_mut().enumerate() {
                            let bounds = column.max_rect();
                            column.push_id(side, |ui| {
                                panes[side].draw(ui, t, side, side == 0, &[], &[]);
                            });
                            let content = column.min_rect();
                            assert!(
                                content.is_finite() && bounds.expand(2.).contains_rect(content),
                                "{bounds:?} vs {content:?}"
                            );
                        }
                    });
                });
            },
        );
    }
    Ok(())
}
