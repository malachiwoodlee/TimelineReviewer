# TimelineReviewer

TimelineReviewer is a macOS and Linux version of Eric Zimmerman's Timeline Explorer. It opens the CSV, TSV, and Excel timelines that forensic tools like MFTECmd, EvtxECmd, and PECmd write, recognizes which tool made each file, and lays the file out the way Timeline Explorer does. It's a native Mac app for macOS 14 or later, and a portable AppImage for Linux, so you don't need a Windows VM to review a timeline.

**Credit.** Timeline Explorer and the EZ Tools are Eric Zimmerman's work: <https://ericzimmerman.github.io/>. TimelineReviewer gets its file-type definitions from his [TLEFilePlugins](https://github.com/EricZimmerman/TLEFilePlugins) project and its default layouts from Timeline Explorer itself. Both are MIT licensed. TimelineReviewer is an independent project. It is not affiliated with or endorsed by Eric Zimmerman.

**Status.** Version 0.1.0 is the first release. It opens, shows, sorts, tags, and copies timelines, and it saves and opens sessions. Filtering, search, grouping, and export come in later releases ("Not in v0.1 yet" lists them all).

## What's the same

If you know Timeline Explorer, you already know how to use this. Menu names, header menu items, and message text match Timeline Explorer's, with "TimelineReviewer" in place of the product name.

| Area | What you get |
| --- | --- |
| File types | `.csv`, `.tsv`, `.txt`, `.xlsx`, and `.xls`. Excel workbooks open their first sheet. Open several files at once with File ▸ Open (⌘O), or drop them on the window. |
| Forensic formats | About 190 tool output formats, recognized from the file's header line. A file that matches none of them opens as a generic delimited file, with the delimiter picked from comma, tab, pipe, or semicolon by Timeline Explorer's rule. |
| Default layouts | Each recognized format opens with Timeline Explorer's own default layout: column order, widths, and hidden columns. The layout files ship unchanged from Timeline Explorer. |
| Typed columns | Timestamps show as dates, numbers align right, and true/false values show as checkboxes. Rows grow to show line breaks in columns whose name contains `Zone`, such as MFTECmd's `ZoneIdContents`. |
| Line and Tag | Every file except Excel gets a Line column (record number from 1) and a Tag column, first in the grid. |
| Tagging | Click a row's Tag checkbox to tag or untag it. Tools ▸ Tag/untag selected rows (⌘T) flips each selected row on its own, so tagged rows turn off and untagged rows turn on. Tools ▸ Select next tagged row (⌘N) jumps to the next tagged row and wraps around at the end. Tags save in sessions and come back with Session ▸ Open and Reopen last closed. Without a session, tags don't survive a restart of the app, which matches Timeline Explorer. |
| Sorting | Click a header to sort, and ⇧-click to add a second column. The header menu has Sort Ascending, Sort Descending, Clear Sorting, and Clear All Sorting. |
| Column header menu | Right-click a header for Timeline Explorer's menu, in its order: the sort items, Hide This Column, Column Chooser, Best Fit, and Best Fit (all columns). Items for features that v0.1 lacks show grayed out. |
| Columns | Drag a header to move a column and drag its edge to resize it. Tools ▸ Reset column widths (⌘R) puts every column back to its default width, capped at 250. A column you narrowed widens again. |
| Layout files | Column changes save to a `.layout.local` file when you close a tab or quit. The file uses Timeline Explorer's format, so you can copy layouts between the two apps in either direction. Generic CSV and Excel tabs get no layout, as in Timeline Explorer. |
| Sessions | File ▸ Session ▸ Open and Save. Sessions are `.tle_sess` files in Timeline Explorer's format, tagged lines included, so a session saved by either app opens in the other. A `.tle_sess` file also opens straight from Finder. A missing file gets a warning in Messages, and the rest of the session still loads. |
| Copy | ⌘C copies the selected cells as tab-separated text, with column headers by default (Tools ▸ Copy column headers on ⌘C). Copy on right-click is there too, off by default. |
| Moving around | Go to line # (⌘G). Select all values in the current column (⇧⌘A). Home and End jump to the first and last column. |
| Status bar | The active file's path, Total lines, Visible lines, and Open files. Click the path twice to copy it. |
| Tabs | One tab per file, with multiline tabs on by default. Reopen last closed (⇧⌘T) brings a tab back with its tags. Close all tabs asks first. |
| Display | Tools ▸ Datetime format, Font, and Font size change how the grid looks. |
| Messages | View ▸ Messages logs each load, the matched format, warnings, and errors. View ▸ Show Debug messages adds per-row detail, and it slows loading, as in Timeline Explorer. |
| Evidence | Source files open read-only. The app never writes to them. |

