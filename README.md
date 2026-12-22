# Update Check

**Your weekly Windows update routine in one small app.** Update Check reminds you once a week and walks you
through everything a PC needs to stay up to date and secure: Windows Update, drivers, graphics drivers,
Store apps and desktop apps, virus protection, disk space and backups. It looks up what is actually waiting,
so you see at a glance which steps matter this week.

<p align="center">
  <a href="https://github.com/Zorakidd/UpdateCheck/releases/latest/download/UpdateCheck.exe"><img src="https://img.shields.io/badge/Download-UpdateCheck.exe-2563eb?style=for-the-badge&logo=windows&logoColor=white" alt="Download UpdateCheck.exe" height="40"></a>
</p>
<p align="center">
  Windows 10 and 11, 64-bit · free and open source · no installer, no account, no admin rights<br>
  <a href="https://github.com/Zorakidd/UpdateCheck/releases/latest">What's new</a> ·
  <a href="https://github.com/Zorakidd/UpdateCheck/releases">All versions</a>
</p>

<p align="center">
  <img src="docs/checklist.png" width="460" alt="The weekly checklist: Windows Update with one update waiting, optional driver updates with nothing waiting, and the graphics driver up to date">
</p>

## What it does

- **A checklist for the week.** Tick off each step as you go. **Open** takes you straight to the right
  settings page or app. The list starts fresh every week on the day you choose.
- **Shows what's waiting.** Windows Update, optional driver updates and your desktop apps say how many
  updates are queued, for example "2 upgrades waiting", and each step ticks itself off when there are none.
  So do Graphics drivers when NVIDIA's driver is up to date, Microsoft Defender when its protection updated
  within a day, Free up space with 20 GB or more free, Preinstalled apps once none are left, and Firewall once
  no removed program is still allowed through.
- **Graphics drivers.** Lists your NVIDIA, AMD or Intel graphics with the installed driver, tells you when
  NVIDIA has a newer one, and opens NVIDIA App, AMD Software or Intel Graphics Software for you.
- **Removes apps you never use.** Preinstalled apps such as Solitaire, the MSN apps or Clipchamp, removed
  for your account in one go. Apps you want to keep, you set aside with **Ignore**.
- **Tidies up.** Shows what takes up space and memory, what starts with Windows or on a schedule, what Windows
  notes down about you, and what the firewall still lets through for programs long gone. Before anything is done
  it says what happens, what it brings and what you lose, and nearly all of it can be undone.
- **Sets up a new PC** (beta). The drivers for your hardware, dark mode and a tidier taskbar in one click
  each, the usual apps installed with winget, and what to set in Settings and in your apps, ticked off once.
- **Knows your PC.** Maker and model, processor, memory, graphics, drives, Windows version, BIOS, Secure
  Boot and TPM, ready to copy for a support chat or a parts shop, plus everything plugged in.
- **Fixes Windows.** Checks and repairs Windows' system files, and resets USB sticks and memory cards that
  act up.
- **Stays out of your way.** It reminds you only while this week's list is unfinished, at most once a day,
  and never while a game or a presentation fills the screen.
- **Keeps itself up to date** with the releases published here, each checked before it is installed.

## Get started

