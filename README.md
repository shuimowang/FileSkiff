# FileSkiff · 青屿

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

[Download for Windows x64 · 2.0.0-preview.64 · 12.47 MiB](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.64/FileSkiff.exe) · [Release notes and checksums](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.64)

FileSkiff is a Windows file manager built with Rust. **Double-click `FileSkiff.exe` to get started.** Search local drives, preview files, work with archives, monitor folders and send files between Windows PCs from one app.

**2.0.0-preview.64 · FileSkiff desktop**　Turn on **Settings → System integration → FileSkiff desktop** to organize folders in tabs over your existing wallpaper. It’s off by default. Your personal and public Desktop files appear together. Shortcuts on the desktop and in mapped folders now show the app icon without the arrow overlay.

![Three folder tabs with live counts and eight shortcuts. The demo uses sample files and a simulated wallpaper.](docs/screenshots/desktop-mappings.png)

- **Map a folder.** Right-click an empty spot on the desktop and choose **Map folder**. Repeat to create a separate window, or use **+** to add a tab. With one folder mapped, **… → Show subfolders as tabs** opens each immediate subfolder in its own tab, up to 24.
- **Drag between tabs.** Drag one or more files between the desktop and a mapped folder in either direction. Drop directly on a tab to use its folder. To reach a subfolder, hover over the tab for about half a second until it opens, then keep dragging. Press **Esc** to cancel.
- **Move or copy.** When dragging between folders on the FileSkiff desktop, files move within a volume and copy across volumes by default. Files dragged in from other apps are copied by default. Hold **Ctrl** when you drop to copy, or **Shift** to move.
- **Find and preview.** Press **Ctrl+F** in a mapped window to search across its tabs. Select a file on the desktop or in a mapped folder and press **Space** to preview it. Use **← / →** to browse, then press **Space** or **Esc** to close the preview and keep your selection.
- **Recycle Bin.** Drag files to the desktop bin. Double-click it to view or restore files in FileSkiff. Right-click and choose **Empty Recycle Bin** to see the item count before you confirm. **Confirming permanently deletes those items from the Windows Recycle Bin, including files discarded by other apps.**
- **Adjust the layout.** Drag tabs to reorder them. Counts update as folders change. Use **Layout and appearance** to adjust icon size and background opacity. Closing a tab leaves your files in place. Renaming or deleting an item affects the original.
- **Open a folder.** Double-click a folder icon on the desktop to open it in a maximized FileSkiff window. FileSkiff reuses an existing window when possible. When memory allows, it can prepare one empty window in the background to speed up the next open.
- **See your wallpaper.** Double-click an empty spot to hide all icons and desktop windows. Double-click again to bring them back. Choose **Restore Windows desktop** from the tray menu to turn off the feature. Layouts stay on this PC in `%LOCALAPPDATA%\QingyuExplorer\Rust\desktop.json`.

The separate quick panel and its global shortcut have been removed. The optional **Win+E** shortcut still opens FileSkiff.