## What's different

### Built for macOS

Each change here exists because macOS forces it. Each one stays as close to Timeline Explorer as the platform allows.

| Timeline Explorer on Windows | TimelineReviewer on macOS | Why |
| --- | --- | --- |
| Ctrl shortcuts | ⌘ shortcuts with the original meaning: ⌘O, ⌘W, ⌘C, ⌘G, ⌘R, ⇧⌘T, and the rest | Mac apps use ⌘ where Windows apps use Ctrl. |
| Close all tabs: Ctrl+Q | ⌥⌘W | ⌘Q quits a Mac app. |
| Session ▸ Open: Alt+2 | ⌥⌘2 | On a Mac, Option+2 types a character into text fields. |
| First or last row or column: Ctrl+arrow keys | ⌘↑ ⌘↓ ⌘← ⌘→ while the grid has focus (no menu shortcut) | ⌘-arrow moves the cursor in Mac text fields, so a menu shortcut would break typing. |
| File ▸ Exit | TimelineReviewer ▸ Quit (⌘Q) | Quit lives in the app menu on a Mac. |
| Menus with controls built in | The Mac menu bar, with Timeline Explorer's menus in its order, plus the app, Edit, and Window menus. Built-in toggles become checkmark items. Datetime format, Font, and Font size open one small panel. Tabs ▸ Open files (N) becomes a submenu of file paths. | Mac menus hold only commands, checkmarks, and submenus. |
| A gallery of skins | Tools ▸ Skins ▸ System, Light, or Dark. Light is the default and follows the look of Timeline Explorer's default skin. | The Windows skins are commercial components that exist only on Windows. |
| Grid font Consolas 12 | Consolas 12 when it's installed (Microsoft Office installs it), otherwise SF Mono, then Menlo | macOS doesn't include Consolas. |
| Reads only the first file passed to it | Finder's Open With, opening a file from Finder, dropping files on the Dock icon, and `open -a` open every file. A folder opens each file directly inside it. | macOS hands all the files to the one running app in a single request. |
| Folder contents | On macOS, folder opens skip Finder's `.DS_Store` and `._*` files. On Linux they load like any other file, as in Timeline Explorer. | Windows folders don't have these files, and Linux doesn't create them. |
| Format plugins as .NET DLLs | All the file formats are built into the app. | The app has no .NET runtime. |
| `Layouts` and `Settings` folders next to the program | `~/Library/Application Support/TimelineReviewer/` holds those folders, with caches in `~/Library/Caches/TimelineReviewer/` | A signed Mac app can't write inside its own bundle. |
| Layouts record the Windows display scale | Layouts save a scale of 1. A layout from Timeline Explorer still scales its widths correctly. | macOS has no Windows-style display scaling. |
| Reads each file into memory at open | Takes a copy-on-write snapshot of each file at open (an APFS clone, which costs no extra space until the original changes). Later edits to the file don't reach the open tab. | This freezes the evidence at open, as the in-memory copy does on Windows, without risking a crash if another program truncates the file. |
| Sends error reports to an online service | No error reporting over the network | Case data stays on your Mac. |

### Not in v0.1 yet

These Timeline Explorer features are planned for later releases. Most of them already have a grayed-out item in the menu bar or the column header menu, so the menus match Timeline Explorer's. Find across files and the cell contents viewer have no menu item yet.

- **Filtering:** the auto filter row, Filter Editor, Clear filters (⌘E), and Apply value as filter (⇧⌘F).
- **Search:** the Find panel (⌘F) and Find across files.
- **Grouping:** the group panel, Collapse all groups, Expand all groups, and Clear groups.
- **Conditional formatting:** the header submenu and Tools ▸ Global format rules.
- **Details views:** View ▸ Details pane, the SuperTimeline Details window (Tools ▸ Show Details), and the cell contents viewer.
- **Export:** File ▸ Export ▸ Excel and File ▸ Export ▸ CSV.
- **Other windows:** the Plugins window (View ▸ Plugins), Settings (⌘,), and Help ▸ Legend.

## Install