1. **[Download UpdateCheck.exe](https://github.com/Zorakidd/UpdateCheck/releases/latest/download/UpdateCheck.exe)**
   (about 12 MB). If your browser asks whether to keep the file, choose **Keep**.
2. **Move it to a folder where it can stay,** such as Documents or `%LOCALAPPDATA%\Programs\Update Check`.
   Not Program Files: the app replaces its own .exe when it updates itself, which it can't do there.
3. **Start it.** The app isn't signed with a paid certificate, so Windows may say *Windows protected your
   PC* the first time. Click **More info**, then **Run anyway**.
4. **Say yes to the weekly reminder,** and Update Check starts with Windows and comes back each week at the
   time you set. You can change the day and time, and switch the reminder off, at any time.

## Using it

### Checklist

- Click anywhere on a step to tick it off. The header counts the weeks you finished in a row, and each step
  says when you last did it if it has been a while.
- **Settings** has the reminder day and time, light and dark mode, and lets you add, remove and reorder
  steps. A removed step comes back with **Undo** or Ctrl+Z.
- The Windows Update and driver steps name what is waiting, and mark what Windows only offers as optional.
- The Windows Update step also says when Windows last installed updates, and stays open while Windows waits
  for a restart to finish installing them. Driver updates include firmware, which on many brand PCs means
  the BIOS. If Windows gives no clear answer, a step says nothing rather than guess.
- **Free up space** says how much room is left on the drive Windows is on, and stands out below 20 GB, about
  what Windows needs to install a new version of itself. It also counts the temporary files nothing has used
  for a day, and **Clean up** deletes them. Files an app still has open are left.
- The counts are looked up again when you come back to the window after installing something. Desktop
  apps counts again as soon as winget is through, even while its window stays open.
- winget lists some upgrades that `winget upgrade --all` then skips, such as one whose new version comes
  with another kind of installer. Whatever is still there once winget is through stays named under Desktop
  apps but no longer counts, so the step can be ticked off. A newer version counts again.

### Apps

- The **Apps** tab lists the apps that came with Windows or the PC and that hardly anyone uses, the ones
  worth removing first. **Select recommended** ticks those, **Select all** every app on the tab. Calculator,
  Photos, Notepad and everything Windows needs are never offered.
- That covers Windows 10 and 11: retired Microsoft apps, Widgets, the games and trials that come with a new
  PC and what PC makers add to welcome you or register the PC. Their tools for drivers, updates, fans or the
  battery are never offered. Streaming and social apps such as Netflix or TikTok are offered, but never
  picked for you.
- **Remove selected** asks first, then removes the ticked apps for your account only. The Microsoft Store
  has every one of them if you want one back.
- **Windows ads** is part of Windows, so ticking it turns off instead, for your account only: ads, tips and
  suggested apps in Start, Settings and File Explorer, and the games Windows quietly installs, so the removed
  ones don't come back, as well as personalized ads in apps, your language list for websites and results from
  your Microsoft or work account in search. It is recommended, and once off it is gone from the list like a
  removed app.
- **Resume**, which continues on the PC what you had open on your phone, is part of Windows and can't be
  removed. Ticking it turns it off for your account, as its switch in Settings does, and ends
  `CrossDeviceResume.exe`. Windows starts that again at every sign-in anyway, so the app ends it each time it
  starts with Windows. **Turn on** at the end of the tab brings it back.
- **Startup apps** lists which of Discord, Steam, Spotify, Ubisoft Connect, OneDrive, Microsoft Teams and
  Microsoft Edge start with Windows, which makes signing in slower. Ticking it turns them off at startup, as
  Task Manager does: they stay installed and still open when you start them. OneDrive is left alone while
  you are signed in to it, since only it can open your files that are online only. **Turn on** at the end
  of the tab brings back the ones turned off here.
- **For the whole PC** lists services, scheduled tasks and optional features of Windows that most PCs never
  need: Telemetry (recommended), Program Compatibility Assistant, Intel's ME WMI provider, the location
  service (only on desktop PCs, as laptops need it for the time zone and Find my device), Windows'
  AI components (set to start only when a feature asks for them), the search for a mobile data modem, offline
  maps, Work Folders and SMB Direct. They belong to every account, so Windows asks once for administrator rights,
  however many are ticked. Services and tasks are turned off, and **Turn on** at the end of the tab brings
  them back; Work Folders and SMB Direct are removed and come back in Windows Features. Printing, search,
  Wi-Fi and the Xbox services are never offered.
- Microsoft Edge (where Windows allows it, in the European Economic Area), OneDrive, trial software and
  what Windows leaves behind, such as PC Health Check, can only be removed in Windows' Settings, so the tab
  tells you step by step how.
- **Ignore** keeps an app: it is no longer offered or counted, and is listed at the end of the tab with
  **Show again**.

### Set up (beta)

The **Set up** tab is in beta and shows once you turn it on under **Beta** in **Settings**. It is for a new
PC, or one just reset, and is done once, best from the top down. What the app can see ticks itself off; the
rest you tick off yourself.

- **Drivers**: first AMD's or Intel's chipset driver for your processor, then NVIDIA App or AMD Software for
  your graphics. winget doesn't have them, so **Download** opens the maker's page.
- **Windows**, in the order Settings lists them: night light, sound, network, dark mode, the arrows on
  shortcuts, search on the taskbar as an icon with its label (Windows 11), the Task view button and Delivery
  Optimization. **Turn on**, **Change** and **Hide** make dark mode and the taskbar changes as Settings does,
  for your account; **Open** opens the page for the others. Hiding the shortcut arrows takes administrator
  rights, is for every account, and shows fully after you sign in again.
- **Apps**: Discord, Firefox in your Windows language, Spotify, Steam and Ubisoft Connect, plus Razer Synapse
  or Logitech G HUB while one of their devices is plugged in. Tick the ones you want, and **Install
  selected** has winget install them one after another in a window of its own.
- **App settings**: what to set in the Microsoft Store, and in AMD Software, Firefox and NVIDIA App once they
  are installed. Steam's **Change** makes its settings itself, as Steam writes them, for every account
  signed in on the PC: it no longer starts with Windows, Remote Play and Broadcasting are off, and the
  library uses Low bandwidth mode and Low performance mode without community content. Steam keeps these
  settings on the PC rather than with your account, so a new PC starts with its defaults. If Steam is open,
  it closes first and opens again afterwards.

### Tidy up

- Each area opens its own page: **Space**, **Memory**, **Startup**, **Schedule**, **Power**, **Privacy** and
  **Firewall**. What suits almost everyone comes first and can be done in one go. The rest is your choice, with
  what speaks for and against it.
- Nothing happens on the first click. A question says in plain words what happens, what it brings, what you lose
  and the way back, and marks in red what can't be undone, such as deleted files.
- **Changes** lists everything Update Check changed on this PC, with **Undo** for all that can be put back. If
  something else has changed the same setting since, Undo leaves it alone.
- **Memory** only shows what is running. Close a program yourself if you don't need it.
- Virus protection, the firewall itself, security updates and drivers are never offered to be turned off.

### PC info

- **Show details** adds each memory module's maker, part number and speed, the processor's cores and
  caches, the graphics memory and every drive with its volumes. **Copy to clipboard** puts it all in plain
  text.
- *Is the BIOS up to date?* Nothing on the PC can tell, so the tab shows how old the BIOS is. **Find BIOS
  updates** opens Dell's, HP's or Lenovo's support site, which finds your PC's downloads by itself, Windows
  Update on a Surface, or else a web search for your model's BIOS.
- A PC built from parts goes by its mainboard, also where whoever built it entered their company or
  anything else as the maker and model.
- **Show connected devices** lists displays, keyboards and mice, audio, cameras, controllers, drives,
  phones and printers, says whether each is connected by USB or Bluetooth and points out a missing driver.

### When Windows misbehaves

These tools are at the end of **Settings**. They ask for administrator rights.

- **Clear DNS cache** forgets the website addresses Windows remembered, for when a site won't load or opens
  the wrong page. It is harmless: the next visit to a site looks its address up again.
- **Check system files** runs System File Checker (`sfc /scannow`). **Repair Windows** first repairs
  Windows' own copy of its files with DISM, then checks the system files.
- **Reset a USB drive** erases a USB stick or memory card and sets it up as one empty drive, for when it
  shows the wrong size, won't format or still holds an old Windows installer. Since erasing can't be undone,
  only USB drives and memory cards are offered, you see what is on the drive first, and you type `ERASE` to
  confirm.

### Updates

Once a day Update Check looks for a new version here and installs it by itself, then restarts. Before it
does, it checks the download against the SHA-256 fingerprint GitHub publishes for it, and doesn't install a
download that doesn't match. **Settings** shows the version you have, and **Check now** looks right away.

### Keyboard

Tab moves between controls, Space or Enter presses one, Page Up, Page Down, Home and End scroll, Escape goes
back, and Ctrl+Z undoes removing a step.

## Privacy

- No account, no ads, no telemetry.
- The app itself contacts only GitHub, at most once a day to look for its own updates, and NVIDIA's driver
  search if your PC has NVIDIA graphics. winget and Windows Update reach their own servers as usual.
- Your checklist and the logs stay on your PC, in the folder `UpdateCheck` in your Downloads folder.

## Uninstall

Turn off the **Automatic reminder** switch at the bottom of the window, which removes Update Check from
Windows startup. Then delete `UpdateCheck.exe` and the folder `UpdateCheck` in your Downloads folder.

## For IT

- **Policy.** Set the DWORD `DisableSelfUpdate` to `1` under `HKLM\SOFTWARE\Policies\UpdateCheck`, by Group
  Policy Preferences, an Intune script or any other way of setting a registry value, to roll out new
  versions yourself. The app then never contacts GitHub, and Settings says that your organization keeps it
  up to date.
- **Rights.** Nothing needs administrator rights except Check system files, Repair Windows, Clear DNS cache and Reset a USB
  drive, which ask through UAC. The reminder is a per-user sign-in entry (`HKCU\...\Run`) and a per-user
  Task Scheduler task, `UpdateCheck (<user name>)`, both running `UpdateCheck.exe --check`, so several users
  on one PC each have their own. They are re-registered if the .exe moves. Apps are only ever removed for
  the signed-in user. **Windows ads** sets `SilentInstalledAppsEnabled`, `OemPreInstalledAppsEnabled` and
  `PreInstalledAppsEnabled` in `HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager` to `0`,
  and the values Win11Debloat's `Disable_Windows_Suggestions.reg` sets under `HKCU` (listed in `src/apps.rs`)
  as well, plus `Enabled` in `HKCU\...\CurrentVersion\AdvertisingInfo`, `IsMSACloudSearchEnabled` and
  `IsAADCloudSearchEnabled` in `HKCU\...\CurrentVersion\SearchSettings` to `0` and `HttpAcceptLanguageOptOut`
  in `HKCU\Control Panel\International\User Profile` to `1`, the values Settings writes. Setting them to `1`
  and deleting `HttpAcceptLanguageOptOut` undoes it. **Startup apps** writes what Task Manager does: for a
  sign-in entry in `HKCU\...\CurrentVersion\Run`, the binary value of the same name in
  `HKCU\...\CurrentVersion\Explorer\StartupApproved\Run` (`03 00 00 00` and the time, `02` and zeros to turn
  it on); for a Store app's startup task, `State` under `HKCU\Software\Classes\Local Settings\...\AppModel\
  SystemAppData\<package family>\<task>` (`1` off, `2` on). The entries it turned off are listed in
  `startup-apps.txt` beside the checklist. **Resume** sets `IsResumeAllowed` in
  `HKCU\Software\Microsoft\Windows\CurrentVersion\CrossDeviceResume\Configuration` to `0` (`1` to turn it on),
  the value Settings writes. Neither that nor the policy `Connectivity/DisableCrossDeviceResume` keeps Windows
  from starting `CrossDeviceResume.exe` at sign-in, and nothing can stand in for the program: its package
  (`MicrosoftWindows.Client.CBS`) uses Trusted Launch, so Windows only runs the programs its signed catalog
  lists and refuses any other with "The parameter is incorrect". So while the value is `0`, the app ends the
  process at every start. The parts **for the whole PC** are read without administrator rights, from
  `Start` under `HKLM\SYSTEM\CurrentControlSet\Services\<service>`, from the Task Scheduler and from the
  feature's file in `System32`. Changing them runs one PowerShell script as administrator that calls
  Windows' own programs: `sc.exe config` and `stop` (Telemetry, the compatibility assistant, the ME provider
  location and offline maps to Disabled, the AI components to Manual), `schtasks.exe /Change /DISABLE` (the
  telemetry tasks `Customer Experience Improvement Program\Consolidator` and `UsbCeip`, `Feedback\Siuf\DmClient`
  and `DmClientOnScenarioDownload`, `WwanSvc\OobeDiscovery`, and `Maps\MapsToastTask` and `MapsUpdateTask`) and `Dism.exe /Disable-Feature` for the
  features. Turning on sets each service back to how Windows ships it and starts it, and turns the tasks on
  again. **Clean up** under Free up space
  deletes the files in `%TEMP%` created, changed and last opened more than a day ago, and the folders that
  leaves empty. It doesn't follow links, and leaves `%TEMP%` alone unless it is a folder named `Temp` or `Tmp`,
  or one inside it.
  On **Set up**, dark mode sets `AppsUseLightTheme` and `SystemUsesLightTheme` in
  `HKCU\...\CurrentVersion\Themes\Personalize` to `0`, the search label `SearchboxTaskbarMode` in
  `HKCU\...\CurrentVersion\Search` to `3`, and Task view `ShowTaskViewButton` in
  `HKCU\...\CurrentVersion\Explorer\Advanced` to `0`, each followed by the `WM_SETTINGCHANGE` Settings sends.
  The shortcut arrows get `29` in `HKLM\...\CurrentVersion\Explorer\Shell Icons` set to
  `%SystemRoot%\System32\shell32.dll,-50`, an empty icon, by `reg.exe` as administrator, followed by
  `SHChangeNotify(SHCNE_ASSOCCHANGED)`. Deleting the value brings them back at the next sign-in.
  **Install selected** runs `winget install --id <package> --exact --source winget
  --accept-package-agreements --accept-source-agreements` for each app in a console, as the signed-in user;
  installers that need administrator rights ask through UAC. Whether the tab shows is kept as `setup_tab`
  under `settings` in the checklist file, and what was ticked off by hand as `setup_done`.