**File dialog tools**　When attaching a file, you can jump straight to a folder you already have open in FileSkiff. Turn on [File dialog tools](#pick-files-with-fileskiff) under **Settings → System integration**. This feature is off by default.

- In a supported Windows dialog, press **Ctrl+G** to jump to the current FileSkiff folder. Press **Ctrl+Shift+O** to search, preview and pick a file in FileSkiff.
- We tested both shortcuts in Chrome’s ZIP upload dialog. FileSkiff kept the `*.zip` filter and filled in the full path. Click **Open** in Chrome to confirm. Canceling the picker leaves the original file name intact.
- Press **Ctrl+Shift+S** to open the [file shelf](#file-shelf) on the right. Browse other folders on the left as you collect items. All windows share the shelf, and it survives restarts.

![FileSkiff’s file picker showing the ZIP filter and the selected file name](docs/screenshots/en-picker.png)

**Sidebar shortcuts** give you quick access to **Desktop**, **Downloads** and **Documents** in the first row and **Recent**, **Shelf** and **Bin** in the second. Your saved favorites and drives keep their order below.

- **Recent** opens in the current tab. Search by name or path across the last **100 items** opened in FileSkiff. This history stays on your PC across restarts. Turn off **Keep recent items**, remove individual entries or clear the history without touching the files. **Downloads** lists files in your Downloads folder by modification time, independently of this history.
- **Shelf** shows the item count on its badge. Drag files onto the icon to add them. Drag checked items back to the left pane to copy them, or hold **Shift** while dragging to move the originals after confirmation.
- **Bin** opens the Windows Recycle Bin in the current tab. Search by name or original folder, sort by deletion date or size, and restore one or more items. FileSkiff skips name conflicts. Press `Alt+Left` or `Esc` in Recent or Bin to return to your folder with the same selection and scroll position.

![Recent items grouped by day with names, locations and quick actions](docs/screenshots/en-recent.png)

![Recycle Bin in a FileSkiff tab with original locations, deletion dates and sizes](docs/screenshots/en-bin.png)

**Permanent deletion cannot be undone.** Emptying the bin requires confirmation and only affects the items listed when you were asked. New arrivals stay in the bin. FileSkiff loads up to 5,000 items and disables emptying while a filter is active or the list is incomplete. Minimize the progress dialog to follow the operation above the list. The results show how many items were deleted and which failed.

**FileSkiff stays in the system tray when you close the last window.** Folder monitoring continues until you choose **Exit FileSkiff** from the tray menu. To bring FileSkiff back from another app, enable **Settings → System integration → Use Win+E to open FileSkiff**. This replaces the previous custom global shortcut. In-app shortcuts remain configurable.

**Keyboard shortcuts**　Press `Ctrl+Shift+P` in FileSkiff to open **Settings → Keyboard shortcuts**. Search by command name or key and customize any of the 46 in-app commands. Click a binding or **Not set**, then press a new key combination.

- **Language and startup**　The language defaults to **Follow system**. Press `Ctrl+,` and open **General** to enable **Start when I sign in to Windows**. This option is off by default. When enabled, FileSkiff starts in the background and resumes active monitoring rules without opening a window.
- **Paths and drive space**　Focusing the address bar selects the full path. Press `Ctrl+L` or `Alt+D`, then `Ctrl+C` to copy it. A thin bar under each drive in the sidebar shows the percentage of space used.

**Built-in command help**　Browse **41 topics and 56 examples**. Open **Settings → System integration → Command help** and search by command name, keyword or error code. Try `select` and click `--select` to see its usage, related options and results. Each example has its own copy button. Viewing and copying examples requires no `PATH` setup and never runs a command.

![Built-in command help with searchable commands, usage details and a copy button for each example](docs/screenshots/en-command-help.png)

Use `--reuse` to find an existing tab and `--wait-ready` to confirm the selection. [CLI reference and working examples](docs/cli.zh-CN.md)

**Shortcut previews**　Select a Windows shortcut (`.lnk`) and use the preview pane or press **Space**. Click the folder with a magnifying glass next to **Target** to select the item in a new tab without launching it. The folder next to **Start in** opens the working directory. Copy the target path, arguments or description separately.

![Shortcut preview with buttons to locate the target, copy a field and open the working directory](docs/screenshots/en-shortcut.png)

- **Images** — Copy the image with its current rotation and flip applied. Available for fully decodable local images up to 16 million pixels and 16,384 pixels per side.
- **Text** — Find text, toggle word wrap and copy a selection or the full text. When the button says **Copy preview text**, it copies only the loaded portion.
- **Folders and archives** — Copy the names listed in the preview. In folders, filter and locate items within the first 40 entries in the pane or 250 in Quick Look.
- **Audio and video** — Skip 10 seconds either way, adjust speed, copy a timestamp or loop playback. Looping is unavailable for clips transcoded in segments.

FileSkiff lets [Quicker read the current folder and selection](#connect-fileskiff-to-quicker) without a per-window setup step. **Privacy** — Local read-only queries are available on every launch. Other apps running under your Windows account in the same sign-in session can also query FileSkiff for the current folder, selected paths and tabs.

**[Find the running EXE and its version](#find-the-running-exe-and-its-version).** Open FileSkiff from the taskbar, then go to **Settings → Cleanup & uninstall** to see which copy opened.

![FileSkiff showing the version, full executable path and buttons to copy the path or locate the file](docs/screenshots/en-location.png)

**[Taskbar shortcuts after an update](#taskbar-shortcuts-after-an-update).** After updating the action, run it once to open the new version. You can keep using the pinned icon without adding FileSkiff to `PATH`.

**[Compare folders and sync selected items](#compare-folders-and-sync-selected-items).** Open your workspace and a portable drive in **Split** view, then choose **Compare**. Review the differences before copying anything. Files found only at the destination stay there.

![FileSkiff comparing Workspace and Portable drive with three items selected and Keep both enabled](docs/screenshots/en-compare.png)

The two copies of `Reading list.csv` have different dates. **Compare contents** shows that their bytes match, so you can skip that file.

**[Preview Excel and Word files](#preview-excel-and-word-files)** in read-only mode. Select a file and press **Space** to check an order total, find a passage or copy a few cells. FileSkiff can also preview these documents directly inside a ZIP, without starting Office.

![Excel preview showing cell G6, the saved order total and its formula](docs/screenshots/en-excel.png)

In this order sheet, enter `G6` in the address box and press **Enter**. The formula bar shows `=E6*F6` and the grid shows the saved total of **$1,488.00**. Switch sheets using the tabs along the bottom.

- **[Read and search PDFs](#read-and-search-pdfs).** Scroll between pages, find a phrase with **Ctrl+F** or select a passage in **Page text**.

- **Drop files back into their folder safely.** A slight drag back to the same folder leaves the files in place. Hold **Ctrl** while dropping to make a copy.
- **[Crop and resize a local image](#crop-and-resize).** Press **Space**, then **C**. Frame the subject, set the output size and save a separate PNG.

- **[Recover interrupted copies](#recover-interrupted-copies).** Reopen FileSkiff, choose **Interrupted copies** in the status bar and review the destination before retrying. Completed files stay in place. Nothing copies automatically at startup.

- **Browse previews faster.** Press **Space** and hold **←** or **→**. Quick Look follows the selection and skips unnecessary decoding as you move. In the preview pane, changes to unrelated files in the folder no longer reset your place in a text document.
- **Keep your Explorer menu after a Quicker update.** If you enabled **Open in FileSkiff**, FileSkiff can update verified menu entries to point to the new EXE. [How menu updates work](#quicker-and-windows-explorer)
- **Search even if you mistype a name.** In the file list, press **Ctrl+F** and try `Summry`. You can also [filter by type, size and date](#file-history-and-search) without entering a name.

[Connect to Quicker](#connect-fileskiff-to-quicker) · [Running EXE](#find-the-running-exe-and-its-version) · [Taskbar](#taskbar-shortcuts-after-an-update) · [Compare folders](#compare-folders-and-sync-selected-items) · [Get started](#get-started) · [Excel and Word](#preview-excel-and-word-files) · [PDF reader](#read-and-search-pdfs) · [Crop and resize](#crop-and-resize) · [Copy recovery](#recover-interrupted-copies) · [Search](#file-history-and-search) · [Folder navigation](#organize-files-side-by-side) · [File shelf](#file-shelf) · [Previews and archives](#previews-archives-and-local-data) · [LAN transfers](#lan-transfers) · [System integration](#system-integration-and-launch-arguments) · [Cleanup and uninstall](#cleanup-and-uninstall)

## Get started

1. Download `FileSkiff.exe` from [2.0.0-preview.64](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.64), save it in a folder you plan to keep, and run it as your regular Windows user. The preview build is unsigned. You can check its SHA-256 against `SHA256SUMS.txt` on the release page.
2. Open **Settings → General → Language** to choose 简体中文, English, 繁體中文, 日本語 or 한국어. Select **Follow system** to use the Windows display language when supported. A manual selection takes effect immediately and is saved for future sessions.
3. In the file list, press **Ctrl+F** to search by name. Try `report file:` for files or `report folder:` for folders. FileSkiff builds its own local index in the background and reuses it on subsequent launches. Results appear as indexing progresses. [See search in action](docs/screenshots/en-search.png)

<details>
<summary>Verify the Windows x64 download (12.47 MiB, 13,080,064 bytes)</summary>

From the download folder, run `Get-FileHash .\FileSkiff.exe -Algorithm SHA256` in PowerShell. The SHA-256 for `2.0.0-preview.64` is `810C5A9B868DA33E1270965119B2F1AF74C62584A20F475E05AEA1C07AE6E172`.

</details>

The app targets 64-bit Windows and uses the [Microsoft Edge WebView2 Runtime](https://developer.microsoft.com/microsoft-edge/webview2/) and the [Visual C++ x64 runtime](https://aka.ms/vs/17/release/vc_redist.x64.exe). The interface is bundled into the executable.

To update a standalone copy, use **Settings → About**. Install Quicker only if you want its optional integrations, such as launching FileSkiff from an action, [transferring files to and from Android](#between-a-pc-and-an-android-phone) or running actions when a folder changes.

### Quick setup

On your first regular launch, choose a language and theme. To open the current folder from a terminal, select **Add fileskiff to your PATH**, click **Get started**, then reopen the terminal and run `fileskiff --open .`. **Skip**, **Esc** and **×** leave PATH unchanged. Language and theme changes take effect immediately.

Existing users can open **Settings → General → Quick setup**. Opening a specific folder or file from another app defers setup, so the requested item stays in focus. Use **Settings → System integration** to manage an existing command or resolve a conflict.

![FileSkiff quick setup with the optional PATH checkbox](docs/screenshots/en-welcome.png)

### Folder history and multiple windows

![Jump directly to a folder in the active pane’s history](docs/screenshots/en-visits.png)

- **Return to a folder.** Right-click Back or Forward to pick an entry by folder name and parent path. Middle-click an entry to open it in a new tab. From the file list, **Alt+Down** opens the back list, or the forward list when you cannot go back. **Ctrl+1** through **Ctrl+8** select tabs by position. **Ctrl+9** selects the last tab.
- **Resume browsing.** Each pane remembers scroll anchors, filters and small selections for up to 32 recent visits in memory. Two visits to the same directory can restore different positions. Selections over 64 items or 16,384 total path characters are skipped. Closing the window clears this history.
- **Search in smaller windows.** Filters start collapsed. Searches wait for the input method to finish composing. When there are no results, you can clear the visual filters and keep the search scope and text, including typed operators.
- **Save across windows.** Independent changes to preferences and favorites are merged. When two windows edit the same preference, the last successful write wins. If FileSkiff cannot read your settings file, the window displays a read-only notice and leaves the original file untouched.

### Compare folders and sync selected items

1. In **Split** view, open a different local folder in each pane. Choose **Compare** to match relative paths across subfolders. The scan respects your hidden-file settings. Press **Ctrl+F** in the dialog to filter paths.
2. Quick comparison checks size and modification time. Equal sizes stay **Unchecked** even when the dates match. **Compare contents** reads same-size pairs byte by byte. You can cancel the scan at any time.
3. Choose **L → R** or **R → L** and select files or empty folders. Selections survive paging. The header checkbox selects eligible items across the current filter. Clearing a filter can reveal earlier selections, so check the count before continuing.
4. Choose **Review sync** to check both paths, the direction, the item list and the total size. **Start sync** runs that plan once. There is no automatic schedule. Deleting a file on one side leaves the other copy in place.

| Existing files | What happens at the destination |
| --- | --- |
| **Missing only** (default) | Add missing items and leave existing files alone. |
| **Keep both** | Keep the existing file and give the incoming copy a numbered name. |
| **Update and keep old** | Give the old file a numbered name and put the incoming copy under the original name. |

The last two choices apply to files marked **Different**. FileSkiff rechecks each item before copying. If a file changed or is in use, check its result and compare again. Other items can still finish. Cancelling leaves completed copies and any folders already created in place.

Use separate local NTFS or ReFS folders. Neither may contain the other. Type and case conflicts, reparse points and items that cannot be read safely are blocked. The scan limit is 100,000 entries and the selection limit is 5,000 items. Long paths and deep folder trees can hit limits sooner.

### Preview Excel and Word files

Press **Space** for Quick Look or **Alt+P** for the preview pane. Inside a ZIP, select the document in the archive browser. Click inside the preview before pressing **Ctrl+F** to search the document. In the file list or archive browser, that shortcut searches file names instead.

FileSkiff reads the document in a separate process. It leaves the original untouched, skips macros and external links, and never recalculates formulas. If the workbook changes while you are browsing, reopen the preview.

#### Excel workbooks

Open an **XLSX** or **XLSM** file and use the tabs to switch worksheets. Hidden sheets, rows and columns are omitted. The remaining cells keep their original addresses.

| Task | Controls |
| --- | --- |
| Jump to a cell | Type `G6` or `AB9` in the address box and press **Enter**. **PageUp** and **PageDown** move between batches of 200 rows. |
| Find a value | Press **Ctrl+F**, enter a name or displayed amount and press **Enter**. Search covers the current worksheet’s previewable cells across batches. Click a match to jump to its address. The list shows up to 500 matching cells. |
| Select and copy | Click a cell, drag across a rectangle or extend the selection with **Shift+arrow keys**. **Ctrl+C** copies displayed values, with tabs between columns and line breaks between rows. |
| Adjust a column | Drag the edge of its header. Double-click the edge to reset its width. Each sheet keeps its own column widths while you switch tabs. |

The grid displays the results saved in the workbook. Select a cell to inspect the value or its formula when available. **No cached formula result** means there is no saved value to display. Use Excel to recalculate and save the workbook if you need an up-to-date result.

#### Word documents

![Word preview with the reading club document outline, formatted text and a lighthouse illustration](docs/screenshots/en-word.png)

Open a **DOCX** or **DOCM** file. Choose **Document outline** to jump to a heading. Zoom with **Ctrl+wheel** or **+** and **−**, and press **0** to reset. Select a passage and press **Ctrl+C**, or choose **Copy document text** to copy the previewed text.

**Ctrl+F** finds text in paragraphs and table cells, including phrases that span different text styles. With the find bar open, **Enter** or **F3** moves forward and **Shift+Enter** or **Shift+F3** moves back. **Esc** closes the bar.

#### Office preview limits

- Local files can be up to **48 MiB**. Inside an archive the limit is **24 MiB per entry**. Use a compatible desktop app for legacy DOC and XLS files or password-protected documents.
- Excel previews cover the first **128 columns (A–DX)**. Complex number formats may fall back to the stored value. Charts, conditional formatting and some merged cells may differ from Excel. Large worksheets or very long cell contents may be truncated.
- Word reflows the text for reading. It supports headings, lists, tables, common styles and some embedded PNG and JPEG images. Images inside tables, equations, special glyphs and complex layouts may be omitted. The main document XML is limited to **12 MiB**, with up to **512 KiB of UTF-8 text** and **4,096 content blocks** in the preview. Find highlights up to 1,000 matches in the displayed content.

### Read and search PDFs

![FileSkiff PDF reader with continuous pages and matching text in the search results](docs/screenshots/en-pdf-reader.png)

Select a local PDF and press **Space** for Quick Look, or press **Alt+P** and click a page in the preview pane. Scroll across page boundaries with the mouse wheel. FileSkiff loads nearby pages as you read and remembers the position of the last 32 documents in this window. The pane and Quick Look share the current page and keep separate zoom settings. Closing the window clears those positions.

| Task | Controls |
| --- | --- |
| Go to a page | Type a page number and press **Enter**. **PageUp** and **PageDown** move one page. **Home** and **End** jump to the first and last pages. |
| Zoom | Use **Ctrl+wheel** to zoom around the pointer. **0** fits the page and **1** shows actual size. Choose **Fit width** to fill the pane. |
| Adjust the view | **R** and **Shift+R** rotate, **H** flips horizontally and **F** expands Quick Look. These adjustments leave the PDF unchanged. |
| Find text | Press **Ctrl+F**, enter up to 128 characters and press **Enter**. Click a result or use **F3** and **Shift+F3** while the search bar is open to move between matching pages. |
| Copy text | Choose **Page text**, select a passage and press **Ctrl+C**, or choose **Copy page text**. Text selection is available in this panel. |

**Where matches appear.** FileSkiff groups matches by page and highlights the search term in the result snippets. Selecting a result takes you to the page. The list shows up to 500 matching pages, with counts for the entire document. FileSkiff checks that the source still matches the preview before a new search or page text request.

**Keyboard focus.** While the PDF reader has focus, navigation keys act on the document and file shortcuts such as **Delete**, **F2** and **Ctrl+X** leave the selected file alone. Press **Esc** to dismiss the search or text panel. From the side pane, press **Esc** again to return to the file list.

**Supported documents.** Local PDF previews support files up to **64 MiB**. PDFs inside archives use the existing page controls. Extract the PDF to use continuous reading and text search. Text features require a working Windows PDF filter and a readable text layer. FileSkiff checks how the filter handles a blank page and verifies the document’s page count before showing matches. If the page mapping cannot be verified, open the PDF in its default app. FileSkiff does not perform OCR. The reading order of columns and complex layouts can vary.

Text extraction supports up to **10,000 pages**, **1,048,576 UTF-16 code units per page** and **8,388,608 in total**.

### Picture tools and file safety

![Image preview with zoom, rotation, background and export controls](docs/screenshots/en-picture.png)

Press **Space** for Quick Look or **Alt+P** for the preview pane. Rotate, mirror, zoom or pan without editing the source. JPEGs respect EXIF orientation. View adjustments stay in the current window.

| In Quick Look | Shortcut or gesture |
| --- | --- |
| Rotate 90° clockwise or counterclockwise | **R** or **Shift+R** |
| Mirror horizontally or cycle backgrounds | **H** or **B** |
| Zoom or pan | Scroll over a point to zoom there, then drag. **+** and **−** also zoom. |
| Actual pixels or fit | **1** or **0**. Double-click to toggle or click the percentage for actual pixels. |
| Expand the viewer, previous item, next item | **F**, **←**, **→** |
| Crop and resize a local picture | **C** |

### Crop and resize

![Crop and resize a local picture in FileSkiff, with controls for the selection and output size](docs/screenshots/en-crop.png)

For a square profile picture, choose **1:1**, frame the subject and enter **512** for the output width. With the aspect ratio locked, **Ctrl+S** lets you choose a folder and save a 512 × 512 PNG.

Choose **Crop and resize** in the preview pane or Quick Look. If you need to rotate or mirror the image, do that first. The editor uses the orientation you see, with **X** and **Y** measured in original pixels from the top left.

1. **Frame the subject.** Drag to draw a box, drag its edges or corners to resize it, or type exact coordinates and dimensions. Choose **Free crop**, **Original ratio** or a preset such as **16:9** or **9:16**. With the box focused, arrow keys move it one pixel at a time. Hold **Shift** to move it ten pixels.
2. **Set the output size.** Keep the whole image selected to resize without cropping. Choose **25%**, **50%** or **100%** of the selected area’s width and height, or enter exact pixel dimensions. The aspect ratio is locked by default. Unlock it to set both dimensions independently.
3. **Save a copy.** Use **Ctrl+Z** and **Ctrl+Y** to undo or redo edits in the dialog. Choose **Save copy** or press **Ctrl+S**, then pick a folder. If the source changed, reopen the preview before exporting.

The editor crops the full-resolution image before resizing. The **Save copy** button on the preview toolbar exports the entire rotated or mirrored frame. Both routes create a new PNG, preserve transparency and omit the original photo metadata. FileSkiff adds a number when a name is taken. Zoom, pan and the preview background only affect the display.

Editing supports local images decoded by Windows Imaging Component. The source and output must each fit within **16 million pixels** and **16,384 pixels per side**. Larger images, archive members and PDF pages can be viewed at preview resolution without these editing tools.

### When a file is in use

Successful deletions go straight to the Recycle Bin. If a batch only partly succeeds, FileSkiff lists the remaining items and tries to identify the app, process ID and window that may be using each file.

1. Save your work and verify the file and window. Choose **Release lock**, then **Ask window to close**. Closing that window may affect other documents in the app.
2. Respond to any save prompt. The app can cancel the request. Choose **Refresh** to check for remaining holders.
3. Once the lock is released, choose **Retry**. FileSkiff verifies the original item before retrying. Select it again if it was replaced.

![Confirm the app and window before requesting closure, shown in Simplified Chinese](docs/screenshots/zh-recycle.png)

This option is available only for verified local desktop apps with one identifiable window. Handle services, system processes, ambiguous windows or permission issues manually. FileSkiff does not force-quit processes, forcibly close handles or fall back to permanent deletion.

**Ctrl+Shift+T** can restore the recently closed tab's folders, filter, scroll position and small selection. Text previews reject saves after another app modifies or replaces the source. You can still lose unsaved edits if FileSkiff closes unexpectedly.

## Recover interrupted copies

![Review unfinished files and choose which ones to retry after reopening FileSkiff](docs/screenshots/en-recovery.png)

If one file is in use, FileSkiff keeps copying the other files in a supported batch. When the batch finishes, open **History** in the status bar. After an unexpected exit, reopen FileSkiff and look for **Interrupted copies** in the same place.

1. Choose **Review incomplete items**. Check the destination, source paths and reasons. **Saved for restart** means you can return to this list later. Resolve items marked **This session only** before closing the window.
2. Release any file in use, then choose **Refresh**. Use **Retry** for one file or check the ones you want and choose **Retry selected**. Each file starts from the beginning. FileSkiff skips confirmed successes and adds a number if a name is taken.
3. If a source changed or the destination folder was replaced, check the files and make a new selection. If FileSkiff cannot tell whether the final rename succeeded, it blocks that retry. Check the destination for an existing copy first.

Only one window can handle a saved batch at a time. To switch windows, close the first one and reopen **History** in the other. **Dismiss recovery** removes one saved record. **Clear history** also removes the other recovery records and undo steps in that window. Both keep your source files and completed copies.

### What can be recovered

- **Local NTFS copies.** Every source must be a verifiable regular file on local NTFS and the destination must also be on local NTFS. FileSkiff writes a temporary file in the destination and gives it its final name only once complete. You can track progress and cancel. If you cancel the initial copy, finished files stay in place and FileSkiff will not offer to recover the batch at startup. An abrupt exit may leave a `.partial` file.
- **Saved batches.** Restart recovery requires a locally saved list of at most **500 files**. The list itself must fit in **1 MiB**, regardless of how large the files are. The record stores paths, file identifiers and progress. It is encrypted for the current Windows user. Items beyond the recording limit need to be selected again at the source.
- **Windows file operations.** Folders, network paths, moves, encrypted files and other special cases use Windows file operations and do not get a FileSkiff recovery record. FileSkiff’s own copies do not add an undo step to Explorer.

## Check for updates

Open **Settings → About** to see the running version, open or copy the GitHub address, and check for updates. Preview builds check both stable and preview releases. [See the About screen](docs/screenshots/en-about.png)

- **Standalone EXE** — Choose **Download and update** to install a newer build in place. FileSkiff checks the size and SHA-256 against the GitHub release before replacing the EXE. Close and reopen it to finish. If you use preview.11 or earlier, download the new EXE from Releases once.
- **Quicker** — Update the [FileSkiff action](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461) from its share page when prompted. The action opens a maximized window on both first launch and subsequent launches.

Double-clicking the EXE opens a normal window. For a maximized shortcut, add `--maximized` after the executable path. You can also supply a folder, for example `FileSkiff.exe --maximized "D:\Work files"`.

### Find the running EXE and its version

Open FileSkiff from its pinned taskbar icon and go to **Settings → Cleanup & uninstall**. The shortcut can keep pointing to the same launcher across Quicker updates. This screen shows the version and full path of the main EXE running the current window.

- Choose **Copy path** to copy the full path to the clipboard.
- Choose **Open file location** to open the containing folder with that EXE selected.

If a window from before the update is still open, run the updated Quicker action once. Compare the version and path in each window to tell the two copies apart.

### Taskbar shortcuts after an update

Right-click the running FileSkiff icon and choose **Pin to taskbar**. You can leave `PATH` unchanged.

- **Quicker** — Run the updated action once. FileSkiff uses a separate graphical launcher at a fixed path to open the version you just installed. It can also update existing taskbar, desktop and Start menu shortcuts after verifying that they point to the same action and use a standard name and launch options. Custom shortcuts stay as they are.
- **Standalone EXE** — The built-in updater replaces the EXE in place, so the shortcut can keep its original path.

If Windows remembers an older target and the pin still opens the previous version, unpin it and close the old window. Run the updated Quicker action, check the version in **Settings → About**, then right-click the new window’s taskbar icon and pin it again.

## Cleanup and uninstall

![Cleanup and uninstall settings](docs/screenshots/en-maintenance.png)

- **Portable updates** replace the executable in place. The next launch removes the verified previous copy. You control any additional copies downloaded manually.
- **Quicker updates** check older builds in the same action folder after startup. FileSkiff checks file identity, version and SHA-256, skipping busy, referenced or unverified items. You can also review and select older builds here. Use the stable `fileskiff` command in scripts. FileSkiff cannot detect every external script or custom shortcut.
- **To uninstall**, save your work, finish transfers and close other FileSkiff windows. Go to **Settings → Cleanup & uninstall**, or run `FileSkiff.exe --uninstall`. Review the executable path, integrations and data before the final confirmation.

- **Uninstall and keep preferences** removes the current EXE, recognized indexes and caches. Your settings and saved copy recovery records remain available if you reinstall.
- **Remove app and data** also permanently deletes this Windows user’s FileSkiff preferences, favorites, recent history, monitoring rules, verified copy recovery records and saved archive passwords. This affects other copies that share the same profile. Review any unfinished copies first.

Both options remove verified command and Explorer menu registrations for this copy. Shortcut removal is optional. Windows PowerShell verifies the EXE again after exit and moves it to the Recycle Bin. If the helper cannot start, the uninstall stops.

Transfer folders, user documents, unrelated programs and unrecognized data are preserved. Some older application data and WebView files may remain. The Quicker action can download the app again. To stop using it, remove the action and clear any custom file manager commands in Quicker.

## System integration and launch arguments

In **Settings → System integration**, you can configure the Windows context menu and your user PATH independently. Both are optional for Quicker.

### Pick files with FileSkiff

Turn on **Settings → System integration → File dialog tools**. A toolbar appears next to supported Windows Open, Save As and folder selection dialogs. You can disable the toolbar and shortcuts separately or exclude apps by executable name. Custom dialogs and apps running as administrator may be unsupported.

Open the folder containing your ZIP file in FileSkiff, then click the upload button in Chrome. In the Windows dialog, press **Ctrl+G** to jump to that folder or **Ctrl+Shift+O** to choose a file in FileSkiff. FileSkiff waits for the dialog controls to load and keeps its buttons clear of the taskbar.

**FileSkiff fills in one path at a time.** Confirm the choice in the original dialog. For multi-selection across folders, apps can call the standalone picker directly. Use `--pick-file` for files, `--pick-folder` for a folder or `--save-file` for a save location. Each command waits for you to confirm or cancel, then returns JSON. The calling app writes the file. This example lets you select multiple archives from your shelf.

```powershell
fileskiff --pick-file --source shelf --multiple --filter "*.zip;*.7z" --json
```

### System tray, Win+E and quitting FileSkiff

- **Open FileSkiff.** The tray icon appears automatically while FileSkiff is running. Click or double-click it to return to your most recent window or open a new one. Right-click it and choose **Folder monitor** to review changes or edit rules.
- **Use Win+E.** Turn on **Settings → System integration → Use Win+E to open FileSkiff**. This switch is off by default. It works independently of sign-in startup and folder monitoring. Turning it off returns `Win+E` to File Explorer immediately.
- **Quit completely.** Right-click the tray icon and choose **Exit FileSkiff** to close all windows, stop background monitoring and return `Win+E` to File Explorer. If a file operation or transfer is in progress, FileSkiff asks for confirmation.

### Connect FileSkiff to Quicker

1. Open a familiar folder in FileSkiff and select some files. Go to **Settings → System integration** and click **Copy program path** at the top right of **Command examples**.
2. In Quicker settings, search for **接入其他资源管理器** (connect another file manager). Choose **添加程序…** (add program), select the executable from step 1 and click **测试连接** (test connection).
3. Click **验证窗口** (verify window) and switch back to that FileSkiff window **within 5 seconds**. Check the folder and click **保存** (save) in Quicker. To open folders or reveal files in FileSkiff, also select it as your default file manager in Quicker.

When the `fileskiff` command on your user PATH points to this version, FileSkiff offers a stable client path. Otherwise it offers the current EXE. After an update, click **重新检测** (detect again) in Quicker and reselect the program if its path changed. For `accessDenied`, check that both programs run without administrator privileges in the same sign-in session. Use **Settings → Cleanup & uninstall** to verify which EXE owns the window.

### Launch arguments

`fileskiff --select "C:\Windows\notepad.exe" --reuse --wait-ready --timeout-ms 5000 --json --no-dialog`

| Task | Example |
| --- | --- |
| Browse a folder | `FileSkiff.exe --open "D:\Work files"` or `FileSkiff.exe "D:\Work files"` |
| Reveal a file | `FileSkiff.exe --select "D:\Work files\Plan.pdf"` |
| Select a folder in its parent | `FileSkiff.exe --select "D:\Work files"` |
| Use Explorer-style selection | `FileSkiff.exe /select,"D:\Work files\Plan.pdf"` |
| Select multiple items | `FileSkiff.exe --select "D:\Work files\A.txt" "D:\Work files\B.txt"` |
| Open Quick Look | `FileSkiff.exe --preview "D:\Work files\Plan.pdf"` |
| Maximize the window at Downloads | `FileSkiff.exe --maximized shell:Downloads` |

The default is a new window. Use `--reuse` to prefer an existing tab or `--new-tab` to add one. Items sharing a parent are selected together. Different directories open in separate tabs, up to 24. A bare file path selects the item without executing it. Hidden targets are revealed in the current pane only. FileSkiff understands `/n` and `/e` prefixes and common filesystem aliases such as `shell:Desktop` and `shell:Downloads`. Use **Bin** in the sidebar to browse the Recycle Bin. Keep using Explorer for command lines that target virtual Shell folders such as This PC or the Recycle Bin, or rely on `/root` restrictions.

In **System integration**, click a command example to see its details or use the icon on the right to copy it. To run the short `fileskiff` command, add it to your user `PATH` and reopen your terminal.

![Expanded command examples in System integration, including window queries and fileskiff --help](docs/screenshots/en-integration.png)

`fileskiff --help` groups commands by task in your chosen app language. Try `fileskiff --help select` to see how to locate a file.

Run `fileskiff --help reuse` to check how FileSkiff picks a tab and which options conflict. Use `fileskiff --help errors` to look up an exit code, its JSON error name and what it means.

### Quicker and Windows Explorer

To customize how Quicker opens folders and reveals files, enable FileSkiff’s user PATH option, then quit and reopen Quicker. Paste the commands from the table below into [Quicker’s file manager settings](https://docs.getquicker.net/v2/features/settings/#file-managers), keeping the quotes and `%path%` intact. Replace any old version-specific commands once.

| Setting | Example |
| --- | --- |
| Open file location | `fileskiff --select "%path%"` |
| Open folder | `fileskiff --open "%path%"` |

If you cannot restart Quicker yet or PATH is off, click **Copy program path** in **Command examples**. Enclose the copied path in double quotes and use it in place of `fileskiff` at the start of each command above. If that path includes a version number, you may need to update it after an upgrade.

The optional Explorer menu applies to the current Windows user and covers folders, folder backgrounds and drives. On Windows 11, check **Show more options**. The default application stays unchanged. Turn off the menu here before deleting the program.

When you launch a verified update through Quicker, FileSkiff checks existing **Open in FileSkiff** entries. Only entries pointing to a verified older build in the same action folder qualify. It updates the command and icon while keeping each label’s language. It leaves disabled, customized and unrelated entries alone. If you moved a standalone EXE or the menu still points to an older copy, check **Settings → System integration** and choose **Update menu** or **Repair menu** as appropriate.

### Run fileskiff from a terminal

Turn on **Settings → System integration → Add fileskiff to your PATH**. Restart your terminal and, if necessary, its parent application (for example, an editor or Windows Terminal).

```powershell
fileskiff --version
fileskiff --open "D:\Work files"
fileskiff --select "D:\Work files\Plan.pdf"
fileskiff --preview "D:\Work files\Plan.pdf"
```

The optional command uses a dedicated folder, `%LOCALAPPDATA%\QingyuExplorer\Commands`, appended to the current user’s PATH. On the first launch of a new version from the same Quicker action, FileSkiff updates the managed launcher and its target. Older builds cannot revert it. In-place updates of standalone builds also preserve the command. After moving the EXE or switching installations, choose **Repair command** or **Use this version**. To check for name conflicts, run `Get-Command fileskiff -All` in PowerShell.

### Read a window snapshot

Read-only queries are available for every open window, including after a restart. Even without Quicker installed, local programs running under the same Windows account in the same sign-in session can use FileSkiff to read the current folder, selected paths and tabs. The window handle expires when the window closes.

`--query active` prefers the foreground FileSkiff window. When you switch back to your terminal, it can return the most recently used visible FileSkiff window, even if minimized. `--active-window` requires FileSkiff in the foreground. Minimized windows never qualify. If no window qualifies, it returns `window_not_found`.

Expand **More commands** to copy `fileskiff --query active --json`. List windows with `fileskiff --list-windows --json` or use an explicit handle with `fileskiff --query 123456 --json`. Each tab reports its path, readiness and selection. Selected response fields are shown below.

```json
{"schema":2,"hwnd":"123456","view":"directory","path":"D:\\Work","selection":["D:\\Work\\A.txt"],"selectionCount":1,"truncated":false,"activeTab":0,"tabs":[{"id":"tab1","path":"D:\\Work","active":true,"ready":true,"selection":["D:\\Work\\A.txt"]}],"pid":5804,"ok":true,"ready":true,"activeTabId":"tab1"}
```

`activeTab` is zero-based. A null `right` means a single pane. In the `search` view, `selection` contains search results while `path` stays at the active directory. If `truncated` is true, only the count is available. Ask the user for a smaller selection before acting. This interface neither changes the active window nor uses the clipboard.

### Optional file manager interface

Use `--open` and `--select` for everyday shortcuts. For structured responses, clients can use the [Quicker file manager v1 draft](https://github.com/QuickerOrg/Quicker2-issues/blob/main/docs/integrations/file-manager-protocol-v1.md). Discover supported operations first. FileSkiff handles each request locally without a Quicker installation.

```text
FileSkiff.exe --quicker-fm describe
FileSkiff.exe --quicker-fm call --request-file "C:\Users\Alice\AppData\Local\Temp\request-9ec1.json"
```

Each line below represents a separate request. Create a new randomly named file in the user's private temporary directory. Write one UTF-8 JSON object without a BOM, close the file and pass its absolute path. Capture stdout and delete the request file after the process exits.

```jsonl
{"version":1,"requestId":"a1","op":"openFolder","args":{"path":"D:\\Work files"}}
{"version":1,"requestId":"a2","op":"reveal","args":{"paths":["D:\\Work files\\Budget & plans.pdf"]}}
{"version":1,"requestId":"a3","op":"context","target":{"hwnd":"123456","pid":4321},"args":{"fields":["location","selection"]}}
```

- Opening a folder or revealing one item starts a new window. An effect of `requested` confirms dispatch only. The UI may still be loading. Avoid automatic retries after a timeout or a lost reply. Use ordinary absolute local drive paths. UNC and long paths are unsupported.
- The v1 L2 `context` operation reads the specified window’s folder and selected paths. Supply the actual decimal top-level window handle and process ID. Only requested fields are returned. Access errors never redirect the query to another window. Search, Recent and Bin report virtual locations. Remote navigation, selection changes and history access are unavailable.
- Each request and response is limited to 256 KiB. An oversized selection returns `tooLarge`. You can still request `location` alone. Check `status` and `error.code` even if the exit code is zero. Discovery and queries never open the GUI.
- If an older `fileskiff` launcher fails to forward protocol output, use **Repair command** under **Settings → System integration** or invoke the new EXE by its absolute path.

## Organize files side by side

FileSkiff keeps long paths readable. Click **…** to open a hidden parent folder or press **Ctrl+L** to see the entire path.

**Switch between sibling folders.** Click the arrow after a folder name in the address bar, type to filter its subfolders and press **Enter** to open a match in the current pane. **Ctrl+Enter**, **Ctrl+click** and middle-click open it in a new tab.

For example, while browsing `D:\Work\March`, click the arrow after **Work** and choose **April**. Click the folder name itself to go up to **Work**. **Esc** closes the list and **Ctrl+L** lets you edit the full path.

![Filter the address bar’s folder list and switch to a sibling folder](docs/screenshots/en-navigation.png)

Open **Split** and press **F6** to change the active pane. Each pane has its own location, selection, sort order and view. Drag tabs to reorder them, or press **Ctrl+Shift+T** to reopen a closed tab.

**Dragging files between folders.** Drop into another folder to copy, or hold **Shift** to move. Dropping an item back into its own folder does nothing, even if the folder is open in both panes. Hold **Ctrl** when you drop to create a copy there. Ordinary copy and paste still work as before.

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

### Folder monitor

To track new downloads, right-click the Downloads folder, choose **Monitor folder…** and select creation events. You can include subfolders and enable Windows notifications. Enabled rules keep running with all windows closed, even when `Win+E` and sign-in startup are off.

Right-click the tray icon and choose **Folder monitor → Activity**. All windows share the latest **500 events** in memory. **Clear log** clears the list for every window. Quitting FileSkiff clears it too. Your saved rules remain available the next time FileSkiff starts.

## File history and search

Click **History** in the status bar for recent copy, move, paste, rename and recycle operations. Each window keeps up to 100 records, prioritizing [saved copies that still need attention](#recover-interrupted-copies). **Ctrl+Z** undoes and **Ctrl+Y** redoes a verified single-item rename or same-volume move, including a cut and paste of one item on that volume.

Copies, recycling, batch renames and cross-volume moves cannot be undone here. If **Ctrl+Z** would skip over a newer operation, FileSkiff opens History for you to check the earlier item. It stops if the destination is occupied or it cannot verify the item or its parent folders. Review any incomplete copies in this window before confirming **Clear history**.

In the file list, press **Ctrl+F**. Choose **All drives** or **Folder + subfolders**, or use the arrow to pick a drive, favorite or folder. All scopes use the local index. FileSkiff flags unindexed locations.

Type `Summry`. If there is no literal match in the current scope, FileSkiff waits about 200 ms before looking for close matches such as `Summary`. These results are labeled and start with nothing selected. Click a spelling suggestion to search again with the same filters.

![A search for Summry suggests Summary and shows three close matches](docs/screenshots/en-match.png)

- **Filename** uses the existing index. The fallback applies to one alphanumeric term of 4–40 characters, including Chinese characters. Numbers alone, quoted phrases and multiple words keep literal matching. The candidate list is bounded.
- **Pinyin** accepts Mandarin spellings and initials such as `qingyu`, `qy` and `gzzj`. FileSkiff builds this optional index on the first pinyin query. It remains available and updated after you switch back.

**Visual filters work with or without a keyword.** Select **Images** and **Videos**, then **Last 7 days** and **≥ 100 MB**. You’ll see pictures or videos at least 100 MB in size, modified in the last seven calendar days including today. A date filter adds a modification date column when there’s room.

Use **Extensions** to include other formats and **Exclude** to skip names containing specific words. A custom date range includes both endpoints. You can set a minimum or a maximum size on its own.

For example, search for “Harbor Market”, select **Images** and **Videos**, choose **Last 7 days**, set a custom range of **2–40 MB** and exclude “Draft”. Leave the search box empty if you don’t remember the name.

![Four Harbor Market photos and videos from the last seven days, sized 2–40 MB, with drafts excluded](docs/screenshots/en-combined-search.png)

Click an active filter again or use × to remove it. **Reset filters** preserves your search text and location. **Folders** pauses file type and size filters until you return to **All** or **Files**. Collapse **Filters** for more room without hiding the active conditions.

Existing query syntax is still supported.

- Type `report file:` to select **Files**. Click **Folders** to find folders containing “report”, or **All** to clear the type filter.
- Use quotes to keep words together, as in `"annual report" folder:`. Switching the type preserves the quoted phrase and other filters.
- Try `report ext:pdf size:>10mb` to find large PDFs. Size filters apply to files, so choose **Files** or **All**. Hover over a size to see the exact byte count.

When a file is written repeatedly, FileSkiff combines notifications for the same path and queues changes separately for each indexed location. If notifications are lost or a queue fills up, FileSkiff schedules a rescan. New results may take time to appear during a large update.

## File shelf

Click **Shelf** in the sidebar or status bar, or press **Ctrl+Shift+S** to show or hide the right-hand shelf. Keep browsing folders and switching tabs on the left. If you started in split view, hiding the shelf restores your previous right pane.

![A folder open on the left and the shelf showing collected files and their source folders on the right](docs/screenshots/en-shelf.png)

1. **Collect.** Drag files or folders from the left pane onto the shelf. The originals stay in place. You can also select items in a folder or search results and press **Alt+S**.
2. **Review.** Press **F6** to switch focus between panes. On the shelf, press **Space** to preview an item. **Show in folder** selects the original in the left pane by default. **Ctrl+C** copies the files to the clipboard. **Delete** removes entries from the shelf only. Clearing the shelf also leaves the originals intact.
3. **Organize.** Drag checked items back to the left pane to copy them to the current folder or drop them onto a subfolder. Hold **Shift** while dragging to move the originals after confirmation. Use **Browse…** to choose a different destination. You can copy or move the batch there, or save it as a ZIP or 7z archive. Archive folders before [sending them to another device](#lan-transfers).

All your windows share one shelf of up to **500 items**, and FileSkiff restores it when you restart the app. FileSkiff supports regular files and folders with verifiable identities on local NTFS or ReFS volumes. Links are unsupported.

Each path appears once. Adding a parent folder groups its contents under it. FileSkiff numbers duplicate names in the destination or archive and checks each source again before use. If a file has changed, review it and choose **Update item** or uncheck it. Folder operations use the contents present at the time.

## LAN transfers

### Between Windows PCs

Run FileSkiff 2.0.0-preview.13 or later on both PCs and connect them to the same local network. This works with the standalone EXE.

1. On the receiving PC, open **Transfer → Receive on PC**, choose a destination and click **Start receiving**. The six-digit code is valid for three minutes.
2. On the sending PC, select files, right-click **Send over LAN…**, choose a nearby receiver and enter the code. If discovery fails, enter the address and port shown on the receiver.
3. The receiver has 90 seconds to check the sender’s IP address, file names and sizes and choose **Accept** or **Decline**. FileSkiff starts transferring files only after approval. It encrypts the direct connection, verifies each file and adds a number to duplicate names to preserve existing files.

Select up to **128 regular local files** per batch. Archive folders first. Closing the panel keeps the transfer running. Exiting FileSkiff stops it. Discovery uses local IPv4 broadcasts. FileSkiff only responds while waiting for a sender. Share the code only with the intended sender.

### Between a PC and an Android phone

Standalone users start with PC transfers. Choose **Set up phone transfers** in the transfer panel, then select Quicker Link for sending or receiving. FileSkiff keeps existing choices for each direction.

Install [Quicker Link for Android](https://github.com/shuimowang/QuickerLink/releases) on your phone. FileSkiff uses its existing pairing and outgoing queue. On the PC, enable secure WebSocket in Quicker, allow other devices to connect and install or update the [Quicker Link action](https://getquicker.net/Sharedaction?code=b02b2732-f087-4e45-416d-08deee3e76ba). For first-time pairing, connect both devices to the same LAN, open **Transfer → Phone → Receive & pair** and scan the code with Quicker Link on Android.

- **PC to phone** — Select files, open **Transfer → Phone** and click **Queue files**. Review the connected devices before confirming in Quicker Link. **Any connected phone can accept the offer.** The queue holds up to **32 files**, each up to **256 MiB**, with file names up to 120 characters.
- **Phone to PC** — Choose **Quicker Link** in the Android share menu. The pairing screen on the PC lets you choose where to save incoming files.

![FileSkiff’s Phone tab with a travel guide, a video and a photo ready to add to Quicker Link](docs/screenshots/en-lan.png)

### Custom phone actions

In **Settings → Phone transfers**, choose Quicker Link, a custom Quicker action or Off for each direction independently. For example, keep the Quicker Link outbox for sending and use your own action to receive files into the current folder.

| Direction | Parameter sent to the custom action |
| --- | --- |
| Send to phone | Absolute paths separated by CRLF, a single path for one file, or a JSON array of path strings. Select up to 128 local files. Split long path lists into smaller batches. |
| Receive from phone | No parameter by default, or the full path of the active folder. The receiving action decides how to use it. |

Paste the local ID, share ID or share link of a trusted action you have installed. Choose the parameter format and save. Click **Run send action** or **Run receive action** to run it. Check the action for delivery status. These choices leave direct PC transfers available.

![Independent send and receive options in phone transfer settings](docs/screenshots/en-transfer-settings.png)

## Previews, archives and local data

FileSkiff limits the number of simultaneous previews. It starts short-lived processes from the same EXE to read files and run Windows decoders. Switching files or closing the preview can stop these jobs. Starting a process can add a short delay for small files. Long text opens in pages, large archive listings load in batches, and complex HTML documents may open as source code.

**APKs and other unsupported file types** show the details already available in the file list. The preview pane skips reading file contents. Press **Space** for a brief notice or **Alt+Enter** for properties. In an archive, FileSkiff shows the name and size of unsupported entries without requesting a content preview.

**Slow previews** — If a standard file preview request takes longer than eight seconds, the preview pane or Quick Look offers **Retry**. Switch to another item or press **Esc** to close Quick Look. Late results are discarded. The eight-second limit applies to the preview read. Archive extraction and media conversion can take longer.

- [Preview images](docs/screenshots/en-preview.png), text, PDFs and [Excel and Word files](#preview-excel-and-word-files). Thumbnails and file icons come from Windows Shell.
- In [Settings → Files & preview](docs/screenshots/en-files.png), control **Show details on hover** and **Autoplay audio and video** separately. Turn autoplay off to start playback manually in the preview pane, Quick Look and archive previews. Playback depends on the codecs available in Windows.
- Create ZIP and 7z archives. Browse ZIP, 7z, TAR, TAR.GZ, TAR.BZ2, TAR.XZ and TAR.ZST. Single-file GZ, BZ2, XZ and ZST streams extract directly to a file. Preview up to 24 MiB per archive entry. FileSkiff can remember verified ZIP and 7z passwords using Windows data protection.
- With the archive file list focused, **Ctrl+F** searches file names and paths across folders. Select a match to preview it or press **Ctrl+Enter** to reveal it in its folder. **Select results** selects matching files across all pages. **Extract selection to…** extracts only those files and preserves the folder structure. [See a PDF preview inside a ZIP](docs/screenshots/en-archive.png)
- **RAR support depends on Windows.** FileSkiff uses the system archive reader for unencrypted RAR files when available. Encrypted RAR files require another archive application.
- Settings and the local search index live under `%LOCALAPPDATA%\QingyuExplorer\Rust`. Search uses NTFS metadata and the USN change journal where accessible, with directory scanning as a fallback.

## Build from source

For translation changes, run `python tools/check_locales.py` from the repository root. This optional check uses the Python standard library. It compares the source templates with the three JSON catalogs for Traditional Chinese, Japanese and Korean and checks placeholders and archive error codes. The build packages the catalogs into the executable. Windows dialogs and messages from other programs can follow the system language.

On Windows x64, install a recent stable [Rust MSVC toolchain](https://rustup.rs/) and Visual Studio Build Tools with **Desktop development with C++** and the Windows SDK. Run these commands in Developer PowerShell.

```powershell
git clone https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

You can also run `cargo build --release --locked` directly. The default Cargo output is `target\release\fileskiff.exe`. The Rust host embeds the HTML, CSS and JavaScript from `ui/`. During the build, `build.rs` automatically compiles `tools/fileskiff_command.rs` and the app embeds the resulting command launcher. The portable download remains a single EXE.

`cargo test --locked` skips some tests by default. These tests require external archive samples, release binaries (including `FILESKIFF_COMMAND_TEST_EXE` for the command launcher), a Windows desktop session or existing desktop layout data. Check each `#[ignore]` annotation before running these tests.

## License

FileSkiff is distributed under the [GNU General Public License v3.0 only](LICENSE) (`GPL-3.0-only`). See [third-party notices](THIRD-PARTY-NOTICES.txt) for the components used by the Windows build.
