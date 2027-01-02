# Update Check

**Your weekly Windows update routine in one small app.** Update Check reminds you once a week and walks you
through everything a PC needs to stay up to date and secure: Windows Update, drivers, graphics drivers,
Store apps and desktop apps, virus protection, disk space and backups. It looks up what is actually waiting,
so you see at a glance which steps matter this week.

<p align="center">
  <a href="https://github.com/Zorakidd/UpdateCheck/releases/latest/download/UpdateCheck.exe"><img src="https://img.shields.io/badge/Download-UpdateCheck.exe-2563eb?style=for-the-badge&logo=windows&logoColor=white" alt="Download UpdateCheck.exe" height="40"></a>
</p>
<p align="center">
  Windows 10 and 11, 64-bit · free and open source · no installer, no account, runs without admin rights<br>
  <a href="https://github.com/Zorakidd/UpdateCheck/releases/latest">What's new</a> ·
  <a href="https://github.com/Zorakidd/UpdateCheck/releases">All versions</a>
</p>
<p align="center">
  For developers: <a href="https://github.com/Zorakidd/UpdateCheck/releases/latest/download/UpdateCheckDeveloper.exe">UpdateCheckDeveloper.exe</a>,
  the same app that also shows which folders take the most room and turns on file extensions
</p>

<p align="center">
  <img src="docs/checklist.png" width="460" alt="The weekly checklist: Windows Update, optional driver updates and the graphics driver are ticked off, Store apps and desktop apps are still to do">
</p>

## What it does

- **A checklist for the week.** Tick off each step as you go. **Open** takes you straight to the right
  settings page or app. The list starts fresh every week on the day you choose.
- **Shows what's waiting.** Windows Update, optional driver updates and your desktop apps say how many
  updates are queued, for example "2 upgrades waiting", and each step ticks itself off when there are none.
  A tick stays for the week, and what comes in after it shows as "1 new upgrade since".
  So do Graphics drivers when NVIDIA's driver is up to date, Microsoft Defender when its protection updated
  within a day or another virus scanner takes its place, Free up space with 20 GB or more free and nothing left
  to clean up, Preinstalled apps once none are left, and Firewall once no removed program is still allowed
  through. Defender and Firewall stay open while Windows itself says that they need attention.
- **Graphics drivers.** Lists your NVIDIA, AMD or Intel graphics with the installed driver, tells you when
  NVIDIA has a newer one, and opens NVIDIA App, AMD Software or Intel Graphics Software for you.
- **Removes apps you never use.** Preinstalled apps such as Solitaire, the MSN apps or Clipchamp, removed
  for your account in one go. Apps you want to keep, you set aside with **Ignore**.
- **Tidies up.** Clears out temporary files, old crash reports and Spotify's cache, and what removed programs left
  in the firewall. Shows what Windows notes down about you, each with a switch. Before anything is done it says
  what happens, what it brings and what you lose, and all but deleted files can be brought back.
