# FileSkiff · 青屿

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

[Download FileSkiff.exe · Windows x64 · 30.37 MiB](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.168/FileSkiff.exe) · [2.0.0-preview.168 release notes](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.168) · [SHA256SUMS.txt](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.168/SHA256SUMS.txt)

FileSkiff is a Windows file manager built with Rust and GPUI. Find a file with **Ctrl+F**, press **Space** to check its contents, then drag it onto the **F3** shelf. Collect files from several folders before choosing where to copy them.

## What’s new in 2.0.0-preview.168

### Move files between desktop folders, even across drives

Drag a file between FileSkiff Desktop and a folder widget, or between two mapped folders. **The file moves by default, even across drives.** To copy it, hold **Ctrl** until you drop it. Release **Ctrl** during the drag to switch back to moving.

The label beside the pointer shows the action and item count. For example, **Move · 1** means one item will move.

![FileSkiff Desktop in Simplified Chinese with the Move · 1 label beside the pointer](docs/screenshots/zh-desktop-drag-168.png)

Dragging an icon within the same folder just repositions it. Files dragged from the shelf, Folder activity or a pinned search stay in their original locations.

### Review matching names before replacing a file

If the destination folder already contains a file with the same name, compare the two paths, file sizes and modification times before deciding.

![Move conflict for PotPlayer 64 bit.lnk showing both shortcuts and the available actions in Simplified Chinese](docs/screenshots/zh-desktop-conflict-168.png)

- **Replace** overwrites the destination file when safe to do so. Replacing a `.lnk` changes only the shortcut. The program or file it points to stays intact.
- **Keep both** gives the incoming item a new name. **Skip this item** leaves both files in place.
- For a batch, apply your choice to the remaining conflicts of the same kind. A choice for shortcuts won’t apply to regular files. Press **Esc** during review to cancel the whole batch before it starts.

After an upgrade, FileSkiff shows a one-time notice in the main window. Revisit the changes under **Settings → About → What’s new**.

## Browser file dialogs

### Choose files sooner in Chrome and Edge

Press **F10** and open **Settings → Integration**. Turn on **Choose with FileSkiff** and **Open the FileSkiff picker automatically**.

FileSkiff prepares a hidden picker while Windows sets up **Open**, **Select Folder** or **Save As**. It checks the current folder, suggested name and file types before showing the window. The browser still decides whether you can select multiple files.

![FileSkiff picker with a file list on the left and compact navigation on the right](docs/screenshots/zh-picker-155.png)

If you attach files several times in a row, FileSkiff can reuse the rendering process. Each request starts with a fresh selection. The process exits after a short idle period or sooner under memory pressure.

**Save image as** gives the browser time to supply the suggested name on first use. FileSkiff also keeps the Windows dialog hidden until it finishes handing off the selection, even when the renderer is due to exit. Use **F12** to continue in the original dialog.

### Choose a folder to upload in Chrome or Edge

When a website requests a whole folder, FileSkiff shows **Upload current folder** or **Upload selected folder**. Check the folder and the recipient shown at the bottom before you confirm. The browser may share the files in that folder with the site. It handles any further confirmation. Canceling the selection sends no files.

Cancel or close the picker to return keyboard focus to the browser. If you have already switched to another app, that app keeps focus.

### Save an image from Chrome or Edge

In Chrome or Edge, right-click an image and choose **Save image as**. FileSkiff can find your Downloads folder even when the standard Windows dialog shows only `Downloads` in the address bar. FileSkiff keeps the browser’s suggested filename and image format when you switch folders.

![FileSkiff’s Save As dialog with 春日海报.png in the filename field and the full destination path below](docs/screenshots/zh-save-as-159.png)

*This screenshot shows the standalone Save As dialog opened with `--save-file` in Simplified Chinese. Type a new name to replace the selected text “春日海报” and keep the `.png` extension.*

