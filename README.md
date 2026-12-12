# FileSkiff · 青屿

[简体中文](README.zh-CN.md) · [Download for Windows x64](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.12/FileSkiff.exe) · [Release notes and checksums](https://github.com/shuimowang/FileSkiff/releases)

FileSkiff is a Windows file manager built with Rust. Find a file across your drives, press **Space** to check its contents, then drag it into the folder open in the other pane.

**New in 2.0.0-preview.12** — Check for updates in **Settings → About**. The [Quicker action](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461) now opens FileSkiff maximized.

![A starred folder in Favorites, with image thumbnails and a preview on the right](docs/screenshots/en-preview.png)

## Get started

1. Download `FileSkiff.exe` from [Releases](https://github.com/shuimowang/FileSkiff/releases) and run it as your regular Windows user. The preview build is unsigned. You can check its SHA-256 against `SHA256SUMS.txt` on the release page.
2. Open **Settings → Language** to choose **English** or **简体中文**. The interface switches immediately. FileSkiff remembers the selection for your next launch. [See the language picker](docs/screenshots/en-settings.png)
3. Press **Ctrl+F** to search by name. FileSkiff builds its own local index in the background and reuses it on subsequent launches. Results appear as progress is made. Try `report ext:pdf` or `folder: design`. [See search in action](docs/screenshots/en-search.png)

The app targets 64-bit Windows and uses the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) and the [Visual C++ x64 runtime](https://aka.ms/vs/17/release/vc_redist.x64.exe). The interface is bundled into the executable. Quicker is optional and only needed to trigger a Quicker action from a folder monitor.

## Check for updates

Open **Settings → About** to see the running version, open or copy the GitHub address, and check for updates. Preview builds check both stable and preview releases. [See the About screen](docs/screenshots/en-about.png)

- **Standalone EXE** — Choose **Download and update** to install a newer build in place. FileSkiff checks the size and SHA-256 against the GitHub release before replacing the EXE. Close and reopen it to finish. If you use preview.11 or earlier, download the new EXE from Releases once.
- **Quicker** — Update the action from its share page when prompted. The action opens a maximized window on both first launch and subsequent launches.

Double-clicking the EXE opens a normal window. For a maximized shortcut, add `--maximized` after the executable path. You can also supply a folder, for example `FileSkiff.exe --maximized "D:\Work files"`.

## Organize files side by side

Open **Split** and press **F6** to change the active pane. Each pane has its own location, selection, sort order and view. Drag between panes to copy, or hold **Shift** while dropping to move. Drag tabs to reorder them, or press **Ctrl+Shift+T** to reopen a closed tab.

Click the address-bar star or press **Ctrl+D** to toggle the active folder in Favorites. A gold star marks a saved folder. Drag favorites to reorder them. The order is saved between sessions.

![Two folders open in dark mode, with the star showing the active pane’s favorite status](docs/screenshots/en-split.png)

| Task | How |
| --- | --- |
| Filter the current folder | **Ctrl+K** to start, **Esc** to clear |
| Jump from results to the original file | **Ctrl+Enter** to select it in its folder, **Ctrl+Shift+Enter** for a new tab |
| Inspect a file | **Alt+P** toggles the preview pane. **Space** opens Quick Look. Use the arrow keys to step through adjacent files. |
| Switch views | Use **View**, the bottom-right buttons, or **Ctrl+wheel** for Details, List, Small, Medium and Large icons. |
| Copy full paths | Select one or more files and press **Ctrl+Shift+C**. |
| Rename a group | Select files and press **F2**. Preview replacements, prefixes, suffixes and numbering before applying them. |
| Move contents up one level | Right-click a folder and choose **Move contents up and remove folder**. Conflicting names are numbered and the source is removed only once empty. |
| Track changes | Right-click a folder and choose **Monitor folder**. Watch creation, modification, rename and deletion events while the app runs. |

## Previews, archives and local data

- Preview images, text, PDFs and Word document text. Audio and video playback depends on available Windows codecs. Thumbnails and file icons come from Windows Shell.
- Create ZIP and 7z archives. Browse ZIP, 7z, TAR, TAR.GZ and TGZ, preview individual files up to 24 MiB, and extract selected entries. You can remember verified ZIP and 7z passwords using Windows data protection.
- **RAR support depends on Windows.** FileSkiff uses the system archive reader for unencrypted RAR files when available. Encrypted RAR files require another archive application.
- Settings and the local search index live under `%LOCALAPPDATA%\QingyuExplorer\Rust`. Search uses NTFS metadata and the USN change journal where accessible, with directory scanning as a fallback.

## Build from source

On Windows x64, install a recent stable [Rust MSVC toolchain](https://rustup.rs/) and Visual Studio Build Tools with **Desktop development with C++** and the Windows SDK. Run these commands in Developer PowerShell.

```powershell
git clone https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

You can also run `cargo build --release --locked` directly. The default Cargo output is `target\release\fileskiff.exe`. The Rust host embeds the HTML, CSS and JavaScript from `ui/` at compile time. The optional archive integration test uses external fixtures and is skipped by default.

## License

FileSkiff is distributed under the [GNU General Public License v3.0 only](LICENSE). See [third-party notices](THIRD-PARTY-NOTICES.txt) for the components used by the Windows build.