- **Tries not to slow your PC down.** Tweak collections such as [WinUtil](https://github.com/ChrisTitusTech/winutil)
  also have switches that can make a PC slower, for example one for the search index, after which searching takes
  much longer. Update Check leaves such switches out.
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
   (about 13 MB). If your browser asks whether to keep the file, choose **Keep**.
2. **Move it to a folder where it can stay,** such as Documents or `%LOCALAPPDATA%\Programs\Update Check`.
   Not Program Files: the app replaces its own .exe when it updates itself, which it can't do there.
3. **Start it.** The app isn't signed with a paid certificate, so Windows may say *Windows protected your
   PC* the first time. Click **More info**, then **Run anyway**.
   On some PCs with Windows 11, mostly new ones, [Smart App Control](https://support.microsoft.com/en-us/topic/what-is-smart-app-control-285ea03d-fa88-4d56-882e-6698afdb7003)
   is on. It blocks apps it doesn't know, has no **Run anyway** and can't make an exception for one app, so Update Check
   may not run there.
4. **Say yes to the weekly reminder,** and Update Check starts with Windows and comes back each week at the
   time you set. You can change the day and time, and switch the reminder off, at any time.

## Using it

### Checklist

- Click anywhere on a step to tick it off. The header counts the weeks you finished in a row, and each step
  says when you last did it if it has been a while.
- **Settings** has the reminder day and time, light and dark mode, and lets you add, remove and reorder
  steps. A removed step comes back with **Undo** or Ctrl+Z. While a contrast theme of Windows is on, the window has its
  colors instead of light or dark mode.
- The Windows Update and driver steps name what is waiting, and mark what Windows only offers as optional.
- The Windows Update step also says when Windows last installed updates, and stays open while Windows waits
  for a restart, such as after an update or a removal. Driver updates include firmware, which on many brand PCs means
  the BIOS. If Windows gives no clear answer, a step says nothing rather than guess, but Windows Update's still names a
  restart that is due.
- If a tuning guide or a program that blocks updates has turned Windows Update off, its step says so and turns
  it on again.
- **Free up space** says how much room is left on the drive Windows is on, and stands out below 20 GB, about
  what Windows needs to install a new version of itself. **Clean up** deletes the temporary files that haven't changed
  for a day, crash reports and VS Code's extension downloads older than a week, and what Spotify kept from playing.
  It lists all of it and asks first. Songs you downloaded in Spotify stay, and so do files an app still has open and
  the graphics that games prepare to start faster. **Clean up Windows** deletes the old versions of Windows' own files
  that updates replaced, and what is older than a week in Windows' Temp folders. It needs administrator rights, can
  take several minutes, and isn't offered again for a month.
- **Firewall** counts the removed programs that Windows still lets through. **Clean up** names them and takes their
  rules away. Everything that is still there stays allowed.
- The counts are looked up again when you come back to the window after installing something. Desktop
  apps counts again as soon as winget is through, even while its window stays open.
- After an account's first sign-in it can take Windows some minutes to set winget up. Until then Desktop apps says so,
  and **Open** has Windows do it first, which takes a second or two and no administrator rights. **Install selected**
  on the Set up tab does the same. The app counts the upgrades as soon as winget is there. If winget is only
  switched off, it says where to turn it on.
- A fresh Windows 10 comes with an App Installer from before winget, and some PCs have none. The app then offers **Get
  App Installer**: Windows gets it from Microsoft Store, about 210 MB, without the Store opening and without signing
  in there. The step and the Set up tab say how far it is, and **Cancel** stops it until Windows begins to install it.
  After that, the app goes on with what you were about to do. If it doesn't work, it says why, and where else to get
  App Installer. Closing the app doesn't stop Windows.
- Without the Microsoft Store, which some versions of Windows come without, the step for its apps says so and has no
  **Open**.
- winget lists some upgrades that `winget upgrade --all` then skips, such as one whose new version comes
  with another kind of installer. Whatever is still there once winget is through without an error stays named
  under Desktop apps but no longer counts, so the step can be ticked off. A newer version counts again. After an
  upgrade that failed or was cancelled, everything still there keeps counting.

### Apps

- The **Apps** tab lists the apps that came with Windows or the PC and that hardly anyone uses, the ones
  worth removing first. **Select recommended** ticks those, **Select all** every app on the tab. Calculator,
  Photos, Notepad and everything Windows needs are never offered.
- That covers Windows 10 and 11, and what a PC still carries from Windows 8: retired Microsoft apps, Widgets,
  the games and trials that come with a new PC and what PC makers add to welcome you or register the PC. Their
  tools for drivers, updates, fans or the battery are never offered. Streaming and social apps such as Netflix
  or TikTok are offered, but never picked for you.
- **Remove selected** asks first, then removes the ticked apps for your account; other accounts keep theirs.
  Where Windows also keeps an app ready for new accounts, it is taken out there too, for which Windows asks once
  for administrator rights. If you decline, the app still goes from your account. The Microsoft Store has most of
  them if you want one back. It may no longer have those Microsoft has retired, such as Paint 3D; the question
  names them. If the PC has no Microsoft Store, the question and the list of changes say so instead.
- **Windows ads** is part of Windows, so ticking it turns off instead, for your account only: ads, tips and
  suggested apps in Start, Settings, File Explorer and the Share window, notices about your account in Start, such
  as to back up to OneDrive, tips on the lock screen, and the games Windows quietly installs, so the removed ones
  don't come back, as well as personalized ads and offers, your language list for websites and results from your
  Microsoft or work account in search. It is recommended, and once off it is gone from the list like a removed app.
- **Resume**, which continues on the PC what you had open on your phone, is part of Windows and can't be
  removed. Ticking it turns it off for your account, as its switch in Settings does, and ends
  `CrossDeviceResume.exe`. Windows starts that again at every sign-in anyway, so the app ends it each time it
  starts with Windows.
- **OneDrive** can be removed while nobody is signed in to it and no files are kept in it. It goes with Microsoft's
  own uninstaller, which asks for administrator rights, together with the OneDrive Photos app that newer versions
  bring along. The app then clears away what the uninstaller leaves behind.
- **Copilot**, which the Microsoft 365 (Office) app has turned into, is a program every account on the PC shares.
  Removing only the app Windows lists for it would leave the program itself behind, more than 1.5 GB. So it goes with
  Microsoft's own uninstaller, for every account and for new ones, for which Windows asks once for administrator
  rights. Installed Office apps stay.
- **Startup apps** lists which of Discord, Steam, Spotify, Ubisoft Connect, OneDrive, Microsoft Teams and
  Microsoft Edge start with Windows, which makes signing in slower. Ticking it turns them off at startup, as
  Task Manager does: they stay installed and still open when you start them. OneDrive is left alone while
  you are signed in to it, since only it can open your files that are online only.
- **For the whole PC** lists services, scheduled tasks, optional features and old extras of Windows that most PCs
  never need, where the PC has them: Telemetry (recommended, except on a PC that an organization manages, which may
  need it), Program Compatibility Assistant, Windows Health and Optimized Experiences (only on desktop PCs, as it
  runs the adaptive energy saver on laptops), Intel's ME WMI provider, the location service (only on desktop PCs, as
  laptops need it for the time zone and Find my device), Windows' AI components (set to start only when a feature
  asks for them), the search for a mobile data modem, offline maps, Work Folders, SMB Direct, PowerShell 2.0
  (recommended), SMB 1.0, Internet Explorer 11 (only on Windows 10),
  Steps Recorder, Windows Media Player Legacy and WordPad. They belong to every account, so Windows asks once for
  administrator rights, however many are ticked. Services and tasks are turned off and gone from the tab, and
  **Undo** under Settings > Changes turns them on again. The features and extras are removed, some of them only at
  the next restart. Windows Features or Optional features in Windows installs them again, as the question says.
  **Apps for new accounts** are those you don't have but Windows would install in every new account. Printing, search,
  Wi-Fi and the Xbox services are never offered.