- **Network.** Requests go through WinHTTP with the PC's proxy settings and Windows' certificate store.
- **Updates.** Each release is built from this repository's code by GitHub Actions. The app installs a new
  version only after checking it against the SHA-256 digest GitHub publishes for the download.
- **Files.** `UpdateCheck` in the user's Downloads folder (the known folder, wherever it was moved) holds
  `state.json` (the checklist), `changes.json` (what the app changed, with the exact values from before, for
  the Changes page), `update-check.log` (warnings and errors), `removed-apps.log` (what the Apps tab removed)
  and `startup-apps.txt` (the startup apps it turned off). The logs are kept to about 1 MB and 256 KB, with
  the previous log beside each as `.log.1`.
- **Tidy up > Space.** Deletes for good, after a preview, and only older files: what nothing has created, changed
  or opened in the account's temp folder for a day, and what hasn't changed for a week in
  `%LOCALAPPDATA%\CrashDumps`, `%APPDATA%\Code\Crashpad\reports` and `%APPDATA%\Code\CachedExtensionVSIXs`. As a
  choice of its own, never among "Clean up all": the shader caches of NVIDIA, AMD, Intel and Direct3D (a month)
  and the Recycle Bin of all drives. It doesn't follow links out of these folders, and leaves files alone that a
  program has open. Folders of 500 MB and more that only you can judge, such as Downloads, CurseForge, Spotify's
  music cache or AI models, are listed with their size and an **Open** button and never cleaned up from here.
