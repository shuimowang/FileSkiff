# FileSkiff · 青屿

[简体中文](README.zh-CN.md) · [Download for Windows x64](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.11/FileSkiff.exe) · [Release notes and checksums](https://github.com/shuimowang/FileSkiff/releases)

FileSkiff is a Windows file manager built with Rust. Find a file across your drives, press **Space** to check its contents, then drag it into the folder open in the other pane.

**New in 2.0.0-preview.11** — Click the star next to **Copy folder path** in the address bar to add the current folder to **Favorites**. The star turns gold. Click it again to remove the shortcut, or press **Ctrl+D** to toggle it. Your favorites and their order are saved between sessions.

![A starred folder in Favorites, with image thumbnails and a preview on the right](docs/screenshots/en-preview.png)

## Get started

1. Download `FileSkiff.exe` from [Releases](https://github.com/shuimowang/FileSkiff/releases) and run it as your regular Windows user. The preview build is unsigned. You can check its SHA-256 against `SHA256SUMS.txt` on the release page.
2. Open **Settings → Language** to choose **English** or **简体中文**. The interface switches immediately. FileSkiff remembers the selection for your next launch. [See the language picker](docs/screenshots/en-settings.png)
3. Press **Ctrl+F** to search by name. FileSkiff builds its own local index in the background and reuses it on subsequent launches. Results appear as progress is made. Try `report ext:pdf` or `folder: design`. [See search in action](docs/screenshots/en-search.png)

The app targets 64-bit Windows and uses the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) and the [Visual C++ x64 runtime](https://aka.ms/vs/17/release/vc_redist.x64.exe). The interface is bundled into the executable. Quicker is optional and only needed to trigger a Quicker action from a folder monitor.

## Organize files side by side

Open **Split** and press **F6** to change the active pane. Each pane has its own location, selection, sort order and view. Drag between panes to copy, or hold **Shift** while dropping to move. Drag tabs to reorder them, or press **Ctrl+Shift+T** to reopen a closed tab.

The star follows the active tab and pane. Selecting a file inside a folder still lets you favorite the folder itself.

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