- Some programs can only be removed in Windows' Settings, so the tab tells you step by step how:
  - Microsoft Edge (where Windows allows it, in the European Economic Area), and OneDrive while it is in use
  - Copilot, if it was installed from Microsoft's MSI file, as `winget install Microsoft.Copilot` and organizations do
  - trial software, and what Windows leaves behind, such as PC Health Check on Windows 11
  - programs their makers gave up, such as Flash Player, Silverlight, QuickTime, Skype and old versions of Java
  - programs that come along with other downloads and that Malwarebytes lists as unwanted, such as OneLaunch
- **Ignore** keeps an app: it is no longer offered or counted.
- **Turned off** and **Ignored** at the end of the tab open with a click. **Turn on** brings back Resume and
  the startup apps, and **Show again** offers an app you ignored once more.
- **Privacy** opens a page with what Windows notes down about you or shows you unasked. **Turn off
  recommended** at the top turns off in one go what suits almost everyone; the rest is your choice, with what speaks
  for and against it.
- Nothing happens on the first click. A question says in plain words what happens, what it brings, what you lose
  and the way back, and marks in red what can't be undone. Virus protection, the firewall itself, security updates
  and drivers are never offered to be turned off.
- **Set back** appears where an old guide for faster games left something that slows Windows down or does nothing, such
  as a forced system clock or a limited receive window. It puts back what Windows ships with, for every account and with
  administrator rights, and Undo brings the old values back. [What it looks for and why](docs/tuning-leftovers.md).
- **Changes**, in **Settings**, lists what you turned off, removed, cleaned up or changed in Windows with Update
  Check, with **Undo** for all that it can put back. If something else has changed the same setting since, Undo
  leaves it alone. Every Windows account has its own list, so a change for the whole PC is undone in the account that
  made it, even if somebody else typed the administrator's password.

### Set up (beta)

The **Set up** tab is in beta and shows once you turn it on under **Beta** in **Settings**. It is for a new
PC, or one just reset, and is done once, best from the top down. What the app can see ticks itself off; the
rest you tick off yourself. **Apply all** makes every setting that needs nothing but a click on its own button, the
optional ones too. It lists them first, and there you can pick only the recommended ones. Windows then asks for
administrator rights once for all of them, and once more for the network driver. Each stays an entry of its own in the
list of changes.

- **Drivers**: first AMD's or Intel's chipset driver for your processor, then NVIDIA App or AMD Software for
  your graphics. winget doesn't have them, so **Download** opens the maker's page. If your PC has the network card
  Killer E3100G and uses the driver that comes with Windows, which is years older, **Install** puts Killer's own in its
  place. On the one PC it was measured on, 0.04 instead of 0.26 percent of the packets were lost while the line was
  full, at the same speed. It is one version, downloaded from Microsoft's update catalog and checked to be exactly the
  file the app knows. Windows asks for administrator rights once, and the network is gone for a few seconds. Undo
  removes the driver, and Windows goes back to its own.
- **Windows**, in the order Settings lists them: night light, your monitors' refresh rate, your headphones or
  speakers, your microphone, power, fast startup, where your files are saved, hidden files, the clipboard history,
  network, dark mode, the arrows on shortcuts, on Windows 11 the Start menu, the taskbar (on Windows 10 its Task view
  button, and how to turn off News and interests), the delay for startup apps, the shortcuts for Sticky Keys and
  Delivery Optimization. **Turn on**, **Show**, **Apply** and **Hide** make Night light's schedule, dark mode, hidden
  files, the clipboard history, the Start menu and the taskbar as Settings does, for your account; **Open** opens the
  page for the others. **Turn off** for Sticky Keys ends the questions that come up when you press Shift five times, or
  hold the right Shift or Num Lock for a few seconds, as happens in games: Windows then asks to turn on Sticky Keys,
  Filter Keys or Toggle Keys. The ones you use keep their shortcut. Night light is also set to strength 53. Windows may
  only take it up when you sign in again, and where you never used Night light, it is **Open** as well. Hiding the
  shortcut arrows and **Turn off** for fast startup and Delivery Optimization take administrator rights and are for
  every account; the arrows are fully gone after you sign in again.
  With Delivery Optimization off, updates come only from Microsoft, and your PC sends none on to others.
  After the sign-in, Windows holds the startup apps back for several seconds, so that the desktop runs smoothly first.
  **Turn off** for the startup app delay ends that from the next sign-in. It is optional and only offered with Windows
  on an SSD, as the desktop may stutter until the apps are open. Microsoft doesn't document it, so an update of Windows
  may end it.
  Windows often runs a new monitor at 60 Hz, even where it can do 144. **Raise** picks the highest rate at the
  resolution you use, never one Settings marks with an asterisk, as Windows lowers the resolution for those and
  the monitor stretches the picture. It then asks whether the picture looks right, and goes back by itself
  after 15 seconds without an answer.
  Windows keeps one device for sound and another for calls, as in Discord or Teams, which is why a call can
  end up on the wrong one. **Choose** lists your devices, and **Use this one** makes the one you picked both.
  Nothing changes before that. With a mixer that has a channel for each, leave them as they are.
  **Hidden files** and **Clipboard history** are optional. File Explorer then shows files and folders that are hidden,
  though not the ones Windows protects, and Windows key+V lists what you copied, which can be a password too. Windows
  forgets it with a restart, except for what you pinned.
  **Apply** for **Power** picks Windows' plan High performance and has the display go off after 3 minutes and the PC
  never sleep, for every account. It is optional, and only offered on a PC without a battery that has the plan. Windows
  then keeps the processor near full speed even with little to do, which takes more energy.
  **Fast startup** is optional as well. To start faster, Windows saves its core and the drivers when you shut down and
  goes on from there, so what went wrong in one of them lasts until you restart. Without it, shutting down is as
  thorough as a restart, and the PC takes longer to start. Hibernation stays as it is.
  The Start menu's **Apply** leaves your pinned apps and a list of all apps. Recently added and most used apps, recent
  files and websites go, and with them the recent files in File Explorer and in jump lists, as Windows has one switch
  for all three. The list needs a Windows 11 with the Start menu that shows all apps below the pinned ones; an older
  one has the list anyway. Tips and ads in Start go with Windows ads on the **Apps** tab.
  **Apply** sets the whole taskbar at once: icons in the middle, one for each app, on every display, with numbers and
  flashing, search as an icon with its label, and no Task view button. Only what differs is changed, and Undo under
  **Settings > Changes** brings it back. Some of it may show only after you sign in again. What is pinned stays as it
  is, as Windows lets only you change that. The Widgets button goes when you remove Widgets on the **Apps** tab.
  With a second drive in the PC, your files don't have to be on the one with Windows. **Choose** lists the drives
  with their free space, and **Move files** moves Documents, Downloads, Music, Pictures and Videos there, with
  everything in them. Windows and most programs save there from then on. A program that remembers the old folder, such
  as a browser or one that records videos, has to be shown the new one. Every file is copied first and deleted at the
  old place only once all are there, so nothing is lost if you cancel or something goes wrong. If you restart or shut
  down the PC meanwhile, Windows says that your files are still being moved, and you can go back and wait. The desktop,
  folders in OneDrive or at a place you chose yourself, and Update Check's own folder stay where they are. USB drives
  aren't offered, as your files would be gone whenever one is unplugged. Undo moves everything back. If Windows was
  reinstalled and your files are still on the other drive, their folder there is offered first, even if your account
  had another name then. Pick it, and they are in Documents, Pictures and so on again.
  The developer build also has **File extensions**, which shows files with their full names in File Explorer.
