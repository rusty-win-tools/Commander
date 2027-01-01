<p align="center"><img src="docs/images/banner.svg" width="100%" alt="Rusty Commander: Navigate, search and organize files in two panes"></p>
<h1 align="center"><img src="docs/images/icon.svg" width="40" height="40" align="middle" alt=""> Rusty Commander</h1>
<p align="center">
  <a href="https://github.com/rusty-win-tools/Commander/actions/workflows/windows.yml"><img src="https://github.com/rusty-win-tools/Commander/actions/workflows/windows.yml/badge.svg?branch=main" alt="Windows CI and release"></a>
  <a href="https://github.com/rusty-win-tools/Commander/actions/workflows/security.yml"><img src="https://github.com/rusty-win-tools/Commander/actions/workflows/security.yml/badge.svg?branch=main" alt="Repository security"></a>
  <a href="LICENSE"><img src="https://img.shields.io/badge/license-MIT-blue" alt="MIT license"></a>
</p>

Navigate, search and organize files in two panes.

## Windows downloads

Choose the download that matches **Settings > System > About > System type**. No GitHub account is required.

| Your PC | Installer | Portable |
| --- | --- | --- |
| Intel or AMD (x64) | [Install x64](https://github.com/rusty-win-tools/Commander/releases/latest/download/Commander-windows-x64.msi) | [x64 ZIP](https://github.com/rusty-win-tools/Commander/releases/latest/download/Commander-windows-x64.zip) |
| Windows on Arm (ARM64) | [Install ARM64](https://github.com/rusty-win-tools/Commander/releases/latest/download/Commander-windows-arm64.msi) | [ARM64 ZIP](https://github.com/rusty-win-tools/Commander/releases/latest/download/Commander-windows-arm64.zip) |

- **Installer:** Close the app before updating. Run the MSI, then open **Rusty Commander** from Start. It installs for your account only. Uninstall in **Settings > Apps** without removing your data or portable copies.
- **Portable:** Extract the **entire ZIP** into a new folder and run `Commander.exe`. Keep `rusty-commander-engine.exe`, the runtime, resources and subfolders together.

Both formats contain the WinUI 3 app, its local Rust engine, .NET and the Windows App SDK.
`Commander.exe` alone is not a portable copy. To check the download in PowerShell, run
`Get-FileHash .\Commander-windows-x64.msi -Algorithm SHA256`, replacing the filename with your MSI or ZIP.
Compare the hash with the entry in [SHA256SUMS.txt](https://github.com/rusty-win-tools/Commander/releases/latest/download/SHA256SUMS.txt) from the same release.

## Using Commander

Commander is a standalone file manager. It does not take over File Explorer,
register associations, change shell defaults or install a background service.
The two panes start at your Windows profile and its drive root. Click in a
pane or press **Tab** to make it active. Its border and the arrow above the
toolbar show the direction for Copy and Move.

### Browse, pin and switch folders

- Double-click a folder or select it and press **Enter**. Click any breadcrumb
  to jump back up the tree. Use the pencil or **Ctrl+L** to type an absolute
  path, then **Enter**. A file path selects the file in its parent folder.
  **Esc** closes the address field. The folder button opens the Windows picker.
- Use **Alt+Left / Alt+Right** for back and forward, **Alt+Up** or
  **Backspace** for the parent and **Ctrl+R** to reread a directory after
  external changes. Each tab keeps its own browsing history (64 locations),
  filter, sort and hidden-item setting. Changing folders clears the filter.
- Use **+ / Ctrl+T** to open another tab in the same folder, **Ctrl+Tab**
  to cycle, and **× / Ctrl+W** to close a tab. Each side holds up to 96 tabs;
  the last stays open. The swap button exchanges the panes.
- Use the star to add or remove the current folder. The **Places** menu
  lists favorites and drives. The sidebar **Places** page also lets you
  choose a target pane, refresh drive letters after connecting a device,
  remove an unavailable favorite and jump within the active tab's history.

### Select, sort and narrow a listing

Click to select; **Ctrl+click** toggles individual items and **Shift+click**
extends a range. Use **Up / Down** or **Shift+Up / Shift+Down** to move or
extend the selection. **Ctrl+A** selects all visible rows. **Esc** outside
text fields clears the selection and Commander's pending cut/copy list.
Right-click a row for common actions.

Use the sort menu for Name, Size, Date or Type, then the arrow to reverse it.
Folders stay first. **Ctrl+H** or the eye shows hidden and system items.
**Ctrl+F** focuses the case-insensitive name filter in the active pane.
Filtering out an item deselects it. Size totals count selected files only,
not folder contents. Hover for the full name and modified time. The list
shows at most 200,000 entries; the status line flags truncation or read errors.
File shortcuts apply outside text fields and dialogs. **Ctrl+B** toggles the sidebar.

### Find files and preview safely

**Ctrl+Shift+F** starts **Find files** from the active pane. Choose a root
and enter a literal part of a name, not a wildcard or a content query.
Choose files, folders or both, and toggle subfolders and hidden items.
**Search** runs off the UI thread. Cancel at any time. Double-click a hit or
use **Show in pane** to select it. The scan skips links, offline entries and
unreadable subtrees. It visits up to 96 levels and 500,000 entries, returning
up to 10,000 matches. Narrow the root or query if it reaches a limit.

Use **F3 / Preview** on a selection, or double-click a file. Preview reads
without launching the file. **Esc** returns to Files. Supported previews:

- UTF-8 or BOM-marked UTF-16 text (first 64 KiB); otherwise a hex and ASCII
  view of the first 4 KiB. **Copy sample** copies just the displayed text.
- PNG, JPEG, GIF, BMP or WebP (first frame). Images must fit 32 MiB encoded,
  8,192 pixels per side and 16 megapixels. Display previews fit 1,600 pixels per side.
- Folders: counts and file sizes for up to 20,000 direct children, including
  hidden items, and a sample of up to 40 names.

**F4 / Open in Windows** is separate and requires confirmation. It invokes
the current Windows handler and **can run programs or scripts**. Use only
for trusted items. It does not change that handler.

### Copy, move, rename and recycle

1. Open the destination in one pane, then select the sources in the other.
   **F5** copies and **F6** moves. Check the listed sources and destination
   before confirming; you can type another destination or browse for it.
2. Alternatively use **Ctrl+C** or **Ctrl+X**, browse to a folder in either
   pane and choose **Paste / Ctrl+V**. This list belongs to Commander, not
   the Windows file clipboard. Cut does nothing until a move is confirmed.
   **Ctrl+Shift+C** copies paths as text to the Windows clipboard.
3. Existing destination names stop the batch during preflight. Choose
   **Keep both** to number incoming names, e.g. `report (2).txt`. Folders
   are not merged. A later collision also fails rather than overwriting.
   A folder cannot be transferred into itself or a descendant.
4. **F7 / Ctrl+Shift+N** creates one new folder. **F2** renames one item;
   include the extension. Enter one Windows name, not a path. Device names,
   streams, invalid characters, trailing spaces or dots, and existing names
   are rejected. For a case-only change, use an unused intermediate name.
5. **Delete** shows the list to recycle. Check **I reviewed these items**
   and confirm. Selected folders include everything inside, even hidden
   items. Commander requests the Windows Recycle Bin only on local fixed
   drives; it has no separate permanent-delete command. If Windows offers
   permanent removal because of its size or policy limits, cancel that prompt.
   Use the Windows Recycle Bin to restore items.

### Transfer safety and limits

Transfers run one batch at a time with progress. Copies are staged under
`.rusty-commander-*` in the destination. Windows copies each file and
Commander compares SHA-256 hashes of the main data stream before publishing
the top-level item with a no-replace rename. Have space for the new copy.
Same-volume moves normally rename directly. Cross-volume moves verify the
published copy and original again before removing each original; newly
appearing children are never recursively deleted. Alternate streams block
cross-volume moves. Copies are not backups of ACLs, hard-link relationships,
all alternate streams or all directory metadata.

**Cancel** stops at the next safe point; a Windows or network call may take
time. Completed items remain. If a cross-volume move stops during source
cleanup, some items may be present on both sides. Check **Activity** and
refresh both directories before retrying. A crash or disconnect may leave
a staging folder; inspect it before cleanup. Recursive transfers are capped
at 96 levels below a selection and 200,000 staged entries per batch.

Use existing Windows drive-letter or UNC folders with normal permissions,
e.g. `D:\Projects` or `\\computer\share\design`. Windows provides any
network credentials. Use Unicode names. Device paths such as `\\?\...`,
relative paths, `.` and `..` segments and alternate-stream addresses are
not accepted. Junctions, reparse points and offline placeholders can be
listed but are not followed for browsing, previews or copies. EFS-encrypted
items are not copied. Close busy files before transferring. Some file
systems, paths or shares may not support the necessary locks and file IDs.

### Drops, Hub handoff and local data

Drop **1–64 existing files or folders** on Commander. Folders open for
browsing; files select their entries in their parent folder. Inputs are
grouped by directory. The first group uses the active tab and additional
groups open as tabs there. No drop opens a file in its Windows handler,
starts a transfer or recycles anything. Workset replay uses the same rules.

Hub startup format: `Commander.exe --handoff "C:\My Files\a.txt" "D:\Photos"`.
Pass one quoted absolute drive-letter path per argument, not a JSON list.
The startup and saved Workset route accepts up to 64 paths of up to
4,096 UTF-8 bytes each. Enter UNC paths in the address field instead.
Only one instance runs per user; if already open, drop into its window.

Favorites (up to 128, 1 MiB of JSON) live in
`%LOCALAPPDATA%\Rusty\Commander.WinUI\favorites.json`, alongside appearance,
Worksets and the session lock. Paths are plain text. Tabs, history, previews,
searches, the pending file list and the last 100 Activity entries are kept
in memory for this session. Commander does not upload files or index your
drives. Browsing network locations, intentional clipboard copies and opening
another application use Windows services and permissions.

## App updates

**App updates > Check for updates** compares this copy with the latest stable release on GitHub.
Turn on **Check automatically** for daily checks while the app is open and an in-app notice for each new version.
Checks are optional and off by default. They request only this app's public release address, never upload
your files or install anything. Check preferences and results are saved locally.

## Worksets and offline guide

Open **Worksets** from the sidebar or press **Ctrl+Alt+J**. Search page names,
saved worksets and the built-in guide. Press Enter to open the first matching page.
Choose **Build**, add pages in the order you use them, rearrange the steps and
save a named workset. Reopen it under **Saved** and choose a step to go there.
Press **Ctrl+Alt+J** again to pick up at the next step. A step changes the view;
it never automatically runs a command. Up to 24 worksets are stored locally in
`worksets.txt` alongside appearance settings.

To reuse inputs, drop them into the app first. **Attach last drop** adds up to
64 local paths to a draft. Saving records the paths in plain text, not the files
or unsaved changes. Review the list and use **Open inputs in this view** to send
it through the normal drop handler. Existing format and item limits still apply.
Removing a workset never removes source files.

## WinUI 3 and local builds

The Windows downloads use WinUI 3 and a local Rust engine. Settings and
Worksets live in `%LOCALAPPDATA%\Rusty\Commander.WinUI`, separate from the classic app.

For a framework-dependent build, use the .NET 10 SDK, Windows App Runtime 2, stable Rust
for MSVC, Visual C++ tools and the Windows SDK:

```powershell
dotnet build .\winui\RustyCommander.csproj -c Release -r win-x64 -p:Platform=x64
cargo test --locked --release --manifest-path .\winui\engine\Cargo.toml
```

Open `Commander.exe` in the build output. Keep `rusty-commander-engine.exe` and
the other output files beside it. Press **Ctrl+Alt+J** for Worksets and help.

For a self-contained build, run `.\release.ps1` from the repository root.
It checks the Rust engine, publishes the WinUI project and verifies the ZIP
under `dist`. The root Cargo project also contains the classic interface.
GitHub Actions builds x64 and ARM64, checks the installers against the ZIPs,
and publishes both formats and checksums only for the PR merge at the tip of `main`.

## Build

Use stable Rust with the MSVC toolchain, Visual Studio C++ build tools and the Windows SDK. Run `cargo test --locked` and `cargo clippy --locked --all-targets -- -D warnings`.

For a native WinUI build, run `.\release.ps1 -Architecture x64` or `.\release.ps1 -Architecture arm64` with the corresponding Rust target and MSVC libraries installed. Run tests on the target architecture when cross-compiling.

### Build the Windows installer

From the repository root in PowerShell 7.3 or later, with the .NET 10 SDK:

```powershell
.\release.ps1 -Architecture x64
.\installer\build.ps1 -Architecture x64
```

Use `arm64` in both commands for Windows on Arm. The installer script restores WiX 5.0.2
in a temporary folder and checks every installed file against the ZIP before writing
the MSI to `dist`.