- **Common folders.** Open, Select Folder and Save As recognize the display names of Downloads, Desktop, Documents, Pictures, Music and Videos. If you’ve redirected any of these folders, FileSkiff uses the location Windows reports.
- **File types.** If the app specifies no file types, FileSkiff leaves the format unrestricted. It adds an extension only when it can identify the type. If the location or an existing format restriction is unclear, the original dialog stays open.
- **Canceling and replacing files.** The original app writes the file. Windows or the app asks before replacing an existing file. Cancel the save or decline the overwrite to keep the existing file unchanged.

## Desktop widgets and folder monitoring

### Keep interacting with Wallpaper Engine

With **Settings → FileSkiff Desktop → Wallpaper interaction** enabled, click an empty part of the desktop to interact with a supported live wallpaper. You can still right-click the desktop, double-click to hide or show icons, and drag to select items.

### Start a countdown on your desktop

Press **F10** to enable **FileSkiff Desktop**. Right-click an empty part of the desktop and choose **Add widget → Countdown**. Click **1, 2, 3, 5, 10, 30 or 45** to start a timer for that many minutes. Click a preset again to start over.

![One-minute countdown with 31 seconds left, the end time and seven presets in Simplified Chinese](docs/screenshots/zh-countdown-running-161.png)

When time runs out, the widget stays in place and shows a check mark and **Time's up**. Click **Start again** to repeat the same duration. A collapsed widget updates its text and stays collapsed until you hover over it.

![Finished countdown in Simplified Chinese showing a check mark and the Start again button](docs/screenshots/zh-countdown-finished-161.png)

- **Set a custom time.** Click the pencil and enter `25` for 25 minutes or a local date and time such as `2027-05-01 09:00`. A date alone means midnight at the start of that day. When a countdown to a date ends, click **Set again** to choose a new time.
- **Manage notifications.** Timers send a Windows notification by default. For a visual cue on the widget alone, turn off **More → Notify when finished** on that timer. Windows settings control banners and sounds. FileSkiff Desktop must be running to send notifications. It skips missed alerts when you restart it.

The standalone Clock widget has been removed. The five options under **Add widget** are **Map folder**, **Weather**, **Folder activity**, **Shelf** and **Countdown**. You can rename each widget, lock its size and position or enable auto-collapse. New widgets start with 40% background opacity.

- **Folder activity** shows the **64 most recent file changes** across all rules by default. Double-click an entry to reveal the file in its folder if it still exists.
- **Shelf** shares its list with the main window and the file picker. Drag files in or press **Ctrl+V** to add references. Press **Space** to preview. Dragging to the desktop or a mapped folder copies the files. **Delete** removes only the references.

### Follow the same changes on your desktop and in Folder monitor

**Folder activity** and **Folder monitor** share rules, monitoring status and history. Click the source below the widget title to follow one rule. Right-click the widget to pause or resume that rule. Pausing keeps the history. Click the status on the right to edit the rule in the main window.

![Folder activity for a concert showing a new entry guide, an edited sign-in sheet, a renamed script and a deleted schedule](docs/screenshots/zh-monitor-widget-158.png)

Use the folder button to choose a local folder. If it already has a rule, FileSkiff keeps its settings, including its paused state. For an unwatched folder, the widget creates a **log-only rule**. It records changes at the top level of that folder only. Notifications and actions are off. The widget never scans existing files.

![The same four entries in Folder monitor with filters by event type and controls to copy paths or locate files](docs/screenshots/zh-monitor-panel-158.png)

The main window keeps the latest **500 entries** for the session. Clearing the log clears both views. Removing the widget leaves the rule in place. If you delete the rule and create another for the same folder, select the new rule in the widget to follow it.

## File picker and setup

### Select files across folders in Edge, Chrome and supported Windows apps

Turn on **Settings → Integration → Choose with FileSkiff**. You can pick files from several folders at once when FileSkiff can verify which app owns the standard Windows **Open** dialog and that it allows multiple files. Single-file fields, Save As and folder selection keep their usual limits. Custom dialogs and apps running as administrator may be unsupported.

- When an app opens the picker, it appears centered over the visible part of that app’s window. Standalone Open, Save As and Select folder dialogs open in the center of the current display’s work area.
- If the picker stops responding, right-click the FileSkiff tray icon and choose **Restore system file dialog**. This command appears only while FileSkiff is handling the dialog. It discards the pending selection and shows the original window without confirming or canceling it.