- **Tidy up > Memory.** Asks Windows for the running programs twice, a second apart, and lists what they use:
  memory (private bytes, so nothing shared is counted twice) and processor time across all cores. What runs from
  one program's folder is counted together, and a script goes by the program that started it. It only shows this
  and never closes anything.
- **Tidy up > Startup.** Lists the `Run` keys of `HKCU` and `HKLM` (64 and 32 bit), both startup folders and the
  startup tasks of Store apps, with the memory each program uses at the moment (private bytes). A switch writes
  what Task Manager writes, the entry's value below `...\Explorer\StartupApproved\Run`, `Run32` or
  `StartupFolder`. Entries for all users need administrator rights and ask through UAC. The entry itself is never
  deleted, and virus protection has no switch.
- **Tidy up > Schedule.** Lists the tasks in Task Scheduler that start another maker's program by themselves and
  have run before, with when they do. Tasks under `\Microsoft\` are never listed. A switch turns the task off or on
  with `schtasks.exe /Change`, as administrator, and never deletes it. What brings security updates for a browser,
  belongs to the graphics driver or to virus protection has no switch.
- **Tidy up > Power.** Hibernation runs `powercfg /hibernate on` or `off`, its file's size `powercfg /hibernate /type
  full` or `reduced`, and fast startup is `HiberbootEnabled` in
  `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Power`. All three need administrator rights and ask
  through UAC. The power plan switches between Windows' own Balanced and High performance. Nothing here is
  recommended, and on a PC with a battery hibernation is listed as better left on.
- **Tidy up > Privacy.** For the signed-in user, with the values Windows' Settings writes, never a policy, and
  only after a preview of what happens, what it brings and what is lost: `RestrictImplicitTextCollection`,
  `RestrictImplicitInkCollection` and `TrainedDataStore\HarvestContacts` in
  `HKCU\Software\Microsoft\InputPersonalization` with `AcceptedPrivacyPolicy` in
  `HKCU\Software\Microsoft\Personalization\Settings` (typing and inking), `Start_TrackProgs` in
  `...\Explorer\Advanced` (app launches), `NumberOfSIUFInPeriod` and `PeriodInNanoSeconds` in
  `HKCU\Software\Microsoft\Siuf\Rules` (feedback requests), `IsDynamicSearchBoxEnabled` in
  `...\CurrentVersion\SearchSettings` (search highlights) and `HasAccepted` in
  `HKCU\Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy` (online speech recognition).
- **Tidy up > Firewall.** Reads the rules in
  `HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules` and lists those
  that let a program through whose file is gone. It leaves out what is on a drive that isn't there or isn't a
  fixed one, everything in the Windows folder, Store apps, blocking rules, and any rule with a part it doesn't
  know. Removing goes by the rule's ID, never its name, asks once through UAC and checks again that the file is
  missing and the rule is unchanged. The whole rule is written down first, and undo makes it again under a new ID.
- **Undo.** Before the app changes a setting, service, scheduled task or firewall rule, it writes down what is
  there. Tidy up > Changes lists everything with an Undo button that puts exactly that back, and leaves alone what
  was changed again since. What can't be brought back, such as the data of a removed app, is marked there.

## Build it yourself

See [DEVELOPMENT.md](DEVELOPMENT.md). Update Check is licensed under the [MIT License](LICENSE).