- **Apps**: Discord, Firefox in your Windows language, Spotify, Steam and Ubisoft Connect, plus Razer Synapse
  or Logitech G HUB while one of their devices is plugged in. Tick the ones you want, and **Install
  selected** has winget install them one after another in a window of its own, which says at the end whether
  something went wrong.
- **App settings**: what to set in the Microsoft Store if the PC has it, and in AMD Software, Firefox, NVIDIA App, Razer
  Synapse and Steam once they are installed. **Turn off** ends the Store's Video autoplay and Personalized
  experiences, best with the Store closed, and NVIDIA's notifications about rewards.
  Firefox's **Change** needs Firefox closed. It turns on strict tracking protection, HTTPS only and the signal
  that asks websites not to sell your data. Usage data, sponsored shortcuts, stories and suggestions, Firefox
  Suggest and search suggestions in the address bar go off, so the search engine no longer gets what you type
  there before you press Enter. All of it is in Firefox's own settings too. **uBlock Origin** opens the add-on's page
  in Firefox, as only you can add it. It is the only blocker here because
  [its makers advise against a second one](https://github.com/gorhill/uBlock#readme).
  **Patch** for Razer Synapse turns off services it brings along but works without: those for usage data, finding your
  games, diagnostics, showing your lighting to viewers of a stream, Screen Sync, Mood Analyzer and vibration that
  follows a game, and an updater that only updates itself. The ones for other lighting stay, and with Synapse 3 or
  Razer Cortex also the one that finds games, as both need it. Leave it if your profiles should switch with a game, or
  if you have a headset, seat cushion or controller with Razer Sensa. It takes administrator rights and is for every
  account, and Undo under **Settings > Changes** turns them on again. An update of Synapse may do that too, after which
  **Patch** is back.
  Steam's **Change** makes its settings itself, as Steam writes them, for every account
  signed in on the PC: it no longer starts with Windows and opens in the Library, chat times are in 24 hours,
  Remote Play, Broadcasting, smooth scrolling and the windows with news about games are off, and the library uses
  Low bandwidth mode and Low performance mode without community content. Downloads keep their full speed. A new
  PC starts with Steam's defaults for these. If Steam is open, it closes first and opens again afterwards.

### PC info

- **Show details** adds each memory module's maker, part number and speed, the processor's cores and
  caches, the graphics memory and every drive with its volumes. **Copy to clipboard** puts it all in plain
  text.
- *Is the BIOS up to date?* Nothing on the PC can tell, so the tab shows how old the BIOS is. **Find BIOS
  updates** opens Dell's, HP's or Lenovo's support site, which finds your PC's downloads by itself, Windows
  Update on a Surface, or else a web search for your model's BIOS.
- *Does Windows still get updates?* Once Microsoft has ended them for your version of Windows 10 or 11 Home or
  Pro, its name turns red, the tab says since when, and **Open Windows Update** leads to the newer version. The
  app also tells you once when it starts, and never again for that version. A Windows 10 PC with the extended
  security updates counts as supported until they end in October 2027. If it got the last one more than about three
  months ago, the app says so, and again if they come back and stop another time: Microsoft can stop them once nobody
  signs in with the Microsoft account used to enroll. The day is when Windows installed its newest monthly update, read
  from `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Component Based Servicing\Packages`.
- A PC built from parts goes by its mainboard, also where whoever built it entered their company or
  anything else as the maker and model.
- *Is everything connected as it should be?* The tab only says something if it isn't: memory on one channel, a
  graphics card with four lanes or fewer in a desktop, Resizable BAR off although the card has it, or a network
  cable that only manages 100 Mbit/s although the adapter can do more. [What each costs](docs/pc-info.md), and
  when the app stays silent.
- **Show connected devices** lists displays, keyboards and mice, audio, cameras, controllers, drives,
  phones and printers, says whether each is connected by USB or Bluetooth and points out a missing driver.

### When Windows misbehaves

These tools are at the end of **Settings**. They ask for administrator rights.

- **Clear DNS cache** forgets the website addresses Windows remembered, for when a site won't load or opens
  the wrong page. It is harmless: the next visit to a site looks its address up again.
- **Check system files** runs System File Checker (`sfc /scannow`). **Repair Windows** first repairs
  Windows' own copy of its files with DISM, then checks the system files. Both run in a window that closes with
  any key once they are done.
- **Reset a USB drive** erases a USB stick or memory card and sets it up as one empty drive, for when it
  shows the wrong size, won't format or still holds an old Windows installer. Since erasing can't be undone,
  only USB drives and memory cards are offered, you see what is on the drive first, and you type `ERASE` to
  confirm.

### Updates

When it starts, Update Check looks for a new version here, about once a day, and installs it by itself. While its
window stays open, it looks once a week, and again later when it got no answer. The next start uses the new version, and
**Settings** offers to restart right away. Before it installs one, it checks the download against the SHA-256
fingerprint GitHub publishes for it, and doesn't install a download that doesn't match. **Settings** shows the version
you have, and **Check now** looks right away.

### Keyboard

Tab moves between controls, Space or Enter presses one, Page Up, Page Down, Home and End scroll, Escape goes
back, and Ctrl+Z undoes removing a step. Ctrl+Plus and Ctrl+Minus make everything larger or smaller, also the next
time you open the window, as far as its size has room for the text. It opens larger by itself if you chose a larger
**Text size** in Windows' Settings, under Accessibility.

## Privacy

- No account, no ads, no telemetry.
- The app itself contacts only GitHub, about once a day to look for its own updates, NVIDIA's driver search if your
  PC has NVIDIA graphics, and Microsoft's download server when you have it install the network driver. winget, Windows
  Update and Microsoft Store reach their own servers as usual.
- Your checklist and the logs stay on your PC, in the folder `UpdateCheck` in your Downloads folder.

## Uninstall

Turn off the **Automatic reminder** switch at the bottom of the window, which removes Update Check from
Windows startup. Then delete `UpdateCheck.exe` and the folder `UpdateCheck` in your Downloads folder.

If Game Bar isn't on your PC, the app keeps Windows from asking for an app to open its links with, and that stays
without it. It does no harm. To undo it as well, delete the keys `ms-gamebar`, `ms-gamebarservices` and
`ms-gamingoverlay` under `HKEY_CURRENT_USER\Software\Classes`.

## For IT

- **Policy.** Set the DWORD `DisableSelfUpdate` to `1` under `HKLM\SOFTWARE\Policies\UpdateCheck`, by Group
  Policy Preferences, an Intune script or any other way of setting a registry value, to roll out new
  versions yourself. The app then never contacts GitHub, and Settings says that your organization keeps it
  up to date.
- **Rights.** The app runs without administrator rights. Check system files, Repair Windows, Clean up Windows,
  Clear DNS cache, Reset a USB drive, Set back, the parts for the whole PC, the apps for new accounts, Copilot, removing
  firewall rules, hiding the shortcut arrows, turning off fast startup or Delivery Optimization, installing the network
  driver and Patch for Razer Synapse ask through UAC, as does OneDrive's own uninstaller.
  The reminder is a per-user sign-in entry (`HKCU\...\Run`) and a per-user Task Scheduler task,
  `UpdateCheck (<user name>)`, both running `UpdateCheck.exe --check`, so several users on one PC each have their
  own. The task also runs on battery and catches up after sleep. Both are re-registered if the .exe moves. Windows
  starts the programs of the sign-in entries one after another and waits for each to be ready; the app says so right
  away, so the others don't wait for its window or a download. Apps are only ever removed for the signed-in user;
  what new accounts get goes for the whole PC. On PCs with an AMD processor that needs Game Bar to run games on the
  right cores (7900X3D, 7950X3D, 9900X3D, 9950X3D, 9965X3D and the laptops' 7945HX3D and 9955HX3D), the app doesn't
  offer to remove it. Once Game Bar is gone, the links `ms-gamebar`, `ms-gamebarservices` and `ms-gamingoverlay` under
  `HKCU\Software\Classes` open `systray.exe`, which ends at once, so that games don't ask for an app to open them with.
  The next look of the Apps tab after Game Bar is installed again takes that back. **Windows ads** sets
  `SilentInstalledAppsEnabled`, `OemPreInstalledAppsEnabled` and `PreInstalledAppsEnabled` in
  `HKCU\Software\Microsoft\Windows\CurrentVersion\ContentDeliveryManager` to `0`, and most of the values Win11Debloat's
  `Disable_Windows_Suggestions.reg` and `Disable_Lockscreen_Tips.reg` set under `HKCU` (listed in `src/apps.rs`) as
  well, plus `PersonalizedOffersEnabled` and, where that switch is on, `TailoredExperiencesWithDiagnosticDataEnabled` in
  `HKCU\...\CurrentVersion\Privacy`, `Enabled` in `HKCU\...\CurrentVersion\AdvertisingInfo`, `IsMSACloudSearchEnabled`
  and `IsAADCloudSearchEnabled` in `HKCU\...\CurrentVersion\SearchSettings` to `0` and `HttpAcceptLanguageOptOut` in
  `HKCU\Control Panel\International\User Profile` to `1`, the values Settings writes. Setting them to `1` and deleting
  `HttpAcceptLanguageOptOut` undoes it. It also turns off the scheduled tasks behind the tips, which Settings leaves
  on: `SoftLandingCreativeManagementTask` and those a tip gets, in the folder `\SoftLanding\<your account's SID>` of
  Task Scheduler. **Startup apps** writes what Task Manager does: for a sign-in entry in
  `HKCU\...\CurrentVersion\Run`, the binary value of the same name in
  `HKCU\...\CurrentVersion\Explorer\StartupApproved\Run` (`03 00 00 00` and the time, `02` and zeros to turn it on);
  for a Store app's startup task, `State` under
  `HKCU\Software\Classes\Local Settings\...\AppModel\SystemAppData\<package family>\<task>` (`1` off, `2` on). The
  entries it turned off are listed in `startup-apps.txt` beside the checklist. **Resume** sets `IsResumeAllowed` in
  `HKCU\Software\Microsoft\Windows\CurrentVersion\CrossDeviceResume\Configuration` to `0` (`1` to turn it on), the
  value Settings writes. Neither that nor the policy `Connectivity/DisableCrossDeviceResume` keeps Windows from
  starting `CrossDeviceResume.exe` at sign-in, and nothing can stand in for the program: its package
  (`MicrosoftWindows.Client.CBS`) uses Trusted Launch, so Windows only runs the programs its signed catalog lists and
  refuses any other with "The parameter is incorrect". So while the value is `0`, the app ends the process at every
  start. The parts **for the whole PC** are read without administrator rights, from `Start` under
  `HKLM\SYSTEM\CurrentControlSet\Services\<service>`, from the Task Scheduler and from the files a feature brings
  along; the apps kept for new accounts from
  `HKLM\SOFTWARE\Microsoft\Windows\CurrentVersion\Appx\AppxAllUserStore\Applications`. Changing them runs one
  PowerShell script as administrator that calls Windows' own programs: `sc.exe config` and `stop` (Telemetry, the
  compatibility assistant, the health service `whesvc`, the ME provider, location and offline maps to Disabled, the AI
  components to Manual),
  `schtasks.exe /Change /DISABLE` (the telemetry tasks `Customer Experience Improvement Program\Consolidator` and
  `UsbCeip`, `Feedback\Siuf\DmClient` and `DmClientOnScenarioDownload`, `WwanSvc\OobeDiscovery`, and
  `Maps\MapsToastTask` and `MapsUpdateTask`) and `Dism.exe` with `/Disable-Feature`, `/Remove-Capability` or
  `/Remove-ProvisionedAppxPackage` for the features, the old extras and the apps for new accounts. Undo sets each
  service back to how it was, starts it if it starts with Windows, and turns the tasks on again. **Clean up** under
  Free up space leaves `%TEMP%` alone unless it is a folder named `Temp` or `Tmp`, or one inside it, and also deletes
  the folders that become empty. OneDrive goes with the `OneDriveSetup.exe` it registered as `UninstallString` under
  `HKCU\...\CurrentVersion\Uninstall\OneDriveSetup.exe`, if that is its own below `%LOCALAPPDATA%\Microsoft\OneDrive`,
  always with `/uninstall` alone. After that the app deletes `%LOCALAPPDATA%\Microsoft\OneDrive` (files File Explorer
  still has loaded move to `%LOCALAPPDATA%\Temp`), and the OneDrive folder with the `OneDrive` variable of your account
  if nothing but its `desktop.ini` is in it. Copilot goes with the `UninstallString` of `Microsoft Copilot` under
  `HKLM\...\CurrentVersion\Uninstall`, which the script for the whole PC runs last, if that is a setup program below
  `Microsoft\Copilot` in Program Files and is told to uninstall.
  On **Set up**, dark mode sets `AppsUseLightTheme` and `SystemUsesLightTheme` in
  `HKCU\...\CurrentVersion\Themes\Personalize` to `0`. The taskbar is `SearchboxTaskbarMode` in
  `HKCU\...\CurrentVersion\Search` at `3`, and in `HKCU\...\CurrentVersion\Explorer\Advanced` `ShowTaskViewButton`,
  `TaskbarGlomLevel` and `MMTaskbarGlomLevel` at `0`, and `TaskbarAl`, `MMTaskbarEnabled`, `TaskbarBadges` and
  `TaskbarFlashing` at `1`. File extensions set `HideFileExt` there to `0`, and hidden files `Hidden` to `1`. The Start
  menu sets `Start_TrackDocs` and `Start_RecoPersonalizedSites` there to `0`, and in `HKCU\...\CurrentVersion\Start`
  `ShowRecentList` and `ShowFrequentList` to `0` and `AllAppsViewMode` to `2`. Each is followed by the
  `WM_SETTINGCHANGE` Settings sends. The clipboard history is `EnableClipboardHistory` in
  `HKCU\Software\Microsoft\Clipboard` at `1`, which Windows notices without one. None is a policy, so Settings can
  still change them. News and interests on
  Windows 10 is only read, from `ShellFeedsTaskbarViewMode` and `UnpinReason` in `HKCU\...\CurrentVersion\Feeds` and
  the policy `EnableFeeds` in `HKLM\SOFTWARE\Policies\Microsoft\Windows\Windows Feeds`. The shortcuts for
  Sticky Keys, Filter Keys and Toggle Keys are the bit `4` of `Flags` in `StickyKeys`, `Keyboard Response` and
  `ToggleKeys` under `HKCU\Control Panel\Accessibility`; the other bits stay, and `SystemParametersInfoW` has Windows
  go by it at once, as [Microsoft's guide for games](https://learn.microsoft.com/en-us/windows/win32/dxtecharts/disabling-shortcut-keys-in-games) does.
  The delay for startup apps is off with `StartupDelayInMSec` and `WaitforIdleState` at `0` in
  `HKCU\...\CurrentVersion\Explorer\Serialize`, a key only Explorer reads. What it gains is in
  [docs/debloat.md](docs/debloat.md#looked-at-why-start-up-programs-come-late).
  Power is set with Windows' own functions, as `powercfg` does: `PowerWriteACValueIndex` for the two times in the plan
  High performance and `PowerSetActiveScheme` for the plan. Undo puts back all three.
  The network driver is offered for the PCI device `VEN_10EC&DEV_3000` in the revisions `03`, `06` and `0E` while its
  driver came with Windows and is older than `10.75.324.2025`. The app checks the SHA-256 of the downloaded `.cab`, a
  PowerShell script checks it again as administrator, unpacks it with `expand.exe` into a new folder under Program
  Files, hands it to `pnputil.exe /add-driver /install` and deletes the folder. Windows itself checks Microsoft's
  signature on the driver. Undo is `pnputil.exe /delete-driver /uninstall`, and only while the card still uses that
  version.
  Fast startup is off with `HiberbootEnabled` at `0` in
  `HKLM\SYSTEM\CurrentControlSet\Control\Session Manager\Power`, set as administrator. It is only offered where Windows
  has a file for hibernation and no policy of the same name is set.
  Night light's schedule and color are inside `Data` in
  `HKCU\...\CloudStore\Store\DefaultAccount\Current\default$windows.data.bluelightreduction.settings`; the hours in
  it stay, and a value of an unknown form is left alone. Delivery Optimization is read through WMI and
  turned off as administrator with the two values Settings writes itself, `DownloadMode` and `DownloadModeProvider`
  in `HKEY_USERS\S-1-5-20\...\DeliveryOptimization\Settings`. PowerShell's `Set-DODownloadMode` would lock the switch
  in Settings as "managed by your organization".
  The Microsoft Store's settings are `VideoAutoplay` and, in `PersistentSettings`, `PersonalizationEnabled` in its
  app data, set through Windows' `ApplicationDataManager` and read back afterwards.
  A monitor's rates come from `QueryDisplayConfig` and `EnumDisplaySettingsExW`. `ChangeDisplaySettingsExW` tests
  the new one, sets it for now, and stores it only once you keep it. If the size of the picture sent to the
  monitor changes with it, it goes back.
  The sound devices are set through `IPolicyConfig`, which Windows' own sound settings use but Microsoft
  doesn't document, for the roles `eConsole`, `eMultimedia` and `eCommunications`.
  The folders with your files are set through `SHSetKnownFolderPath`, to `<drive>:\<name of your account's folder>\...`,
  and only between there and your account's own folder. The files are copied with `CopyFileExW` and get the
  permissions of the new place. Only built-in drives with NTFS or ReFS are offered, and 5 GB have to stay free. Files
  only in the cloud, and links you made to other folders, stop the move before it begins.
  The shortcut arrows get `29` in `HKLM\...\CurrentVersion\Explorer\Shell Icons` set to
  `%SystemRoot%\System32\shell32.dll,-50`, an empty icon, by `reg.exe` as administrator, followed by
  `SHChangeNotify(SHCNE_ASSOCCHANGED)`. Undo deletes the value again, and at the next sign-in they are all back.
  **Install selected** runs `winget install --id <package> --exact --source winget
  --accept-package-agreements --accept-source-agreements` for each app in a console, as the signed-in user, after
  registering `Microsoft.DesktopAppInstaller_8wekyb3d8bbwe` for the account if there is no winget yet; installers that
  need administrator rights ask through UAC. If registering doesn't bring winget, and the user chooses **Get App
  Installer**, Windows' `AppInstallManager` updates that package, or installs `9NBLGGH4NNS1` from Microsoft Store if
  there is none to update. The Store's own background service does it, for the signed-in user and without administrator
  rights; Microsoft reserves the class for its own apps, so Windows may refuse. Whether the tab shows is kept as
  `setup_tab` under `settings` in the checklist file, and what was ticked off by hand as `setup_done`.
- **Network.** Requests go through WinHTTP with the PC's proxy settings and Windows' certificate store.
- **Updates.** Each release is built from this repository's code by GitHub Actions. The app installs a new
  version only after checking it against the SHA-256 digest GitHub publishes for the download.
- **Files.** `UpdateCheck` in the user's Downloads folder (the known folder, wherever it was moved; one
  that is already in the account's own folder stays in use; if its drive can't be reached, the app says so and
  doesn't open) holds
  `state.json` (the checklist), `changes.json` (what the app changed, with the exact values from before, for
  the Changes page), `window.json` (where the window was last, how big and how much enlarged),
  `update-check.log` (warnings and errors),
  `removed-apps.log` (what the Apps tab removed), `startup-apps.txt` (the startup apps it turned off),
  `last-checked.txt` (when the app last asked GitHub for a new version) and `last-update.txt` (the version installed
  last, so that none is installed twice). The logs are kept to about 1 MB and 256 KB, with the previous log beside each
  as `.log.1`. A checklist or list of changes that is damaged is kept beside the new one as `.bak`, or as `.bak2` and
  so on if there is one already, and the app says so.
- **Free up space.** Deletes for good, after a question, and only in these folders: what nothing has created, changed
  or, where Windows keeps track of that, opened in the account's temp folder for a day, what hasn't changed for a week
  in `%LOCALAPPDATA%\CrashDumps`, `%APPDATA%\Code\Crashpad\reports` and `%APPDATA%\Code\CachedExtensionVSIXs`, and,
  while Spotify is closed, its `Data` folder in `%LOCALAPPDATA%\Spotify` or in the Store app's `LocalCache\Spotify`. It
  doesn't follow links out of these folders, and leaves files alone that a program has open. The shader caches of games
  and graphics drivers are never deleted, as games then take longer to start. The developer build also lists folders of
  500 MB and more that only you can judge, such as Downloads, CurseForge or AI models, with their size and an **Open**
  button. It never deletes anything in those. **Clean up Windows** runs `Dism.exe /Online /Cleanup-Image
  /StartComponentCleanup` as administrator, without `/ResetBase`, and then deletes the files right in `C:\Windows\Temp`
  and `C:\Windows\SystemTemp` that were made and last changed more than a week ago. It leaves the folders in there
  alone, as any account may put a link there.
- **Privacy page.** For the signed-in user, with the values Windows' Settings writes and search goes by, never a
  policy, and only after a preview of what happens, what it brings and what is lost: `RestrictImplicitTextCollection`,
  `RestrictImplicitInkCollection` and `TrainedDataStore\HarvestContacts` in
  `HKCU\Software\Microsoft\InputPersonalization` with `AcceptedPrivacyPolicy` in
  `HKCU\Software\Microsoft\Personalization\Settings` (typing and inking), `Start_TrackProgs` in
  `...\Explorer\Advanced` (app launches), `NumberOfSIUFInPeriod` and `PeriodInNanoSeconds` in
  `HKCU\Software\Microsoft\Siuf\Rules` (feedback requests), `IsDynamicSearchBoxEnabled` in
  `...\CurrentVersion\SearchSettings` and, on Windows 10, `ShowDynamicContent` in `...\CurrentVersion\Feeds\DSB`
  (search highlights, which Windows doesn't have in Europe), `BingSearchEnabled` in `...\CurrentVersion\Search` and, in
  `SearchSettings`, `IsGlobalWebSearchProviderToggleEnabled` where Windows has a switch of its own for it (the European
  Economic Area, Switzerland and France's overseas regions; Windows 10 got it with an update) and
  `IsWebSuggestionsEnabled` on Windows 11 elsewhere (web results in search; see below) and `HasAccepted` in
  `HKCU\Software\Microsoft\Speech_OneCore\Settings\OnlineSpeechPrivacy` (online speech recognition; without one there,
  Windows goes by the same value under `HKLM`, which the app only reads). Where a policy below
  `HKLM\SOFTWARE\Policies\Microsoft` keeps one of them off or on, whatever the user chooses, the page says so instead of
  showing a switch. The app only reads those: `AllowInputPersonalization`, `RestrictImplicitTextCollection` and
  `RestrictImplicitInkCollection` in `InputPersonalization`, `EnableDynamicContentInWSB` and, on Enterprise and
  Education, `ConnectedSearchUseWeb` in `Windows\Windows Search`, `DisableSearchBoxSuggestions` in `Windows\Explorer`
  (web results as well), and `DoNotShowFeedbackNotifications` in `Windows\DataCollection`. The two for typing and inking
  and `DisableSearchBoxSuggestions` can also be set for the user, below `HKCU\SOFTWARE\Policies\Microsoft`. Where
  Windows has its own switch for web results, turning them off does what that switch does and leaves
  `BingSearchEnabled` alone: with a 0 there, the switch in Settings could no longer bring them back. In any other region,
  `BingSearchEnabled` is what takes them away on every PC. It is no policy, but with it Settings on Windows 11 says there
  under **Privacy & security > Search** that some settings are managed by your organization and keeps Search highlights
  off, until web results are back on. The app says so before, and **Turn off recommended** leaves web results alone on
  Windows 11 there. Outside Europe an old consent to Cortana (`CortanaConsent` beside it at 1) keeps them on all the
  same, so turning web results off there sets that to 0 as well.
- **Firewall.** Reads the rules in
  `HKLM\SYSTEM\CurrentControlSet\Services\SharedAccess\Parameters\FirewallPolicy\FirewallRules` and lists those
  that let a program through whose file is gone. It leaves out what is on a drive that isn't there or isn't a
  fixed one, everything in the Windows folder, Store apps, blocking rules, and any rule with a part it doesn't
  know. Removing goes by the rule's ID, never its name, asks once through UAC and checks again that the file is
  missing and the rule is unchanged. The whole rule is written down first, and undo makes it again under a new ID.
- **Undo.** Before the app changes a setting, service, scheduled task, firewall rule or driver, it writes down what is
  there. Settings > Changes lists it with an Undo button that puts exactly that back, and leaves alone what was changed
  again since. What it can't read just then, such as the rate of a monitor that isn't connected, stays on the list to
  be undone later. What the app can't bring back, such as a removed app and its data or the settings of Firefox,
  NVIDIA App and Steam, is marked there. What a console does, such as an upgrade or an installation, and erasing a
  USB drive aren't on the list.

## Build it yourself

See [DEVELOPMENT.md](DEVELOPMENT.md). Update Check is licensed under the [MIT License](LICENSE).