### A compact picker with Quick access on the right

In **Open**, **Save As** and **Select folder**, the file list is on the left. The right rail puts the folders you pinned in Windows above your other favorites, in Windows order, and hides duplicates. The main FileSkiff window keeps its sidebar on the left.

**Quick access sync is on by default.** Pin or unpin a local folder using the address bar star or **Ctrl+D**. Changes also appear in Windows Explorer. To pick up changes made in Explorer, return to FileSkiff or press **F5**. You can turn sync off in **Settings → Files & preview** without removing existing Windows pins.

### Attach files from several folders at once

Open the picker from a site or app that accepts multiple files. FileSkiff checks the original dialog before offering multiple selection and again before returning the files.

1. Pick files from the **Shelf**, **Recent downloads** or any folder. Press **Alt+A** to keep this batch, then switch folders and repeat.
2. Press **Alt+B** to check the paths or remove an item. With the list focused, press **Ctrl+Z** to undo a change.
3. Choose **Open selection** to send the list to the app. **Add and open** also includes the files currently highlighted. A site may start uploading as soon as you confirm.

![Three sample files from the shelf, Downloads and a third folder in a single selection](docs/screenshots/zh-chrome-batch-155.png)

In an isolated Chrome test, a local page read all three files from its `FileList` in order. Two had the same name and different contents. Nothing was uploaded to a server.

![Local Chrome page showing the file names, sizes and contents it received](docs/screenshots/zh-chrome-result-155.png)

The list accepts regular files on local NTFS and ReFS volumes. Hard links to the same file count once. Closing the dialog clears the list and leaves the Shelf and original files intact. If FileSkiff can’t verify support for multiple files, continue in the Windows dialog. **F11** asks Windows to continue in the current folder. **F12** returns to the original location.

To get selected paths as JSON, run the standalone picker from the EXE folder in PowerShell.

```powershell
.\FileSkiff.exe --pick-file --multiple --json
```

### Choose your integrations at first launch

The setup guide offers **Open folders directly in FileSkiff** and **Choose with FileSkiff** alongside FileSkiff Desktop and adding `fileskiff` to your user PATH. **Get started** applies the selected options. **Skip** leaves them unchanged. Enabling direct folder opening requires administrator approval.

![FileSkiff setup guide with the four optional integrations](docs/screenshots/zh-setup-155.png)

### Find, preview and save

Already selected a ZIP in FileSkiff? **FileSkiff selection** shows one matching local file from the active pane. Check its folder and size, then press **F8** to fill in the path and **Enter** to confirm. A double-click confirms immediately.

- If filtering finds nothing, press **Ctrl+F** to search all drives with the same text and file type. **Esc** returns to the folder filter.
- Drop files into the list, or switch to thumbnails beside **Name**. Press **Space** to preview images and videos, then **← / →** to browse without changing the selection.
- Save As selects the stem so renaming keeps a matching extension such as `.tar.gz`. For supported app dialogs, FileSkiff remembers up to three folders per window and file type during this session. You can clear them.
- In the folder picker, paste a file path to visit its parent, then confirm the folder.

## File operation progress

### Follow a large copy or move

When an operation takes longer than about 0.3 seconds, FileSkiff shows a progress panel. It tracks the current file, completed items and known size. The graph shows transfer speed for copies or items per second for moves. Once there are enough samples, you’ll see an estimate of the time left. Operations handled by Windows use its own progress dialog.

Press **Esc** to hide the panel and keep working. Press **F12** to view the transfer in **File operations**. For tasks that support pausing, **Space** pauses or resumes the transfer there. Cancelling a copy keeps the files already copied.

![Chinese interface showing a copy at 63% with a speed graph, transferred bytes and time remaining](docs/screenshots/zh-transfer-progress-151.png)

### Check what reached the Recycle Bin

When moving files to the Recycle Bin, **Stop** leaves completed items in the bin. If some files are in use, review the completed count and retry the failed items. Restoring files, deleting them permanently and emptying the bin also show progress.

