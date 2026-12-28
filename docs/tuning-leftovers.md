# What old tuning guides leave behind

Guides for faster games have been passed around since Windows 7. Some of what they change costs speed today, and most
of the rest does nothing. The Apps tab looks for it and offers to put back what Windows ships with. It shows only where
something was found, changes nothing by itself, and Settings > Changes puts the old values back. The code is in
`src/tweaks.rs`.

Only settings are here whose own value is certain and that Windows still reads: the name of each was found in the part of
Windows 11 that uses it. On Windows Server the app doesn't look: a new one has some of these values set, such as 1 for
`GlobalTimerResolutionRequests`.

| Setting | Goes back to | Why |
|---|---|---|
| Boot option `useplatformclock` | not set | Forces the slow HPET clock. [AnandTech][hpet] measured 238 instead of 289 frames per second with it in one game, on an i7-8700K. A Ryzen 7 1800X lost almost nothing. Microsoft calls the option [one for debugging][bcdedit] |
| Boot options `disabledynamictick`, `useplatformtick` | not set | Also [for debugging][bcdedit]. The processor is woken by every tick, even with nothing to do |
| `autotuninglevel` of TCP | `normal` | With `disabled` a connection has [64 KB under way at most][autotuning]. With a server 10 ms away that is about 50 Mbit/s. `highlyrestricted` allows 256 KB and `restricted` 1 MB. `experimental` stays, as it allows even more than `normal` |
| `PagingFiles`, if empty | Windows chooses | Without a page file [programs fail once the memory is promised away][pagefile]. A size of one's own stays |
| `NetworkThrottlingIndex` | 10 | Limits the network while sound or video plays, [so that they don't stutter][throttle] |
| `SystemResponsiveness` | 20 | The share of the processor kept for everything else. Below 10, and guides often say 0, [Windows takes 20 anyway][mmcss], so that stays |
| `Tasks\Games`: `Priority`, `Scheduling Category` | 2, `Medium` | Only count for programs that [register as a game][mmcss] with this service |
| `TcpAckFrequency`, `TcpDelAckTicks` | not set | Made for [programs that send small pieces over TCP][ack]. Many online games use UDP for what happens in the game, among them [VALORANT][valorant]. A `TcpAckFrequency` of 2 is [what Windows does by itself][frequency] and stays, as does 0, which counts as 2 |
| `GlobalTimerResolutionRequests` | not set | Brings back the [timer of before Windows 10 2004][timer], where one program made it fast for all. It costs power. 0 is off and stays |
| `Win32PrioritySeparation` | 2 | 24 and 38 stay as well: Windows' own window writes them |
| `DisablePagingExecutive` | 0 | Keeps the core and the drivers in memory, even what isn't used |
| `SvcHostSplitThresholdInKB` | 3670016 | Above 3.5 GB of memory services [run by themselves][svchost]. Guides raise it to have fewer processes, and 0 packs them all together too. Any other number below the PC's memory stays, as services still run by themselves then |
| `MouseDataQueueSize`, `KeyboardDataQueueSize` | 100 | The [number of inputs Windows can hold][queue], and 100 is what its own setup files write. A smaller number doesn't make them faster, it loses some. A larger one stays |

Frames were only measured for the first. For the rest there are no numbers, only what the setting does.

## Left out

- `GPU Priority`, `SFIO Priority`, `TCPNoDelay`, `IRQ8Priority`, `LargeSystemCache`, `DistributeTimers`: nothing in
  Windows 11 was found that reads them, so putting them back changes nothing. Microsoft says of the first that it
  [isn't used yet][mmcss].
- Multiplane overlays, hardware-accelerated GPU scheduling, fullscreen optimizations and power throttling: some people
  turn them off for a reason, such as flicker.
- Memory integrity and the protections against flaws of processors: a matter of security, not of tidying up.
- `tscsyncpolicy`, the HPET in Device Manager and other values of TCP: their own value isn't certain.

## Not tested

The boot options were read and tried in a sandbox, but never set and put back on a real PC. They can only be read as
Windows was started, so a change shows after the next start.

[hpet]: https://web.archive.org/web/20201111203946/https://www.anandtech.com/show/12678/a-timely-discovery-examining-amd-2nd-gen-ryzen-results/5
[bcdedit]: https://learn.microsoft.com/en-us/windows-hardware/drivers/devtest/bcdedit--set
[autotuning]: https://learn.microsoft.com/en-us/windows-server/networking/technologies/network-subsystem/net-sub-performance-tuning-nics
[pagefile]: https://learn.microsoft.com/en-us/troubleshoot/windows-client/performance/introduction-to-the-page-file
[throttle]: https://learn.microsoft.com/en-us/archive/blogs/markrussinovich/vista-multimedia-playback-and-network-throughput
[mmcss]: https://learn.microsoft.com/en-us/windows/win32/procthread/multimedia-class-scheduler-service
[ack]: https://learn.microsoft.com/en-us/troubleshoot/windows-server/networking/slow-performance-copy-data-tcp-server-sockets-api
[frequency]: https://learn.microsoft.com/en-us/troubleshoot/windows-server/networking/registry-entry-control-tcp-acknowledgment-behavior
[valorant]: https://support.riotgames.com/en-us/valorant/support-tools/how-to-set-up-port-forwarding
[timer]: https://randomascii.wordpress.com/2020/10/04/windows-timer-resolution-the-great-rule-change/
[svchost]: https://learn.microsoft.com/en-us/windows/application-management/svchost-service-refactoring
[queue]: https://learn.microsoft.com/en-us/previous-versions/windows/hardware/hid/keyboard-and-mouse-class-drivers
