# FileSkiff · 青屿

[English](README.md) · [简体中文](README.zh-CN.md) · [繁體中文](README.zh-TW.md) · [日本語](README.ja.md) · [한국어](README.ko.md)

[FileSkiff.exe 다운로드 · Windows x64 · 26.86 MiB](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.83/FileSkiff.exe) · [2.0.0-preview.83 릴리스 노트](https://github.com/shuimowang/FileSkiff/releases/tag/v2.0.0-preview.83) · [SHA256SUMS.txt](https://github.com/shuimowang/FileSkiff/releases/download/v2.0.0-preview.83/SHA256SUMS.txt)

FileSkiff는 Rust와 GPUI로 만든 Windows 파일 관리자입니다. **Ctrl+F**로 파일을 찾고 **스페이스바**로 내용을 확인하세요. 여러 폴더에 흩어진 파일은 **F3**으로 연 임시 목록에 모아 두었다가 대상 폴더를 정한 뒤 한꺼번에 복사할 수 있습니다.

![폴더 크기와 이미지 미리 보기가 표시된 FileSkiff 기본 창](docs/screenshots/en-native-82.png)

## 시작하기

1. `FileSkiff.exe`를 계속 사용할 폴더에 저장하고 두 번 클릭하세요. 독립 실행 버전은 EXE 파일 하나로 동작합니다. WebView2, Quicker 및 별도의 검색 프로그램이 필요 없습니다. 런타임이 없는 경우 [Visual C++ x64 런타임](https://aka.ms/vs/17/release/vc_redist.x64.exe)을 설치하세요.
2. 이 미리 보기 버전은 **디지털 서명이 없습니다**. Windows에서 게시자를 알 수 없다는 메시지가 표시될 수 있습니다. PowerShell에서 `Get-FileHash .\FileSkiff.exe -Algorithm SHA256`을 실행하고 아래 해시와 비교하세요.
3. 처음 시작할 때 FileSkiff 바탕 화면을 켜거나 사용자 PATH에 `fileskiff`를 추가할 수 있습니다. 두 설정 모두 나중에 사이드바 아래의 설정 또는 **F10**으로 변경할 수 있습니다. 표시 언어는 기본적으로 시스템을 따르며 한국어, 영어, 일본어, 중국어 간체와 번체를 지원합니다.

**FileSkiff.exe 2.0.0-preview.83의 SHA-256**

`63163BCBBA2460DEC459A1FC6165A5471054DD50A7B6827BE44BA4EA52D5B052`

## 이번 버전의 변경 사항 · 다운로드 용량 감소

Windows x64 실행 파일의 크기가 이전 버전보다 **18.28 MiB(40.50%)** 줄어 **26.86 MiB**가 되었습니다. 로컬 검색, 파일 미리 보기, ZIP 및 7z 압축과 압축 풀기, FileSkiff 바탕 화면이 모두 하나의 EXE 파일에 그대로 들어 있습니다. 이제 썸네일과 회전한 이미지의 미리 보기에 동일한 무손실 PNG 인코더를 사용합니다.

## 폴더 크기 확인하기

로컬 폴더를 열면 목록을 먼저 표시하고 화면에 보이는 폴더부터 백그라운드에서 크기를 계산합니다. **크기**를 클릭해 정렬하면 화면 밖의 폴더도 계산합니다. 오른쪽 미리 보기에서 계산 시각을 확인할 수 있고, 여러 항목을 선택하면 상태 표시줄에 합계가 나타납니다. 계산이 완료된 결과는 최대 10분간 캐시됩니다. 하위 폴더의 파일이 변경되었다면 **F5**로 바로 다시 계산하세요.

| 표시 | 의미 |
| --- | --- |
| `0 B` | 계산한 파일의 전체 길이가 0바이트임 |
| `…` | 대기 또는 계산 중 |
| `≥ 100 MB` | 최소 100 MB이며 아직 합산하지 못한 항목이 있음 |
| `—` | 신뢰할 수 있는 크기를 확인할 수 없음 |

숨김 파일을 포함한 논리적 파일 길이를 더하므로 실제 디스크 사용량과 다를 수 있습니다. 디렉터리 연결 지점, 접근할 수 없는 항목, 클라우드에서 다운로드해야 하는 파일은 건너뜁니다. 네트워크 드라이브를 자동으로 탐색하지 않습니다.

## 자주 쓰는 기능

| 작업 | 사용 방법 |
| --- | --- |
| 파일 찾기 | **Ctrl+F**로 로컬 색인을 검색하세요. 범위, 유형, 날짜, 크기, 제외어를 조합할 수 있습니다. **Ctrl+Enter**로 파일 위치를 찾고 **Alt+←**로 검색 결과에 돌아갑니다. 첫 색인 생성에는 시간이 걸립니다. 지원되는 NTFS 볼륨에서는 파일 시스템 메타데이터와 USN 저널을 활용합니다. |
| 미리 보기 | **F8**로 오른쪽 미리 보기를 켜거나 끕니다. **스페이스바**로 크게 열고 **← / →**로 이동합니다. **Esc**로 목록으로 돌아갑니다. 여러 파일을 선택하면 선택한 항목만 탐색합니다. |
| 파일 정리 | **F9**로 두 창 보기를 켜고 **F6**으로 활성 창을 바꿉니다. **F3**으로 여는 임시 목록에는 파일 참조만 추가됩니다. 창 사이로 드래그하면 복사하고, **Shift**를 누른 채 드래그하면 이동합니다. |
| 보기와 정렬 | **F7**로 다섯 가지 보기 방식을 전환합니다. **유형**을 클릭하면 확장자별로 정렬하고 다시 클릭하면 순서가 반대로 바뀝니다. |
| 일괄 이름 변경 | 여러 파일을 선택하고 **F2**를 누른 뒤 변경 전후 이름을 확인하고 적용합니다. 폴더의 오른쪽 클릭 메뉴에서 내용을 한 단계 위로 옮기고 빈 폴더를 제거할 수도 있습니다. |
| 파일 작업 관리 | **F12**로 복사, 이동, 압축, 압축 풀기 작업을 확인합니다. **파일 작업 기록**에서 복사에 실패한 항목을 선택해 다시 시도할 수 있습니다. |
| 폴더 비교 | 두 폴더를 열고 **LAN 파일 전송 → 폴더 비교**에서 차이점을 확인합니다. 항목을 선택하고 동기화 계획을 검토한 후 실행하세요. |

### 미리 보기와 압축 파일

- 이미지 미리 보기에서 **R**을 누르면 회전합니다. 편집 가능한 텍스트는 **Ctrl+E**로 편집하고 **Ctrl+S**로 저장합니다. 다른 프로그램이 파일을 변경하면 초안을 유지하고 덮어쓰기를 중지합니다.
- PDF, DOCX, XLSX, PPTX를 미리 볼 수 있습니다. 복잡한 레이아웃은 Office에서 보이는 것과 다를 수 있습니다. 기존 DOC, XLS, PPT 형식은 지원이 제한됩니다. 오디오와 비디오 재생에는 Windows 코덱이 필요합니다.
- ZIP과 7z를 만들 수 있습니다. 지원되는 압축 파일을 두 번 클릭한 다음 스페이스바로 항목을 미리 보거나 선택한 항목만 풀 수 있습니다. 미리 보기 한도는 항목당 24 MiB입니다. 오디오와 비디오는 압축을 푼 다음 재생하세요. 확인된 ZIP 및 7z 암호를 로컬에 저장할 수 있습니다. 암호화되지 않은 RAR 파일 읽기는 Windows 구성 요소에 따라 달라집니다. 암호화된 RAR 파일에는 다른 도구가 필요합니다.

## FileSkiff 바탕 화면

**설정 → FileSkiff 바탕 화면**에서 기능을 켜고 바탕 화면의 빈 공간을 마우스 오른쪽 단추로 클릭해 **폴더 연결**을 선택하세요. **＋**로 탭을 추가하고 파일을 드래그할 때 탭 위에 잠시 머무르면 해당 폴더로 전환됩니다. 바탕 화면의 폴더 사이에서 드래그하면 같은 볼륨에서는 이동하고 다른 볼륨에서는 복사합니다. **Ctrl**로 복사, **Shift**로 이동을 지정할 수 있습니다.

![예시 배경 화면과 세 개의 폴더 탭이 있는 바탕 화면 위젯](docs/screenshots/desktop-mappings.png)

탭을 닫으면 연결만 해제됩니다. 이름 변경과 삭제는 실제 파일에 적용됩니다. 빈 공간을 두 번 클릭하면 아이콘과 위젯을 숨기거나 다시 표시할 수 있습니다. **Windows 바탕 화면 복원**을 선택했다면 바탕 화면이나 트레이 아이콘의 오른쪽 클릭 메뉴에서 **FileSkiff 바탕 화면 복원**을 선택하세요. Windows 11에서는 먼저 **추가 옵션 표시**를 선택해야 할 수 있습니다.

## 다른 프로그램과 연동

- **열기 및 저장**　**설정 → 시스템 통합 → FileSkiff로 선택**은 기본적으로 꺼져 있습니다. 켜면 지원되는 Windows 대화 상자에서 선택한 항목을 원래 프로그램으로 바로 전달합니다. 웹사이트에서 즉시 업로드를 시작할 수 있으므로 확인 전에 수신 대상을 확인하세요. **Esc**로 취소하고 **F12**로 Windows 대화 상자로 돌아갑니다. 사용자 지정 대화 상자 또는 관리자 권한으로 실행되는 프로그램은 지원되지 않을 수 있습니다.
- **모니터링 및 전송**　오른쪽 위에서 폴더 모니터링과 LAN 파일 전송을 엽니다. Windows PC끼리는 수신 측에서 먼저 수신을 시작하고 파일 목록을 확인한 후 승인합니다. Android 휴대폰에는 [Quicker Link](https://github.com/shuimowang/QuickerLink/releases) 또는 직접 설정한 Quicker 동작을 사용할 수 있습니다.
- **Quicker**　선택 사항인 [FileSkiff 동작](https://getquicker.net/Sharedaction?code=8203df46-3205-4466-a393-944edd208461)을 통해서도 실행할 수 있습니다. V2 동작을 처음 실행하면 파일 크기를 알린 후 프로그램을 다운로드하고 검증합니다. 독립 실행 버전의 로컬 검색과 PC 간 전송에는 Quicker가 필요 없습니다.
- **개인 정보**　같은 Windows 계정과 로그인 세션에서 실행되는 로컬 프로그램은 읽기 전용 인터페이스로 현재 폴더, 탭, 선택한 항목의 경로를 조회할 수 있습니다. 로그를 공유하기 전에 개인 경로를 확인하세요.

### 명령줄

**설정 → 시스템 통합**에서 사용자 PATH에 `fileskiff`를 추가한 후 터미널을 다시 여세요. 아래의 선택 명령은 `notepad.exe`를 실행하지 않고 파일 위치만 표시합니다.

```powershell
fileskiff --help select
fileskiff --open "C:\Windows" --reuse
fileskiff --select "C:\Windows\notepad.exe" --reuse --wait-ready --timeout-ms 5000 --json --no-dialog
fileskiff --query active --json
```

자동화할 때는 종료 코드와 `ok`를 모두 확인하세요. 시간 초과 시 `safeToRetry=false`가 반환되면 원래 요청이 나중에 완료될 수 있으므로 자동으로 다시 시도하지 마세요. [명령줄 참조 및 Rust, C#, PowerShell 예제(중국어 간체)](docs/cli.zh-CN.md)

## 종료, 업데이트 및 제거

마지막 창을 닫아도 트레이에서 계속 실행되므로 폴더 모니터링은 유지됩니다. 완전히 종료하려면 트레이 아이콘의 오른쪽 클릭 메뉴에서 **FileSkiff 종료**를 선택하세요. 독립 실행 버전은 **설정 → 정보**에서 업데이트를 확인할 수 있습니다. Quicker를 통해 시작하는 경우 동작을 업데이트하세요. 설정과 색인은 `%LOCALAPPDATA%\QingyuExplorer\Rust`에 저장됩니다. 삭제 전에 **설정 → 정리 및 제거**에서 보존할 항목을 검토할 수 있습니다.

## 소스에서 빌드

Windows x64에 [Rust stable MSVC](https://rustup.rs/), Visual Studio Build Tools의 **C++를 사용한 데스크톱 개발** 워크로드와 Windows SDK를 설치합니다. 개발자 PowerShell에서 다음 명령을 실행하세요.

```powershell
git clone --branch v2.0.0-preview.83 https://github.com/shuimowang/FileSkiff.git
Set-Location FileSkiff
cargo test --locked
.\build.ps1
.\dist\FileSkiff.exe
```

`cargo build --release --locked` 명령으로 `target\release\fileskiff.exe`를 생성할 수도 있습니다. 추가 환경이 필요한 일부 통합 테스트는 기본적으로 건너뜁니다. 번역을 수정한 후 Python 3으로 `tools/check_locales.py`를 실행하세요.

## 라이선스

[GNU GPL 버전 3 전용(GPL-3.0-only)](LICENSE) · [타사 구성 요소 및 라이선스 고지](THIRD-PARTY-NOTICES.txt)