### macOS

1. Download the `.dmg` from this repository's Releases page. The release also carries `SHA256SUMS` and a signature for it, so you can check the download: `shasum -a 256 -c --ignore-missing SHA256SUMS`. Section 1 of `LINUX.md` walks through the signature check.
2. Open the DMG and drag TimelineReviewer to Applications.

The release DMG is signed with an Apple Developer ID and notarized by Apple, so it opens like any other app. A DMG you build yourself without Apple credentials is ad-hoc signed, and Gatekeeper blocks its first launch. For that build, use one of these once:

- On macOS 14, Control-click (or right-click) the app in Applications, choose Open, then confirm.
- On macOS 15 or later, try to open the app, then go to System Settings ▸ Privacy & Security and click Open Anyway.
- Or, in Terminal: `xattr -dr com.apple.quarantine /Applications/TimelineReviewer.app`

**Requirements.** macOS 14 Sonoma or later. The release DMG is universal and runs on Apple Silicon and Intel Macs. A DMG you build with `scripts/release.sh` is universal when your Rust toolchain includes the Intel target (`x86_64-apple-darwin`). Without that target, the build runs on Apple Silicon (arm64) only. So far, testing has been on Apple Silicon.

### Linux

Download the AppImage for your CPU type (`uname -m` shows it) from the Releases page: `TimelineReviewer_<version>_x86_64.AppImage` for Intel and AMD, or `TimelineReviewer_<version>_aarch64.AppImage` for ARM. Mark it executable and run it. Nothing gets installed. The release also carries an optional launcher, `run-linux.sh`, and the examiner guide, `docs/LINUX.md`, which covers checking the download, supported systems (Ubuntu 22.04 and 24.04), tool-drive setup, and what the app writes and where.

## Build from source

The app is Rust and Tauri 2, with a React UI in the system web view. DuckDB stores the data, and Glide Data Grid draws the grid.

### Prerequisites

- **Xcode Command Line Tools:** `xcode-select --install`. DuckDB compiles from C++ source during the build.
- **Rust**, through [rustup](https://rustup.rs/). `rust-toolchain.toml` pins the version and both macOS targets, and rustup installs them the first time you run `cargo`.
- **Node.js** at the version in `.node-version`.
- **pnpm** at the version named in `package.json` (`packageManager`), for example `npm install -g pnpm@12.17.0`.
- About 8 GB of free disk space for a release build.

### Commands

From the repository root:

```sh
# JavaScript dependencies from the public npm registry
# (this also applies the Glide Data Grid patch in patches/)
pnpm install --frozen-lockfile

# Tests
cargo test --workspace
pnpm -C ui typecheck
pnpm -C ui test

# Run the app in development mode
pnpm tauri dev

# Build a signed .app and .dmg
TLR_RELEASE_OK=1 scripts/release.sh
```

The first Rust build compiles DuckDB, which takes a while.

`scripts/release.sh` builds the app, signs it, checks the signature, and makes the DMG. With no Apple credentials in the environment, it signs ad-hoc. The DMG and its `.sha256` land in `~/Library/Caches/TimelineReviewer-dev/release-out` (set `TLR_OUT_DIR` to change that). The build is universal (Apple Silicon and Intel) when your Rust toolchain includes the Intel target (`x86_64-apple-darwin`), and Apple Silicon (arm64) only when it doesn't. The script prints which one it chose. Releases are built locally and uploaded with `gh`. `docs/RELEASING.md` covers signing, notarization, and the release steps.

## License and acknowledgements

TimelineReviewer is released under the MIT License. See [LICENSE](LICENSE).

It includes work from other projects, each under its own license:

- **Timeline Explorer** by Eric Zimmerman (MIT). The default layouts for the forensic formats come from its distribution unchanged.
- **[TLEFilePlugins](https://github.com/EricZimmerman/TLEFilePlugins)** by Eric Zimmerman (MIT). The source of the file-type definitions.
- **DuckDB**, **Glide Data Grid**, **Tauri**, and the other libraries the app depends on.

[THIRD-PARTY-NOTICES.md](THIRD-PARTY-NOTICES.md) lists every dependency and its license. The [licenses/](licenses/) folder holds the full license texts for the work the app adapts or bundles. The app ships all of these inside its bundle too.

Thanks to Eric Zimmerman for Timeline Explorer, the EZ Tools, and years of free tools for the DFIR community.
