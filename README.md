# FileSkiff · 青屿

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

[Download FileSkiff.exe · Windows x64 · 28.22 MiB](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.105/FileSkiff.exe) · [2.0.0-preview.105 release notes](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.105) · [SHA256SUMS.txt](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.105/SHA256SUMS.txt)

FileSkiff is a Windows file manager built with Rust and GPUI. Find a file with **Ctrl+F**, press **Space** to check its contents, then drag it onto the **F3** shelf. Collect files from several folders before choosing where to copy them.

## Open folders and reveal files directly in FileSkiff · preview.105

Press **F10**, open **Settings → Integration**, and turn on **Open folders directly in FileSkiff**. Windows will send ordinary folder requests to FileSkiff for your account, even after you quit the app.

![The controls for opening folders directly and accepting requests from elevated apps](docs/screenshots/en-direct-105.png)

In Chrome’s downloads list, choose **Show in folder**. FileSkiff opens the containing folder with the download selected. It reuses a matching tab when possible and restores a minimized window. If Settings is open or the tab limit has been reached, FileSkiff can open a separate window without interrupting your work.

![FileSkiff showing the downloaded file selected in its folder](docs/screenshots/en-reveal-105.png)

If you need to locate files from tools running as administrator, turn on **Accept requests from elevated apps**. Approve the Windows UAC prompt with the signed-in account to install or remove the component. FileSkiff keeps running with standard permissions and can only show content you can access.

Programs that launch `explorer.exe` explicitly and virtual locations such as Control Panel may still open File Explorer.

To restore the normal Windows behavior, turn off direct opening and **File Explorer handoff (compatibility mode)**. You can configure **Win+E** separately.

## Explorer commands and archive associations · preview.101

### Choose what appears on right-click

Press **F10** and go to **Integration → Windows context menu → Customize menu**. Choose from 18 commands. Explorer groups the ones that apply to your selection under **FileSkiff**. On Windows 11, choose **Show more options** if you don’t see the submenu.

![FileSkiff’s Customize menu settings, with checkboxes for file, folder and archive commands](docs/screenshots/en-context-menu-101.png)

Enable **Open in split view** to open two selected folders side by side, or select several files and choose **Compress to ZIP** to put them in one archive. Turning off the menu keeps your choices for next time.

### Open an archive from Explorer

Under **Archive associations**, choose from 13 formats. ZIP and 7z are preselected. Turn on associations to add FileSkiff to **Open with**. Your current defaults stay in place.

![Archive associations, showing the supported formats](docs/screenshots/en-archive-associations-101.png)

To browse an archive on double-click, choose FileSkiff for its format in **Windows Default apps**. To remove that association later, first choose another default in Windows, then refresh the settings in FileSkiff.

**Smart extract** keeps a single top-level file or folder as it is. If `Photos.zip` contains several top-level items, FileSkiff puts them in a new `Photos` folder. It adds a number when a name is already in use.

## Get started

