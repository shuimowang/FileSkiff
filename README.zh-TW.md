# FileSkiff · 青嶼檔案總管

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

[下載 FileSkiff.exe · Windows x64 · 27.04 MiB](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.88/FileSkiff.exe) · [2.0.0-preview.88 版本說明](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.88) · [SHA256SUMS.txt](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.88/SHA256SUMS.txt)

青嶼是以 Rust 和 GPUI 開發的 Windows 檔案管理器。按 **Ctrl+F** 尋找檔案，按 **空白鍵** 確認內容，再用 **F3** 開啟暫存欄。先收集散落在各資料夾的檔案，選好目的地後再一起複製。

![青嶼詳細資料檢視顯示資料夾大小](docs/screenshots/zh-native-82.png)

## 開始使用

1. 將 `FileSkiff.exe` 存到準備長期使用的資料夾，按兩下即可啟動。獨立版只需一個 EXE，無需 WebView2、Quicker 或其他搜尋工具。若電腦缺少執行階段，請安裝 [Visual C++ x64 執行階段](https://aka.ms/vs/17/release/vc_redist.x64.exe)。
2. 此預覽版**尚未簽署**，Windows 可能顯示「未知的發行者」。在 PowerShell 執行 `Get-FileHash .\FileSkiff.exe -Algorithm SHA256`，即可與下方的雜湊值比對。
3. 初次啟動時，可選擇啟用青嶼桌面，或將 `fileskiff` 加入使用者 PATH。之後可按側邊欄底部的「設定」或按 **F10** 調整。語言預設跟隨系統，支援繁體中文、簡體中文、英文、日文和韓文。

**FileSkiff.exe 2.0.0-preview.88 的 SHA-256**

`6BF82F83917A18D578AADFC9D64DCED16CA5DA9DDD86A2782B52ADE6B2AA7F99`

## 本次更新 · 一個命令可設定多組快速鍵

按 **F10** 開啟「設定 → 鍵盤快速鍵」，搜尋「新增分頁」或 `Ctrl+T`。點該列右側的 **＋**，再按 **F1**，之後按 **Ctrl+T** 或 **F1** 都能新增分頁。錄製與衝突提示都會顯示在原來的位置，按 **Esc** 可取消。

![青嶼簡體中文設定畫面中，新增分頁同時設有 Ctrl+T 和 F1 兩組快速鍵。](docs/screenshots/zh-shortcuts-88.png)

- 點現有按鍵可重新錄製，點旁邊的 **×** 只會移除該組快速鍵。若按鍵已被使用，青嶼會顯示使用它的命令，原有設定保持不變。
- 點命令旁的還原按鈕可還原該列的預設值，點「全部重設」並確認可還原所有快速鍵。
- 將滑鼠指標移到工具列按鈕上，即可查看功能和目前的快速鍵。修改後提示會同步更新。下文列出的是預設按鍵。

## 一般設定與權限

在「設定 → 一般」中，可從下拉式選單選擇語言與啟動時的視窗狀態。視窗狀態與「啟動時還原分頁」分開儲存。

- **記住上次的視窗狀態**（預設）　還原主視窗的大小、位置和最大化狀態。若在最小化時關閉視窗，下次會以最小化前的狀態開啟。
- **最大化**　每次開啟新的主視窗時自動最大化。
- **預設大小並置中**　以預設大小在螢幕工作區中央開啟主視窗。

系統及背景設定僅供檢視時，青嶼會說明原因。若正以系統管理員身分執行，請結束青嶼，再從檔案總管按兩下 EXE 正常啟動。若無法確認權限，青嶼會顯示 Windows 錯誤碼，按「重新整理狀態」即可重試。

## 查看資料夾大小

開啟本機目錄時會先顯示清單，再於背景分批統計可見的資料夾。按「大小」排序也會統計畫面外的資料夾。右側預覽會顯示統計時間，多選時狀態列會顯示合計。完整結果在本機快取最多 10 分鐘。若子目錄深處的檔案有變更，請按 **F5** 立即重新統計。

| 顯示 | 含義 |
| --- | --- |
| `0 B` | 已統計檔案的長度合計為零 |
| `…` | 等待中或正在統計 |
| `≥ 100 MB` | 至少已統計 100 MB，仍有項目尚未計入 |
| `—` | 暫時無法取得可靠數值 |

統計採用檔案的邏輯長度，包含隱藏檔，可能與實際磁碟用量不同。青嶼會略過目錄接合點、無法存取的項目和需要從雲端下載的內容，不會自動掃描網路磁碟。

## 瀏覽與整理

| 操作 | 使用方式 |
| --- | --- |
| 搜尋 | **Ctrl+F** 搜尋本機索引，搭配範圍、類型、日期、大小和排除字詞。**Ctrl+Enter** 開啟所在位置，**Alt+←** 返回搜尋。首次建立索引需要時間。支援的 NTFS 磁碟區可利用檔案系統中繼資料與 USN 日誌。 |
| 預覽 | **F8** 切換右側預覽。按 **空白鍵** 放大預覽，**← / →** 切換檔案，**Esc** 返回。多選時只瀏覽選取的項目。 |
| 雙欄與暫存 | **F9** 切換雙欄，**F6** 切換焦點。**F3** 開啟暫存欄，拖入只會加入參照。跨欄拖曳預設複製，按住 **Shift** 移動。 |
| 檢視與排序 | **F7** 切換五種檢視。按「類型」依副檔名排序，再按一次可反向排列。 |
| 批次重新命名 | 多選後按 **F2** 核對新舊檔名，再按確認。資料夾的右鍵選單也能將內容移至上一層並移除空資料夾。 |
| 工作與記錄 | **F12** 查看複製、移動、壓縮和解壓縮工作。在「檔案操作記錄」可檢視未完成的複製項目並選擇重試。 |
| 比較目錄 | 開啟兩個目錄後，從「區域網路互傳 → 資料夾比較」核對差異，選取項目並預覽同步計畫，最後再確認寫入。 |

### 預覽與壓縮檔

- 在圖片預覽中按 **R** 旋轉。可編輯的文字按 **Ctrl+E** 編輯、**Ctrl+S** 儲存。若其他程式已修改檔案，青嶼會保留草稿並停止覆寫。
- 可預覽 PDF、DOCX、XLSX 和 PPTX。複雜排版可能與 Office 不同。舊版 DOC、XLS、PPT 的支援有限。影音播放取決於 Windows 可用的解碼器。
- 可建立 ZIP 和 7z。按兩下支援的壓縮檔後，按空白鍵預覽項目或只解壓縮勾選的內容。單一項目預覽上限為 24 MiB，壓縮檔中的影音需先解壓縮。可在本機記住驗證成功的 ZIP 和 7z 密碼。未加密 RAR 的讀取取決於 Windows 元件，加密 RAR 則需要其他工具。

## 青嶼桌面

從「設定 → 青嶼桌面」啟用後，在桌面空白處按右鍵，選擇「對應資料夾」。按 **＋** 新增分頁，拖曳檔案時停留在分頁上即可切換。在青嶼桌面的資料夾間拖曳時，同一磁碟區預設移動，跨磁碟區預設複製。按住 **Ctrl** 複製或 **Shift** 移動。

![三個資料夾分頁的桌面元件，使用範例桌布及圖示](docs/screenshots/desktop-mappings.png)

元件會直接顯示實際檔案。關閉分頁只會移除對應，重新命名和刪除則會改動原始檔案。按兩下空白處可隱藏或顯示圖示和元件。選取「恢復 Windows 桌面」後，在桌面空白處或通知區域圖示上按右鍵並選取「恢復青嶼桌面」即可返回。Windows 11 可能需要先選取「顯示其他選項」。

## 與其他應用程式整合

- **開啟與另存**　「設定 → 系統整合 → 用青嶼選擇檔案」預設關閉。啟用後可在支援的 Windows 對話方塊中直接提交選擇。確認前請先核對接收方，網頁可能立即上傳檔案。按 **Esc** 取消或 **F12** 切回系統視窗。自訂對話方塊或以系統管理員身分執行的程式可能不適用。
- **監控與互傳**　從右上角開啟資料夾監控或區域網路互傳。兩台 Windows 電腦可直接傳送檔案。接收端先啟用接收，再核對檔案清單。Android 手機可選用 [Quicker Link](https://github.com/shuimowang/QuickerLink/releases) 或自訂的 Quicker 動作。
- **Quicker 動作**　可透過 [青嶼動作](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461) 啟動。V2 動作首次使用時會顯示檔案大小，接著下載並驗證程式。獨立版的本機搜尋和電腦間互傳均可單獨使用。
- **隱私權**　相同 Windows 帳戶與登入工作階段中的其他本機程式可透過唯讀介面查詢目錄、分頁和選取路徑。分享記錄前請檢查是否含私人路徑。

### 命令列

在「設定 → 系統整合」啟用使用者 PATH 後重新開啟終端機。下方的選取命令只會定位 `notepad.exe`，不會執行它。

```powershell
fileskiff --help select
fileskiff --open "C:\Windows" --reuse
fileskiff --select "C:\Windows\notepad.exe" --reuse --wait-ready --timeout-ms 5000 --json --no-dialog
fileskiff --query active --json
```

整合時請檢查結束代碼及 `ok`。逾時後若收到 `safeToRetry=false`，原要求可能仍會完成，請勿自動重試。請參閱[命令列參考及 Rust、C#、PowerShell 範例（簡體中文）](docs/cli.zh-CN.md)。

## 結束、更新及解除安裝

關閉最後一個視窗後，青嶼會在通知區域繼續執行，保留資料夾監控。以滑鼠右鍵按圖示並選取「退出青嶼」即可完全結束。獨立版可從「設定 → 關於」檢查更新，透過 Quicker 啟動的使用者可更新動作。設定及索引位於 `%LOCALAPPDATA%\QingyuExplorer\Rust`。如需移除程式，從「設定 → 清理與解除安裝」核對要保留的項目。

## 從原始碼建置

請在 Windows x64 安裝 [Rust stable MSVC](https://rustup.rs/)、Visual Studio Build Tools 的「使用 C++ 的桌面開發」工作負載和 Windows SDK，然後在開發人員 PowerShell 執行以下命令。

```powershell
git clone --branch v2.0.0-preview.88 https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

也可用 `cargo build --release --locked` 產生 `target\release\fileskiff.exe`。部分整合測試需要額外環境，預設略過。修改語言檔後，請使用 Python 3 執行 `tools/check_locales.py`。

## 授權

[GNU GPL 第 3 版（GPL-3.0-only）](LICENSE) · [第三方元件與授權聲明](THIRD-PARTY-NOTICES.txt)