![Chinese interface in an isolated demo, processing 36 of 100 simulated Recycle Bin items](docs/screenshots/zh-bin-progress-151.png)

*Both screenshots show the Simplified Chinese interface. The Recycle Bin demo uses 100 simulated entries in an isolated profile.*

Folder sizes marked **≈** use cached measurements. If a size is unavailable, the panel shows the known subtotal or marks it unknown. Moving files to the bin does not free that space.

## Desktop widgets

New widgets start expanded with **40%** background opacity. Right-click a widget to adjust **Background opacity** independently. Existing settings are preserved.

### Grab attachments without leaving a draft

Press **F10** and enable **FileSkiff Desktop**. Right-click the desktop and choose **Add widget → Map folder**. Back in **FileSkiff Desktop → Bring widgets to the front**, choose **Ctrl+Alt+Space** or record another shortcut. No key is assigned by default.

While composing an email, press your shortcut, select the map and guide, and drag them into the message. The panel closes after you drag the files out. Press **Esc** to return without dragging or **Ctrl+Shift+← / →** to switch widgets.

![The temporary panel shows a map and guide selected, with a count and Esc hint in the footer](docs/screenshots/en-desktop-summon-149.png)

### Compare the weather in two places

Right-click the desktop and choose **Add widget → Weather…**. Enter a town or district, press **Enter** to search, check the region and press **Enter** again. You can also enter coordinates. Each new widget stays expanded until you enable **Auto-collapse** for it.

![Hangzhou shows hourly temperatures and precipitation chances alongside Tokyo’s seven-day forecast](docs/screenshots/en-desktop-weather-149.png)

Page through the next 24 hours or switch to the seven-day outlook for daily highs and lows. FileSkiff only looks up a place name when you submit it. Forecast requests send the coordinates you choose. FileSkiff does not infer your location from your IP address.

