# Debloat: research and status

As of 24 December 2026. The app list in `src/apps.rs` was compared with:

- [Win11Debloat](https://github.com/Raphire/Win11Debloat) (`Config/Apps.json`, 162 apps, plus `Features.json` and the reg files)
- [WinUtil](https://github.com/ChrisTitusTech/winutil) (`config/tweaks.json`)
- [Sophia Script](https://github.com/farag2/Sophia-Script-for-Windows)
- [tiny11builder](https://github.com/ntdevlabs/tiny11builder) (`CleanupCatalog.cs`)
- two Windows 10 debloaters, [Sycnex](https://github.com/Sycnex/Windows10Debloater) and [W4RH4WK](https://github.com/W4RH4WK/Debloat-Windows-10)
- Microsoft's documentation:
  - [Provisioned apps in Windows 10 1709](https://learn.microsoft.com/en-us/windows/application-management/remove-provisioned-apps-during-update)
  - [Policy CSP ApplicationManagement](https://learn.microsoft.com/en-us/windows/client-management/mdm/policy-csp-applicationmanagement)
  - [Services in Windows Server](https://learn.microsoft.com/en-us/windows-server/security/windows-services/security-guidelines-for-disabling-system-services-in-windows-server). The page was cut off, so its later rows weren't checked.
- [file.net](https://www.file.net/process/mcafee-security.exe.html), for the package name of McAfee's Store app
- [Tron](https://github.com/bmrf/tron), for apps from the time of Windows 8, and
  [Andrew Taylor's script](https://github.com/andrew-s-taylor/public), for what PC makers install
- Microsoft's lists of [removed](https://learn.microsoft.com/en-us/windows/whats-new/removed-features) and
  [deprecated](https://learn.microsoft.com/en-us/windows/whats-new/deprecated-features) features

The installed packages and the services were also checked on a Windows 11 Pro 26H2 PC.

## Built in (no administrator rights)

### New in `CATALOG`

**Retired or hardly used (recommended)**
- Translator and Power BI.
- The Remote Desktop app from the Store. Remote Desktop Connection (`mstsc`) stays.
- AI Hub.
- PC Manager, under both of its package names.

**Widgets (recommended)**
- Nobody uses them.
- `MicrosoftWindows.Client.WebExperience` and `Microsoft.StartExperiencesApp` are both named "Widgets", so they are removed together.
- `Microsoft.WidgetsPlatformRuntime` stays protected.

**Left over from Windows 10 (recommended)**
- Windows Feedback, Office Lens, Fresh Paint, Phone, Phone Companion, Microsoft Wi-Fi and Reading List.

**Trials, promotions and games (recommended)**
- McAfee's Store app (`5A894077.McAfeeSecurity`).
- Whole publishers by prefix:
  - `flaregamesGmbH.`, which replaces the single entry for Royal Revolt 2
  - `GAMELOFTSA.` (Asphalt)
  - `D52A8D61.` (Zynga)
- Photo, drawing and media apps: NYT Crossword, Photoshop Express, PicsArt, Polarr, SketchBook, Phototastic Collage, WinZip Universal and CyberLink Media Suite.
- Other promotions: Flipboard, Duolingo, XING, Shazam, iHeartRadio, TuneIn, Yandex Music, Twitter, Wunderlist and Fitbit Coach.

**PC makers' welcome and registration apps (recommended)**
- HP JumpStarts, HP Welcome, HP Registration, HP Connected Music and HP Connected Photo.
- Acer Registration.
- Samsung Welcome.

**Offered, but never picked for you**
- Microsoft: Family, Journal and Windows App.
- Streaming: Netflix, Prime Video, Disney+, Hulu, Sling TV, Plex and Pandora.
- Social: TikTok, and every app from `Facebook.` (Facebook, Instagram, Messenger). WhatsApp is published as `5319275A.`, so it isn't affected.
- Other apps: Amazon, Keeper and Drawboard PDF.
- Second packages of apps already listed, which are shown as one app with them:
  - `Microsoft.Office.Todo.List`, To Do's old name
  - `Microsoft.XboxGameOverlay`, Game Bar's old plugin

**How the list matches packages**
- Prefixes are now compared regardless of case, because publishers write their names both ways, such as `Facebook.` and `FACEBOOK.`.
- A test checks that packages with the same name agree on being recommended and on the note. If they didn't, the list wouldn't merge them.

### Added in December 2026, for PCs nobody has cleaned up in years

**Retired by Microsoft (recommended)**
- [Whiteboard](https://support.microsoft.com/whiteboard/retirement-standalone-microsoft-whiteboard-apps) and the Microsoft 365 Companions, both retired in late 2026.
- From Windows 8: Bing Maps, Help + Tips, Movie Moments and Skype WiFi.

**Promotions and PC makers' apps (recommended)**
- Promotions from the time of Windows 8, such as Music Maker Jam, Crackle and Next Issue, and the games of G5 (`828B5831.`) and Random Salad Games.
- Booking.com under all its package names, McAfee's advisors for PC makers and Dropbox's promotion.
- More welcome, registration and shop apps of HP, Dell, Alienware, ASUS, Lenovo and LG.
- Retired by Dell: [Dell and Alienware Mobile Connect](https://www.dell.com/support/kbdoc/en-us/000199082) and [Digital Delivery](https://www.dell.com/support/kbdoc/en-us/000336300).

**Offered, but never picked for you**
- Word, Excel and PowerPoint Mobile, which [are no longer supported](https://support.microsoft.com/en-GB/office/system-requirements/word-excel-and-powerpoint-mobile-apps-for-windows-are-no-longer-available). Someone may still open documents with them.
- Microsoft's games other than Solitaire, Microsoft Rewards, Evernote, One Calendar, AccuWeather and Sony's players.
- Microsoft To Do stays here until it [ends on June 30, 2027](https://support.microsoft.com/en-us/planner/to-do-to-planner).
- HP QuickDrop, which sends files between a phone and the PC, and HP WorkWell.

### OneDrive

`src/onedrive.rs`. Like WinUtil, the app runs Microsoft's `OneDriveSetup.exe /uninstall`. It is only offered while nobody is signed in, the OneDrive folder is empty, and Desktop, Documents and Pictures aren't kept in OneDrive. Otherwise the guide for Settings stays.

Tried with version 26.218 in December 2026:

- It registers `/uninstall /removeonedrive`, which is what Settings runs. That keeps the OneDrive Photos app, a background process, two scheduled tasks and about 740 MB. `/uninstall` alone removes all of them.
- The uninstaller asks for administrator rights itself, although OneDrive is installed for one account.
- It leaves its own folder with its setup, logs and the library File Explorer has loaded, an empty OneDrive folder, and the `OneDrive` variable. The app clears these away. WinUtil does as well, but ends File Explorer for it, which closes its open windows.
- Its setup already creates `Accounts\Personal` with `UserFolder` before anyone signs in, so that alone doesn't mean someone did.

### Copilot

`src/copilot.rs`. What Windows lists as `Microsoft.MicrosoftOfficeHub` has been three things, told apart by the version:

- Up to 18: the launcher "Microsoft 365 (Office)". It is recommended for removal.
- 19 to 99: "Microsoft 365 Copilot", still an app in a package. It is offered like any other.
- From 100 on: "Copilot", a normal program in `C:\Program Files (x86)\Microsoft\Copilot`, which the package of 0.1 MB only gives its name. winget knows it as `XP9CXNGPPJ97XX` in the source of the Store, and as `Microsoft.Copilot` in its own.

Tried in December 2026 with version 159 on Windows 11 25H2 and Windows 10 22H2:

- Removing only the package leaves the program (1.7 to 1.8 GB), its service `MicrosoftCopilotElevationService` and its updater. It goes on running until the PC restarts, and nothing in Start opens it any more.
- The `UninstallString` of its entry `Microsoft Copilot` among the installed programs removes all of it in 2 to 3 seconds, for every account and for new ones, without a window or a question. It has to run as administrator, closes Copilot if it is open, and ends with [19, Chromium's code for success](https://chromium.googlesource.com/chromium/src/+/main/chrome/installer/util/util_constants.h). The entry goes a moment later, so that is what the app goes by.
- The package `Microsoft.Copilot` is another app, which comes from the Microsoft Store. It has an entry of its own.

winget's own `Microsoft.Copilot`, and what [Microsoft gives organizations](https://learn.microsoft.com/en-us/windows/client-management/deploy-unified-copilot-app), is an MSI file with the same program. Windows then [lists it only under the MSI's product code](https://github.com/fleetdm/fleet/pull/60471), without the entry `Microsoft Copilot` and its `UninstallString`. So the app also goes by the version its updater keeps under `EdgeUpdate\Clients\{C50565E9-CCCF-44B4-BA15-5AC5C6569197}`, which goes with the program and stays if only the package was removed. It leaves such a Copilot to Settings and says how.

On Windows 11 25H2 for Arm the MSI ended with error 1603 each time, and yet left all of Copilot, which nothing lists then. There the app runs the uninstaller that lies with the program, in `Application\<version>\Installer`, with the arguments of its usual entry. That removes all of it, too.

Microsoft's own policy for removing Copilot isn't used, as policies lock the switches in Settings.

### `PROGRAMS` (step-by-step guide for Settings)

Desktop programs, found by the start of their name. The name has to go on with a new word, so "Skype for Business" isn't taken for Skype, nor "DriverUpdater" for DriverUpdate.

- Without security updates: [Flash Player](https://helpx.adobe.com/flash-player/kb/uninstall-flash-player-windows.html), [Shockwave Player](https://helpx.adobe.com/enterprise/kb/uninstall-shockwave-player.html), Silverlight, QuickTime, and [Java 7](https://java.com/en/download/help/java_7.html) and older. Java 8 still gets updates.
- Retired: [Skype](https://support.microsoft.com/en-us/skype/skype-is-retiring-in-may-2025-what-you-need-to-know-2a7d2501-427f-485e-8be0-2068a9f90472), [Windows Essentials](https://support.microsoft.com/en-us/windows/apps/support-for-windows-essentials-apps), [Intel Unison](https://www.dell.com/support/kbdoc/en-us/000337603/intel-unison-end-of-service-announcement?lang=en), Pando Media Booster and toolbars for Internet Explorer.
- Only needed once: the Windows 10 Update Assistant and the Windows 11 Installation Assistant.
- On [Malwarebytes' list](https://www.malwarebytes.com/blog/detection/pup) of potentially unwanted programs: OneLaunch, Wave Browser, Web Companion, Segurazo, ByteFence, Reimage, Restoro, MyPC Backup, PC Accelerate Pro, PC Optimizer Pro, DriverUpdate and WinZip Driver Updater.
- What PC makers add: Lenovo Now, Acer Jumpstart, HP Documentation and similar.
- CyberLink and WPS Office.
- Windows PC Health Check, which came with KB5005463 on Windows 10. On Windows 10 it isn't listed, as it still has something to say there.
- Teams Machine-Wide Installer, which puts the retired classic Teams back for everyone who signs in.

### Windows ads (one entry in the Apps tab)

- One recommended entry, for the signed-in account only. "Select recommended" ticks it along with the apps. Once it is off, it is gone from the list like a removed app, with no extra buttons.
- It stops Windows from quietly installing promoted apps. Without this, Windows can quietly bring back Candy Crush and other promoted apps. On the PC that was checked, all three values were 1:
  - The values are `SilentInstalledAppsEnabled`, `OemPreInstalledAppsEnabled` and `PreInstalledAppsEnabled`.
  - They are in `HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager`.
- Microsoft's own policies only work on Enterprise and Education, not on Pro:
  - `RemoveDefaultMicrosoftStorePackages`
  - `DisableWindowsConsumerFeatures`
- It also turns off tips, suggestions and ads. It sets these values to 0, the ones Win11Debloat's `Disable_Windows_Suggestions.reg` sets under `HKCU`:
  - In `ContentDeliveryManager`: `SubscribedContent-310093Enabled` (the welcome after updates), `SubscribedContent-338388Enabled` and `SystemPaneSuggestionsEnabled` (suggestions in Start), `SubscribedContent-338389Enabled` and `SoftLandingEnabled` (tips), `SubscribedContent-338393Enabled`, `-353694Enabled`, `-353696Enabled` and `-353698Enabled` (suggestions in Settings).
  - Also in `ContentDeliveryManager`, from its `Disable_Lockscreen_Tips.reg`: `SubscribedContent-338387Enabled` and `RotatingLockScreenOverlayEnabled` (fun facts, tips and tricks on the lock screen). `RotatingLockScreenEnabled`, which shows Windows Spotlight's pictures there, stays as it is.
  - In `Explorer\Advanced`: `Start_IrisRecommendations` (recommendations in Start), `Start_AccountNotifications` (notices about the account in Start, such as to back up to OneDrive or switch to a Microsoft account; Settings has it under Personalization > Start, and Windows still shows the notices it requires) and `ShowSyncProviderNotifications` (OneDrive and other cloud ads in File Explorer).
  - `UserProfileEngagement\ScoobeSystemSettingEnabled` ("finish setting up your PC").
  - `Notifications\Settings\Windows.SystemToast.Suggested\Enabled` (notifications that suggest Microsoft's services).
  - `CDP\EnablePromotionalAppsForShare` (promoted apps in the Share window).
- With them go the scheduled tasks behind the tips, in the account's folder `\SoftLanding\<SID>` of Task Scheduler. `SoftLandingCreativeManagementTask` looks for new tips every day, and a tip can get tasks of its own (`ActionCenterTriggerTask-…` and others) that check whether to show it. On the PC that was checked, one of those ran every minute although all the values above were 0. With the first one off, no new ones came in the four days after. They belong to the account, so it takes no administrator rights.
- And one more switch of Settings, under Privacy & security: `Privacy\PersonalizedOffersEnabled` (offers and tips picked by how the PC is used). In Windows 10 and the first versions of Windows 11 it is [Tailored experiences](https://support.microsoft.com/en-us/windows/privacy/diagnostics-feedback-and-privacy-in-windows), `Privacy\TailoredExperiencesWithDiagnosticDataEnabled`. That goes from 1 to 0 as well, and from 2 on Windows 10, whose Settings shows a 2 as on (seen on 19045). Newer versions of Windows 11 have a 2 there, which stays.
- A missing value counts as on, as Windows treats it. Missing keys are created.
- Left out from the same file:
  - The HKLM policies `DisableCopilotPinScreen` and `HideRecommendedPersonalizedSites`, which need administrator rights.
  - `Mobility\OptedIn`, `EnableAccountNotifications` and the backup reminder. They are about the phone, the account and backups rather than ads. `EnableAccountNotifications` may also cover notices about signing in.
- The card for Microsoft 365 on the first page of Settings stays, as only a policy takes it away.

### Game Bar's links

- Without Game Bar, Windows still opens its links, such as for Win+G, the controller's Xbox button and the hint when a game starts. Each time it asks for a new app to open the `ms-gamingoverlay` link with.
- Turning off captures isn't enough. On the PC where the dialog came up, `GameDVR_Enabled` and `AppCaptureEnabled` were already 0.
- After Game Bar is removed, and at every scan that finds it gone, `ms-gamebar`, `ms-gamebarservices` and `ms-gamingoverlay` get a command in `HKCU\Software\Classes`:
  - The command runs `systray.exe`, a stub of Windows that ends at once and shows nothing.
  - `NoOpenWith` keeps Windows from offering to find an app.
  - It is for this account, needs no administrator rights and isn't a policy, so Settings shows no "managed by your organization".
- Some AMD processors have the large cache on only one of their two groups of cores: 7900X3D, 7950X3D, 9900X3D, 9950X3D and the Ryzen 9 PRO 9965X3D, which is [built the same way](https://www.amd.com/en/products/processors/desktops/ryzen-pro/9000-series/amd-ryzen-9-pro-9965x3d.html). Games should stay on that group, and for that AMD's driver relies on Game Bar, as the tests of the 9950X3D by [ComputerBase](https://www.computerbase.de/artikel/prozessoren/amd-ryzen-9-9950x3d-test.91531/) (German) and [Notebookcheck](https://www.notebookcheck.net/AMD-Ryzen-9-9950X3D-Review-Ryzen-7-9800X3D-levels-of-gaming-performance-and-power-efficiency-for-50-markup-over-the-Ryzen-9-9950X.976049.0.html) say. Windows finds many games without the app, so part of it may work without; no test of these four with and without it was found. On such a PC, the Apps tab doesn't offer to remove it.
  - Not on the list: the 9950X3D2, which has the large cache on both groups and [runs games just as fast without Game Bar](https://www.techpowerup.com/review/amd-ryzen-9-9950x3d2-dual-edition/28.html), and processors with a single group, such as the 9800X3D.
  - The laptop models built the same way, 7945HX3D and 9955HX3D, are on the list as well. No test found says whether they need it, so they keep it.
- When Game Bar is installed again, the scan takes the command away. Another app's command, for the account or the whole PC, stays.

## Built in: for the whole PC (one UAC prompt)

`src/services.rs`, shown in the Apps tab under "For the whole PC". The state is read without administrator rights; whatever is ticked goes into one script, so Windows asks once.

| Entry | What changes | Why |
|---|---|---|
| Telemetry (recommended) | `DiagTrack` Disabled; tasks `Customer Experience Improvement Program\Consolidator`, `UsbCeip`, `Feedback\Siuf\DmClient`, `DmClientOnScenarioDownload` off | As WinUtil and Sophia do. Windows Insider builds stop working. Nothing else changes. On a PC that an organization manages it is offered but not recommended, as its tools may need it. |
| Program Compatibility Assistant | `PcaSvc` Disabled | It runs all the time, with about 17 MB of private memory, and only warns about old programs after they ran. |
| Windows Health and Optimized Experiences | `whesvc` Disabled | Only offered on desktop PCs, by the same check as location below: on laptops it also [runs the adaptive energy saver](https://windowslatest.com/2026/08/04/microsoft-denies-windows-11-is-spying-on-desktop-pcs-reveals-what-the-service-actually-does). Elsewhere it [records performance traces](https://www.tomshardware.com/software/windows/microsoft-adds-telemetry-to-monitor-windows-11-sluggishness-in-latest-beta-dev-builds-logs-reportedly-only-sent-when-users-submit-feedback) when Windows is slow, in `%SystemRoot%\Temp\DiagOutputDir\Whesvc`, and they are only sent with a report in Feedback Hub. |
| Intel ME WMI provider | `WMIRegistrationService` Disabled | Only company PC management reads it, and its provider logs WMI event 63 at every start. |
| Location service | `lfsvc` Disabled | Only offered on desktop PCs: the case type in the BIOS (`HKLM\HARDWARE\DESCRIPTION\System\BIOS`, `EnclosureType`) has to be a desktop's and there must be no battery, so a laptop with its battery out isn't taken for one. A laptop needs it for the automatic time zone and Find my device. |
| Windows AI components | `WSAIFabricSvc` Manual | As Win11Debloat does. It still starts when an AI feature needs it. |
| Mobile broadband search | task `WwanSvc\OobeDiscovery` off | Only PCs with a SIM card need it. |
| Offline maps | `MapsBroker` Disabled, tasks `Maps\MapsToastTask` and `MapsUpdateTask` off | Only keeps maps downloaded in Settings up to date. Microsoft lists it as [OK to disable](https://learn.microsoft.com/en-us/windows/iot/iot-enterprise/optimize/services). |
| Work Folders | feature `WorkFolders-Client` removed | Syncs with a company's file server. |
| SMB Direct | feature `SmbDirect` removed | File sharing over servers' RDMA network cards. Normal file sharing stays. |
| PowerShell 2.0 (recommended) | feature `MicrosoftWindowsPowerShellV2Root` removed | It lacks the protections of later versions, and Microsoft [has removed it](https://support.microsoft.com/en-us/topic/powershell-2-0-removal-from-windows-fe6d1edc-2ed2-4c33-b297-afe82a64200a) from newer versions of Windows. |
| SMB 1.0 | feature `SMB1Protocol` removed | Not recommended for removal by itself: Windows 10 and later [remove it](https://learn.microsoft.com/en-us/windows-server/storage/file-server/troubleshoot/smbv1-not-installed-by-default-in-windows) when it isn't used for 15 days, so where it is still there, an old network drive or scanner may need it. |
| Internet Explorer 11 | capability `Browser.InternetExplorer` removed | Only offered on Windows 10. [Edge's Internet Explorer mode](https://learn.microsoft.com/en-us/deployedge/edge-ie-mode) needs it. |
| Steps Recorder | capability `App.StepsRecorder` removed | Deprecated by Microsoft. |
| Windows Media Player Legacy | capability `Media.WindowsMediaPlayer` removed | A few old programs play their videos through it. |
| WordPad | capability `Microsoft.Windows.WordPad` removed | Deprecated by Microsoft. |
| Apps for new accounts | provisioned packages of the apps on the list that this account doesn't have | See below. |

Undo sets each service back to how it was, starts it if it starts with Windows, and turns the tasks on again. The features come back in Windows Features, the capabilities in Optional features.

### Apps Windows keeps for new accounts

`src/provisioned.rs`. Windows installs its provisioned packages in every new account.

- They are read without administrator rights, from the subkeys of `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications`. `PackageManager.FindProvisionedPackages` would need them.
- Removing an app removes its provisioned package too, with `Dism.exe /Remove-ProvisionedAppxPackage`. Accounts that already have the app [keep it](https://learn.microsoft.com/en-us/powershell/module/dism/remove-appxprovisionedpackage).
- When the administrator rights are declined, the app still goes from the signed-in account.
- For the signed-in account it changes nothing else: since Windows 10 version 1703 a feature update doesn't bring back an app that was uninstalled there.

### Old Windows updates

`src/old_updates.rs`, the button "Clean up Windows" under Free up space. Windows' own task removes replaced versions of its files only after 30 days and stops after an hour; [`/StartComponentCleanup`](https://learn.microsoft.com/en-us/windows-hardware/manufacture/desktop/clean-up-the-winsxs-folder) does it at once. The size isn't known beforehand, so the result says how much room it made.

## Still open: needs administrator rights (one UAC prompt, like Clear DNS cache)

### Services

Most candidates are already set to Manual and only start when something needs them, so turning them off gains nothing.

| Service | On the PC that was checked | Suggestion |
|---|---|---|
| `TrkWks` (Distributed Link Tracking) | Automatic, running | Optional. It does nothing useful on a home PC. |

Leave these services alone:

| Service | Why |
|---|---|
| `SysMain`, `WSearch` | Search and start-up times would suffer. |
| `Spooler` | Printing, including Microsoft Print to PDF. |
| The Xbox services | Saved games depend on them. They are already Manual. |
| `dmwappushservice` | Intune and other device management need it. |
| `DPS` | Automatic. It runs the troubleshooters. |
| `WerSvc` | Already Manual. |
| `WlanSvc` | Wi-Fi, even on a desktop PC with a cable, as a fallback. |

### Scheduled tasks

Sophia also turns off these tasks (`Consolidator` and `UsbCeip` are built in, with Telemetry):

| Task | What it is |
|---|---|
| `Proxy`, `MareBackup` | Telemetry |
| `StartupAppTask` | Checks start-up apps |
| `Microsoft-Windows-DiskDiagnosticDataCollector` | Disk diagnostics |

Don't turn off **Microsoft Compatibility Appraiser**. Windows Update uses its data to decide whether a PC gets a feature update, so an update app shouldn't touch it.

### Optional Windows features (DISM)

| Feature | Windows | Note |
|---|---|---|
| XPS Viewer | 10 only | |
| Recall | 11, Copilot+ PCs only | |

### More settings from Win11Debloat

- `PreventDeviceMetadataFromNetwork` (an HKLM policy) stops Windows from fetching makers' apps for connected devices.
- The HKCU part of `Disable_Windows_Suggestions` is built in, as part of the entry "Windows ads" (see above).

## Looked at: why start-up programs come late

Read from the event log `Microsoft-Windows-Shell-Core/Operational` on a Windows 11 Pro 26H2 PC, for eight sign-ins in
December 2026:

- Windows is done with its own part of the sign-in after 1 to 3 seconds. The first program of the `Run` keys still only
  starts after 14 to 22 seconds. For 12 to 19 of these, nothing but waiting is in the log.
- Then File Explorer starts the programs one after another: `HKLM`, `HKCU`, the Startup folder. Going by the times, it
  goes on with the next one once the last one is ready for input, as `WaitForInputIdle` tells. A program that loads for
  7 seconds before that holds up everything behind it for 7 seconds.
- Services and programs started by a scheduled task aren't part of that queue.

Microsoft only says that the system
[may delay these programs and promises no order](https://learn.microsoft.com/en-us/windows/win32/setupapi/run-and-runonce-registry-keys).
The reason is [the first seconds on the desktop](https://devblogs.microsoft.com/oldnewthing/20160502-00/?p=93395): with
everything starting at once, not even Start would open.

The tweak that goes around for it sets `StartupDelayInMSec` and `WaitforIdleState` to 0 under
`HKCU\Software\Microsoft\Windows\CurrentVersion\Explorer\Serialize`. Microsoft documents neither value. On throwaway PCs
that start three tiny programs, Explorer read its first list of programs this long after its own start, for two
sign-ins each:

| Set to 0 | Windows 10 22H2 | Windows 11 26H2 |
|---|---|---|
| neither | 15.9 and 16.3 s | 31.9 and 29.1 s |
| only `StartupDelayInMSec` | 7.2 and 6.8 s | 24.7 and 31.2 s |
| only `WaitforIdleState` | 16.6 and 17.1 s | 18.0 and 19.0 s |
| both | 7.1 and 6.2 s | 8.9 and 7.8 s |

Windows 10 waits for about 10 seconds, and its `explorer.exe` doesn't contain the name `WaitforIdleState`. Windows 11
also waits for the PC to have little to do, so it takes both. On the PC above, both brought the wait down to 0, and all
programs were open after 6 to 7 seconds instead of 28 to 49. These are only two sign-ins, and other settings had changed
by then too. Whether the desktop stutters meanwhile wasn't measured, nor was a PC with a hard disk.

**Set up** offers it as optional, and only with Windows on an SSD: on a slower disk, programs that all start at once are
what the wait is there for. Turning off programs nobody needs at sign-in, as **Startup apps** does, shortens the queue
as well. Update Check itself says it is ready first thing when it starts and holds up the next program for about 0.1
seconds.

## Deliberately left out

| What | Why |
|---|---|
| PC makers' tools: MSI Center, Lenovo Vantage (`E046963F.LenovoCompanion`), MyASUS, Dell SupportAssist, HP Support Assistant, OMEN Gaming Hub | They deliver drivers, BIOS updates, and fan and battery settings. |
| The system package `MicrosoftWindows.Client.CoreAI` | Removing it, as WinUtil does, changes Windows itself. |
| `Microsoft.Windows.Photos` | Most people open their pictures with it. WinUtil removes it. |
| Other services WinUtil changes: `CscService`, `StorSvc`, `SharedAccess`, `WerSvc`, `WSearch` | Most only start when something needs them, so turning them off saves nothing. Search in Start and File Explorer needs `WSearch`. |
| Hibernation, background apps, `DisableWpbtExecution` (programs PC makers put into the BIOS) | They cost something in daily use, or only matter on a few PCs. |
| Windows Fax and Scan | Removing it has [kept Windows from starting](https://techcommunity.microsoft.com/discussions/windowsinsiderprogram/windows-10-22h2-can-be-rendered-unbootable-if-windows-fax-and-scan-is-removed/3657744): the 32-bit Windows 10 22H2, and by one report of November 2026 a 64-bit Windows 11 26H2 too. It only takes up about 18 MB. |
| Math Recognizer | It takes up about 32 MB, and once it is gone, Optional features [no longer lists it](https://www.tenforums.com/threads/option-to-re-add-re-install-math-input-panel.150106/) for installing again. |
| Reserved storage | Windows needs the room for its next big update, and it would have to be turned on again before. |
| `/ResetBase` when cleaning up after updates | Installed updates could no longer be uninstalled. |
| Frameworks and extensions: `Microsoft.Advertising.Xaml`, VCLibs, the codec extensions (AV1, HEVC, HEIF and others) | Other apps need them. |
| Bought games, such as `Microsoft.MinecraftUWP` and the Minecraft Launcher (`Microsoft.4297127D64EC6`) | They were bought. |
| Dolby Access, Realtek Audio Console, NVIDIA Control Panel | They come with the drivers. |
| Edge Legacy (`Microsoft.MicrosoftEdge`) and the old Cortana (`Microsoft.Windows.Cortana`) | System packages that can't be removed. |
| `Microsoft.StorePurchaseApp`, `Microsoft.BioEnrollment`, `Microsoft.Appconnector` | Windows needs them. |
| Adobe AIR, Bonjour | AIR is still kept up to date, by Harman. Printers and iTunes use Bonjour. |