1. Save `FileSkiff.exe` where you plan to keep it and double-click it. The standalone download is a single executable. It runs without WebView2, Quicker or an external search engine. If needed, install the [Visual C++ x64 runtime](https://aka.ms/vs/17/release/vc_redist.x64.exe).
2. This preview build is **unsigned**. Windows may identify the publisher as unknown. Run `Get-FileHash .\FileSkiff.exe -Algorithm SHA256` in PowerShell and compare the result with the checksum below.
3. The first-run wizard offers FileSkiff Desktop and a `fileskiff` command on your user PATH. Both are optional. Open Settings at the bottom of the sidebar or press **F10** to revisit them. The interface follows Windows by default and supports English, Simplified Chinese, Traditional Chinese, Japanese and Korean.

**SHA-256 for FileSkiff.exe · 2.0.0-preview.105**

`ed4023ce85d3b5306a5440363dc74a47031c84d12c367ad0b67f853f21ad00d0`

## Folder monitoring

Click **Monitor** next to **Compress**. **Activity** opens first with the latest changes at the top. Filter by event type, copy a path, or choose **Locate** to select the item in FileSkiff. If it has been deleted, FileSkiff opens the nearest available folder within the monitored tree.

![FileSkiff folder monitor showing recent changes, event filters and file locations](docs/screenshots/en-monitor-99.png)

- **Watch a folder.** Choose **Add folder**, select the events you care about and turn on **Include subfolders** if needed. Use **Rules** to edit or pause a watch. FileSkiff keeps the latest 500 entries until you quit from the tray.
- **See what actually changed.** Copying a file with FileSkiff into a watched subfolder produces one entry for the finished file. The default monitor folds the temporary copy and the parent’s timestamp update into that event. It still reports folder creation, renames, deletions and independent changes.
- **Choose how to get notified.** New rules include the ID of the optional [Quicker Clipboard action](https://getquicker.net/Sharedaction?code=06563728-27be-49ae-27c7-08de9afcb260). Once installed, it receives the affected paths and displays a notification card. Clear the action ID before saving to keep monitoring local to FileSkiff. Only use trusted actions. Custom actions still receive the original events as JSON.

## Search selected drives

Unsure whether your project notes are on D: or E:? Press **Ctrl+F**, expand **Filters**, select both **D:** and **E:** under **Drives**, then choose **Documents** and type “Harbor”. The example below shows six documents across the two drives. Narrow the results further by date, size or words to exclude.

*The monitoring screenshot is from preview.99. The screenshots below show earlier builds. Some controls have moved.*

![Search results from drives D and E showing each file name and its folder](docs/screenshots/en-drives-95.png)

- **Choose drives.** Click a drive again to deselect it. **Non-system drives** selects every listed drive except the Windows drive. Each search tab shows its scope and search term.
- **Keep your other filters.** Choose **All drives** or collapse **Filters** and click the **×** next to the selected drives. **Reset** clears all filters and sorting but keeps your search text.
- **Start in a folder.** Right-click a folder, a blank area in the file list or a favorite in the sidebar and choose **Search here** to search that folder and its subfolders. You can also choose drives when searching in FileSkiff’s file picker.

FileSkiff reuses your local index. Selecting a drive alone leaves the list empty until you enter a search term or choose another filter. By default, FileSkiff indexes local fixed drives. It won’t automatically scan removable drives or network locations outside the index.

### Check what the index covers

Hover over **Skipped folders** in the search results to see the reasons and examples for the current scope. Click it to recheck those folders. FileSkiff automatically retries temporary sharing conflicts.

In **Settings → Search & indexing**, standard indexing can scan local fixed drives in parallel on PCs with at least four available logical processors. **Enhanced indexing** is optional. It installs a Windows service that uses the NTFS master file table (MFT) to plan scans. Both modes respect your Windows permissions. Turning the service on or off requires administrator approval, and turning it off removes the service. Neither mode requires Everything.

## File list, image previews and appearance

![FileSkiff showing folder sizes in Details view and an image with its properties in the preview pane](docs/screenshots/en-native-95.png)

- **Browse folders.** The address bar and filter field share the same text size, height and background. Dates and sizes are quieter so file names stand out. Both themes use grayscale antialiasing to reduce colored fringes around text.
- **Inspect an image.** Drag the divider to resize the preview. The image scales to fit without changing its proportions. Long paths show both ends. Hover to read the full path, or choose **Copy path** at the top right to copy the selected file’s path.
- **Adjust your workspace.** Press **F10** and open **General** to preview themes, choose a language and set how the window opens. Related settings are grouped together, with descriptions next to the controls they explain.

![General settings with theme previews, language and startup window options](docs/screenshots/en-settings-95.png)

*The screenshots use sample folders. The read-only notice applies only when running with a separate index.*

## Module status and memory use

Press **F10** and open **About → Module status** to see whether **File manager**, **FileSkiff Desktop** and **Background service** are running. Hover over a row to see all its process IDs (PIDs). The **Private working set** column shows how much physical memory each module uses exclusively. The figures refresh every two seconds while this page is open.

FileSkiff counts each process once and excludes other apps you launch from it. The three modules still run in separate processes. On a normal launch, Windows Task Manager can group them under **FileSkiff (3)** when all three are running. Closing the last file window leaves the tray service and any enabled desktop or folder monitoring features running.

## Drag between windows and check broken shortcuts

**Drag files to another app.** Even with FileSkiff maximized, you can drop files, folders or a mix of both onto a floating window above it. Wait for the receiving app to indicate it accepts the drop, then release the mouse. Press **Esc** to cancel. FileSkiff offers other apps a copy, keeps the originals in place and leaves the clipboard untouched. Between FileSkiff panes, hold **Shift** to move items as before.

**Check a missing shortcut target.** When you open a `.lnk` file and Windows cannot locate the target at its original path or track it to a new location, FileSkiff shows the original path. **Keep** is the default. Closing the prompt also keeps the shortcut. Use **Properties** to inspect it. **Move to Recycle Bin** applies only to that `.lnk` file. FileSkiff checks again and keeps the shortcut if it has changed or the target has reappeared.

This prompt requires both paths to be on fixed local drives and the target to be verifiably missing. Previewing a shortcut never triggers it. FileSkiff skips the cleanup suggestion for network locations, removable drives, special Windows links and access errors.

## Navigate and arrange folders

**Jump to a name.** Click the file list and type `am` to select `Amber` while keeping the full list visible. Press `a` repeatedly to cycle through `Alpha`, `Amber` and `Atlas`.

**Narrow the list.** Press **Ctrl+K** to filter the current folder. **Esc** clears the filter and returns focus to the list. **Ctrl+F** searches the local index.

| Task | How |
| --- | --- |
| Go back or up | **Backspace** returns to the last location. **Alt+↑** opens the parent folder. **Alt+↓** lets you pick a location from your history. |
| Organize tabs and favorites | Drag tabs or sidebar favorites to reorder them. Middle-click a favorite, drive or folder in the address bar to open it in a new tab. |
| Select several items | **Ctrl+arrow keys** move focus without changing the selection. **Ctrl+Space** toggles the focused item. **Alt+S** adds the selection to the shelf. |
| Adjust the view | Hold **Ctrl** and scroll over the file list to switch between five views. Drag the divider for the sidebar, preview, dual panes or shelf to adjust its width. Double-click a divider to reset it. Widths apply to the current window. |
| Rename one file | For `report.pdf`, **F2** selects `report`. Each additional press cycles through `pdf`, the full name and `report`. **Esc** cancels. |

## Mouse navigation on Windows

With the pointer over the file list, press the **Back** side button (X1) to return to the previous location and restore your selection. Press **Forward** (X2) to revisit the folder you just left.

- In dual-pane view, move the pointer over either pane and press a side button. Only that pane navigates. Each tab keeps its own history.
- The same buttons work in FileSkiff’s Open, Save As and Select Folder dialogs. They leave the folder in place during a drag, a Space preview or an overwrite prompt.
- Changing keyboard shortcuts leaves the side buttons unchanged. If they don’t respond, check their assignments in your mouse software.

## Customize keyboard shortcuts

Press **F10**, open **Settings → Keyboard shortcuts**, and search for **New tab** or `Ctrl+T`. Click **＋** at the end of the row and press another key combination to add it alongside the existing shortcut. Recording and conflict messages appear in the same row. Press **Esc** to cancel.

![Keyboard shortcuts with a search field, current bindings and a button to add another shortcut for each editable command](docs/screenshots/en-shortcuts-95.png)

- Click an existing shortcut to replace it. Click its **×** to remove just that shortcut. If another command already uses the key, FileSkiff names the command and leaves both bindings unchanged.
- Use the reset icon beside a command to restore its defaults, or choose **Reset all** and confirm to restore every shortcut.
- Hover over a toolbar button to see what it does and which shortcuts currently apply. Tooltips reflect your changes. This guide uses the default keys.

## General settings and permissions

Under **Settings → General**, use the drop-down menus to choose a language and the window state on startup. Window placement works independently of **Restore tabs on startup**.

- **Remember last window state** (default) restores the main window’s size, position and maximized state. If you close it while minimized, it reopens as it was before you minimized it.
- **Maximized** opens each new main window maximized.
- **Default size, centered** opens the main window at its default size in the center of the work area.

FileSkiff explains why system and background settings may be read-only. If it’s running as administrator, exit FileSkiff and double-click the EXE in File Explorer to reopen it normally. If the permission check fails, FileSkiff shows the Windows error code. Click **Refresh status** to try again.

## Folder sizes

When you open a local directory, FileSkiff draws the list first and measures visible folders in the background. Sort by **Size** to include folders outside the viewport. Select multiple items to see their total in the status bar. The preview pane shows when a folder was measured. FileSkiff caches complete results for up to ten minutes. Press **F5** to refresh after edits deeper in a folder tree.

| Size | Meaning |
| --- | --- |
| `0 B` | The measured files total zero bytes |
| `…` | Queued or in progress |
| `≥ 100 MB` | At least 100 MB counted, with some items still unaccounted for |
| `—` | No reliable measurement available |

Totals use logical file lengths, including hidden files. Disk space actually used can differ. FileSkiff skips junctions, inaccessible entries and items that would need a cloud download. It does not automatically walk network drives.

## Everyday tasks

| Task | How |
| --- | --- |
| Find files | **Ctrl+F** searches the local index. **Ctrl+Enter** reveals a result and **Alt+Left** returns to the search. The first index takes time to build. On supported NTFS volumes, FileSkiff can use filesystem metadata and the USN journal. |
| Preview | **F8** toggles the preview pane. Press **Space** for a larger view, **Left / Right** to browse and **Esc** to return. Select multiple files to limit browsing to the selection. |
| Organize | **F9** toggles dual panes. **F6** switches sides. **F3** opens the shelf, which holds references to files. Dragging between panes copies by default. Hold **Shift** to move. |
| Change views | **F7** cycles through five layouts. Click **Type** to sort by extension and click again to reverse the order. |
| Rename or unpack a folder | Select several items and press **F2** to review a batch rename. The folder context menu can move a folder’s contents up one level and remove the empty folder. |
| Manage operations | **F12** opens the task queue for copies, moves and archive jobs. In File history, review failed copy items and choose which to retry. |
| Compare folders | Open two directories and choose **LAN transfer → Compare folders**. Review differences, select entries and preview the plan before confirming changes. |

### Previews and archives

- Press **R** to rotate the image preview. For editable text, press **Ctrl+E** to edit and **Ctrl+S** to save. If another program changes the file, FileSkiff keeps your draft and stops the overwrite.
- Preview PDF, DOCX, XLSX and PPTX files. Complex Office layouts may differ from the original. Legacy DOC, XLS and PPT files have limited support. Audio and video playback depends on installed Windows codecs.
- Create ZIP or 7z archives. Double-click a supported archive, press **Space** to inspect an entry or extract selected items. Entry previews are limited to 24 MiB. Extract audio or video before playing it. FileSkiff can remember verified ZIP and 7z passwords locally. Reading unencrypted RAR archives depends on Windows components. Encrypted RAR requires another tool.

## FileSkiff Desktop

Enable **Settings → FileSkiff Desktop**, right-click an empty area of the desktop and choose **Map folder**. Use **+** to add a tab. While dragging files, hover over a tab to switch folders. On the desktop, dragging between folders moves on the same volume and copies across volumes. Hold **Ctrl** to copy or **Shift** to move.

Mapped folders show real files. Closing a tab removes its mapping. Renaming or deleting an item changes the original. Double-click empty space to hide or show desktop icons and widgets. After choosing **Restore Windows desktop**, right-click the desktop or tray icon and select **Restore FileSkiff desktop** to return. On Windows 11, look under **Show more options**.

## Working with other apps

### Compatibility mode and Win+E

- **File Explorer handoff (compatibility mode).** If an app starts File Explorer explicitly, this option can move a newly opened folder into FileSkiff. Explorer may appear briefly. FileSkiff verifies the folder, selection and foreground window before closing that new Explorer window. Existing windows and their tabs stay open.
- **Win+E and the File Explorer icon.** Use Win+E alone or choose **Include the icon** to bring up FileSkiff when Explorer opens a new Home or This PC window. Clicking an existing taskbar window still restores it. Quitting FileSkiff from the tray stops compatibility mode and the Win+E integration. The direct folder setting stays in effect.

### More integrations

- **Open and Save dialogs.** Turn on **Choose with FileSkiff** under **Settings → Integration** to use FileSkiff in supported Windows dialogs. Check the receiving app before confirming. A website may begin uploading immediately. **Esc** cancels the selection and **F12** returns to the Windows dialog. Custom or elevated dialogs may not work.
- **LAN transfers.** Choose **LAN transfer** at the top right. For PC-to-PC transfers, start receiving on the destination PC and review the incoming files before accepting. Android transfers can use [Quicker Link](https://github.com/shuimowang/QuickerLink/releases) or your own Quicker actions.
- **Quicker.** The optional [FileSkiff action](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461) shows the download size on first use in Quicker V2, then downloads and verifies the executable.
- **Privacy.** Local apps running under the same Windows account and sign-in session can query folder paths, tabs and selections through the read-only window interface. Check for private paths before sharing logs.

### Command line

Enable **Add fileskiff to your PATH** in Integration and open a new terminal. The selection command below reveals `notepad.exe` without launching it.

```powershell
fileskiff --help select
fileskiff --open "C:\Windows" --reuse
fileskiff --archive "D:\Downloads\sample.zip"
fileskiff --select "C:\Windows\notepad.exe" --reuse --wait-ready --timeout-ms 5000 --json --no-dialog
fileskiff --query active --json
```

Check both the exit code and `ok`. If a timeout returns `safeToRetry=false`, the original request may still complete. Avoid automatic retries in that case. See the [CLI reference in Chinese](docs/cli.zh-CN.md) and the [Rust](examples/reveal.rs), [C#](docs/examples/Reveal.cs) and [PowerShell](docs/examples/Reveal.ps1) examples.

## Updates, local data and removal

Closing the last window leaves FileSkiff in the tray so monitoring can continue. Right-click the tray icon and choose **Exit FileSkiff** to quit. Standalone users can check for updates under **Settings → About**. If you launch through Quicker, update the action. Settings and the local index live under `%LOCALAPPDATA%\QingyuExplorer\Rust`. Open **Settings → Cleanup & uninstall** to review what to keep before removing FileSkiff.

## Build from source

On Windows x64, install [stable Rust with the MSVC toolchain](https://rustup.rs/), the Visual Studio Build Tools **Desktop development with C++** workload and the Windows SDK. Run these commands in Developer PowerShell.

```powershell
git clone --branch v2.0.0-preview.105 https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

Alternatively, `cargo build --release --locked` produces `target\release\fileskiff.exe`. Some integration tests require special fixtures and are ignored by default. After changing translations, run `tools/check_locales.py` with Python 3.

## License

[GNU GPL version 3 only](LICENSE) · [Third-party licenses and notices](THIRD-PARTY-NOTICES.txt)