Forecasts by [Open-Meteo](https://open-meteo.com/), place names by [GeoNames](https://www.geonames.org/). Values are rounded and times are local to the forecast location. [CC BY 4.0](https://creativecommons.org/licenses/by/4.0/) · [Public API terms](https://open-meteo.com/en/terms)

### Read a long filename before opening it

Rest the pointer on a file on the desktop or in a widget for half a second. The tooltip shows its full name, type, size, modification time and location. Local shortcuts also show their target when available. To turn this off, clear **Settings → Files & preview → Show tooltips**.

![A tooltip reveals the complete name and folder of a PDF whose label is shortened](docs/screenshots/en-desktop-file-tip-149.png)

## Mapped folders and pinned searches

### Collapse a desktop widget and browse nested folders

Press **F10**, enable **FileSkiff Desktop**, then right-click an empty part of the desktop and choose **Add widget → Map folder**. Widgets start expanded. Click the up arrow or double-click a blank spot on a widget’s title bar to turn on **Auto-collapse** for that widget. Hover over the title to expand it and move away to collapse it.

To file a document, drag it over **Events**, pause, then follow **Spring Fair → Final**. Release to drop it there or press **Esc** to cancel. The collapsed Downloads widget above still shows **+2** for two new items.

![Downloads collapsed to its title bar with two new items, above a workspace showing Events, Spring Fair and Final in three cascading lists](docs/screenshots/en-desktop-hover-146.png)

### Keep a saved search on your desktop

Press **Ctrl+F**, search for “Trip”, choose **Files** and **Last 7 days**, then click **Pin to desktop** or press **Ctrl+Shift+P**. The widget on the right updates as the local index changes and the date range rolls forward. Click × to unpin the search. The original files stay where they are.

![Two new downloads marked with dots on the left and eight results for Trip from the last seven days on the right](docs/screenshots/en-desktop-pin-146.png)

For quiet updates, leave **Highlight new items** on in the widget’s **…** menu. If the folder already has a monitoring rule, enable **Log only** in that rule to pause notifications and actions while keeping the change log.

## Everyday workflows

### Undo a batch rename in one step

Added the wrong prefix to 500 files? Return to the file list in the same window and press **Ctrl+Z** once. FileSkiff restores the original names of just the items that changed. Press **Ctrl+Y** to redo the batch. In a text field, undo applies to the text.

**After Ctrl+Z**, Island trip_001.jpg is back to IMG_001.jpg. File history shows the batch as **Undone** and enables **Redo**.

![File history after undoing a 500-item batch rename, with Redo available on the right](docs/screenshots/en-rename-undo-145.png)

**After Ctrl+Y**, all 500 files have their new names again. The entry shows **Done** and **Undo** is available again.

![File history after redoing the same 500-item batch, with Undo available on the left](docs/screenshots/en-rename-redo-145.png)

Undo changes names only. Later edits to the same file stay intact. If an original name is taken or an item is missing, replaced or locked, FileSkiff stops the batch. Resolve the conflict and try again. Undo requires verifiable identities for every affected item on local NTFS or ReFS volumes. Closing the window or clearing its history removes the undo record.


### Review a batch rename side by side

Select multiple files and press **F2**. To mark eight drafts as final, enter **Draft** in **Find** and **Final** in **Replace with**. FileSkiff highlights the changed text next to each original name. Long names wrap by default so you can see the extension.

![FileSkiff previews eight file names side by side. Draft changes to Final, long names wrap and the original extensions stay intact.](docs/screenshots/en-rename-144.png)

- **See more rows.** Choose **Hide rules** and press **F11** to expand the preview. Press **F11** again to restore it.
- **Make an exception.** Click a row and watch the proposed name change as you type. **Enter** updates that row’s preview. **Esc** discards the edit. Choose **Rename** when the whole batch looks right.
- **Review conflicts.** Turn on **Conflicts only** and use **F3** or **Shift+F3** to move between issues. Rows keep their original numbers, with an explanation under each proposed name.
- **Work across folders.** When a search spans several folders, the preview shows each folder under the original name. Renamed items stay selected if they still match the search and remain on the current page.


*The next two screenshots show preview.136.*

### Search several drives in the file picker

Open **Search** in the FileSkiff picker and select D: and E: to look on both drives. The picker respects the calling app’s file type and folder restrictions. It checks the entire extension, such as `*.tar.gz`, before splitting results into pages. Press **Alt+PageDown** for the next page, then use the arrow keys or press **End** to select the last result on that page.

![FileSkiff’s file picker showing matches on drives D and E with each file’s folder](docs/screenshots/en-search-136.png)

When you pick a file from Recent, the picker remembers its source folder even after you filter or refresh the list. If that folder becomes unavailable, you’ll be asked to choose again.

### Check what changed on the shelf

Press **F3** to open the shelf. FileSkiff lists changed, replaced or missing files in a separate group. Choose **Show source** to return to the original folder. To use a changed file, choose **Update item**, compare the original and current sizes and modification times, then choose **Use current item**. If the file changes again, FileSkiff asks you to review it again. You can’t update an entry here if the file is missing.

![The shelf next to the source folder, with file sizes and modification times to compare before updating an item](docs/screenshots/en-shelf-136.png)

- **Recent** keeps the last 100 paths, item types and visit times on this PC by default. Filter by name or path, pause recording or clear the list. Pressing **Delete** in Recent removes the entry and leaves the file in place.
- **File operations.** Press **F12** to review failures and remove waiting tasks. If you select other files while a copy is queued, your new selection stays in place when the copy finishes.
- **Batch selection.** FileSkiff can read a folder once for many paths. In 24 runs per build on one PC, selecting 1,850 files with long Chinese names via `fileskiff --select --paths-file` took a median of 115 ms in preview.135, down from 381.5 ms in preview.133. The timings include waiting for the selection and JSON reply. Results vary by folder and device.

## Open folders and reveal files directly in FileSkiff

Press **F10**, go to **Settings → Integration** and enable **Open folders directly in FileSkiff**. The same switch handles requests from apps running as administrator. Windows asks for UAC approval when you enable direct opening or remove its helper. Use the signed-in account to approve the prompt. FileSkiff itself runs with standard permissions.

For example, choose **Show in folder** in Chrome’s downloads list. FileSkiff opens the containing folder and selects the download. It reuses a matching tab when possible and restores a minimized window.

Direct opening stays active after you quit FileSkiff. Turn off the switch to restore your previous Windows settings. Apps that explicitly launch `explorer.exe` and virtual locations such as Control Panel may still use File Explorer. You can configure **Win+E** separately.

## Explorer commands and archive associations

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
3. Choose which integrations to enable or skip setup. Press **F10** and open **General → Setup guide** to revisit the choices. FileSkiff follows the system language by default and supports English, Simplified Chinese, Traditional Chinese, Japanese and Korean.

**SHA-256 for FileSkiff.exe · 2.0.0-preview.168**

`a48b4d6fd35ccb3480af8a089484e930cd724277a7539dae7ad4ba365336913b`

## Folder monitoring

Click **Monitor** next to **Compress**. **Activity** opens first with the latest changes at the top. Filter by event type, copy a path, or choose **Locate** to select the item in FileSkiff. If it has been deleted, FileSkiff opens the nearest available folder within the monitored tree.

![FileSkiff folder monitor showing recent changes, event filters and file locations](docs/screenshots/en-monitor-99.png)

- **Watch a folder.** Choose **Add folder**, select the events you care about and turn on **Include subfolders** if needed. Use **Rules** to edit or pause a watch. FileSkiff keeps the latest 500 entries until you quit from the tray.
- **See what actually changed.** Copying a file with FileSkiff into a watched subfolder produces one entry for the finished file. The default monitor folds the temporary copy and the parent’s timestamp update into that event. It still reports folder creation, renames, deletions and independent changes.
- **Choose how to get notified.** Rules created with **Add folder** in the main window include the ID of the optional [Quicker Clipboard action](https://getquicker.net/Sharedaction?code=06563728-27be-49ae-27c7-08de9afcb260). Once installed, it receives the affected paths and displays a notification card. Clear the action ID before saving to keep monitoring local to FileSkiff. Only use trusted actions. Custom actions still receive the original events as JSON.

## Search selected drives

Unsure whether your project notes are on D: or E:? Press **Ctrl+F**, expand **Filters**, select both **D:** and **E:** under **Drives**, then choose **Documents** and type “Harbor”. The example below shows six documents across the two drives. Narrow the results further by date, size or words to exclude.

*The screenshot under “Folder monitoring” is from preview.99. The screenshots below show earlier builds. Some controls have moved.*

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
| Rename several items | Press **F2** to add a prefix, replace text or number files in sequence. Review the preview, then choose **Rename** or press **Ctrl+Enter**. |
| Undo or redo a batch rename | In the file list or File history, press **Ctrl+Z** to undo the batch or **Ctrl+Y** to redo it. |
| Pin a search | Press **Ctrl+Shift+P** in search results. Use **Ctrl+PageDown** and **Ctrl+PageUp** to change pages in the widget. |
| Dissolve a folder | Use the folder’s context menu to move its contents up one level and remove the empty folder. |
| Manage operations | **F12** opens the task queue for copies, moves and archive jobs. In File history, review failed copy items and choose which to retry. |
| Compare folders | Open two directories and choose **LAN transfer → Compare folders**. Review differences, select entries and preview the plan before confirming changes. |

### Previews and archives

- **Images.** In full preview, press **R** to rotate a supported local image. Use **Ctrl+C** to copy the image as rotated or **Ctrl+Shift+S** to save a PNG copy. The original stays unchanged.
- **PDFs, spreadsheets and text.** Press **Ctrl+F** to find text and **F3 / Shift+F3** to move between matches. Use **Ctrl+G** to jump to a page, cell or line. PDF search needs a text layer. Long text previews read up to the first 1 MiB.
- **Text editing.** Press **Ctrl+E** to edit a writable text file and **Ctrl+S** to save. If another program changes the file, FileSkiff keeps your draft. Press **Ctrl+Shift+S** to save a UTF-8 TXT copy.
- **Office documents.** Preview DOCX body text, XLSX worksheets and PPTX slides. Complex layouts may differ from Office. Legacy DOC, XLS and PPT files have limited support.
- **Archives.** Create ZIP and 7z archives. Double-click a supported archive, select an entry and press **Space** to preview it. Entries up to 24 MiB uncompressed can be previewed directly, including audio and video that Windows can decode. FileSkiff can remember verified ZIP and 7z passwords locally. Reading unencrypted RAR archives depends on Windows components. Encrypted RAR requires another tool.

## FileSkiff Desktop

With the preview in front, use **← / →** to browse files. Press **Space** or **Esc** to close it and keep your desktop selection.

Enable **Settings → FileSkiff Desktop**, right-click an empty area of the desktop and choose **Add widget → Map folder**. Use **+** to add a tab. While dragging files, hover over a tab to switch folders.

Mapped folders show real files. Closing a tab removes its mapping. Renaming or deleting an item changes the original. Double-click empty space to hide or show desktop icons and widgets. After choosing **Restore Windows desktop**, right-click the desktop or tray icon and select **Restore FileSkiff desktop** to return. On Windows 11, look under **Show more options**.

- For mapped folders, set **Auto-collapse** and **Expand folders on hover** independently in each widget’s **…** menu. You can also select a folder and press **Ctrl+→**. Cascading lists show up to eight levels and 256 entries per level. Click a list header to open the full folder.
- In mapped folders, **↓** marks recent writes to temporary downloads. **+** counts new arrivals. View the tab’s contents to clear its markers or choose **Mark all as read**. Markers last for the current session.
- Pin up to 16 searches with 500 items per page. Each widget uses the saved criteria and excludes automatic fuzzy suggestions. List view shows each item’s parent folder. Dragging out of a search widget copies by default. Open the file location first to rename, cut or delete an item.

## Working with other apps

- **Win+E** can bring up FileSkiff while it runs in the background. Enable it separately. Quitting FileSkiff from the tray restores the Windows shortcut.
- **Open and Save dialogs.** Turn on **Settings → Integration → Choose with FileSkiff** to use FileSkiff for supported Open, Save As and Select Folder dialogs in apps running with standard permissions. This option is off by default. Confirming sends the selection directly to the calling app. A website may start uploading immediately. The app still handles overwrite and permission prompts. Press **Esc** to cancel after clearing any active filter. **F11** requests the current folder in Windows and **F12** restores the original dialog at its initial location. Custom and elevated dialogs may not work.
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

Use `--selection` to read selected paths in Recent or the shelf. Both views report `path: null`. If a selection exceeds the window snapshot limit, `--query` marks the affected pane with `truncated: true`. Read `selectionCount` for the actual count. An empty array in a truncated pane does not mean the selection is empty.

Check both the exit code and `ok`. If a timeout returns `safeToRetry=false`, the original request may still complete. Avoid automatic retries in that case. See the [CLI reference in Chinese](docs/cli.zh-CN.md) and the [Rust](examples/reveal.rs), [C#](docs/examples/Reveal.cs) and [PowerShell](docs/examples/Reveal.ps1) examples.

## Updates, local data and removal

Closing the last window leaves FileSkiff in the tray so monitoring can continue. Right-click the tray icon and choose **Exit FileSkiff** to quit. Standalone users can check for updates under **Settings → About**. If you launch through Quicker, update the action. Settings and the local index live under `%LOCALAPPDATA%\QingyuExplorer\Rust`. Open **Settings → Cleanup & uninstall** to review what to keep before removing FileSkiff.

## Build from source

On Windows x64, install [stable Rust with the MSVC toolchain](https://rustup.rs/), the Visual Studio Build Tools **Desktop development with C++** workload and the Windows SDK. Run these commands in Developer PowerShell.

```powershell
git clone --branch v2.0.0-preview.168 https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

Alternatively, `cargo build --release --locked` produces `target\release\fileskiff.exe`. Some integration tests require special fixtures and are ignored by default. After changing translations, run `tools/check_locales.py` with Python 3.

## License

[GNU GPL version 3 only](LICENSE) · [Third-party licenses and notices](THIRD-PARTY-NOTICES.txt)
