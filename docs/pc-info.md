# PC info: how the parts are connected

Four things that cost speed without anything looking broken. The app only reads them, without administrator rights,
and says nothing where Windows doesn't say enough to be sure. The code is in `src/hookup.rs`.

| What it finds | What it costs | How it is read | Silent for |
|---|---|---|---|
| Memory on one channel: one module, or all of them in one channel's slots | Where the processor is the limit, games lose 11 % of their frames with a [Ryzen 5 9600X][ryzen] and 5 % with a [Ryzen 7 9850X3D][x3d], which has more cache. The 15 % of a [Core Ultra 7 265K][ultra] are partly due to slower memory in that test | The firmware's list of modules (SMBIOS type 17) | Soldered memory, virtual machines, boards with one slot, and slot names that don't give the channel |
| A graphics card with four lanes or fewer that can use eight or more | [About a tenth of the frames][lanes] at 1080p for an RTX 5090 with PCIe 4.0 x4, less at 4K | `DEVPKEY_PciDevice_CurrentLinkWidth` and `MaxLinkWidth` | Laptops, cards that only have four, processors that have [no more than four for the card][phoenix] (Ryzen 5 8500G, Ryzen 3 8300G), Intel's cards, and AMD's with a switch of their own |
| Resizable BAR off | [A few percent][bar] in many games, nothing in others | The size of the card's largest memory range: more than 256 MB means it is on | Laptops, cards before the RTX 30 and RX 6000 series, and PCs whose BIOS is from before 2021 |
| A network cable that only manages 100 Mbit/s | Downloads above 100 Mbit/s | The link's speed from [`GetIfTable2`][link] and the speeds the driver offers | Adapters that can't do more, or were set to a fixed speed |

Intel's cards and AMD's newer ones have a switch between the slot and the chip. The chip reports the lanes inside of the
card, 16 even in a slot with four, and [Windows keeps no lanes for the switch][switch]. The app leaves the line out there
rather than showing a number that says nothing about the slot.

Windows reads a card's lanes when it finds the card at startup. While it saves power, the card runs slower, but the
values stay the same: with the card idle at PCIe 1.0, Windows still reported PCIe 5.0 and all 16 lanes.

[phoenix]: https://www.techpowerup.com/review/amd-ryzen-5-8500g/
[ryzen]: https://www.computerbase.de/artikel/arbeitsspeicher/ram-ein-modul-ryzen-9000x.95960/
[ultra]: https://www.computerbase.de/artikel/arbeitsspeicher/ram-ein-modul-intel-core-ultra-200s-test.95998/
[x3d]: https://www.computerbase.de/artikel/arbeitsspeicher/ram-ein-modul-ryzen-9000x3d.95882/
[lanes]: https://www.techpowerup.com/review/nvidia-geforce-rtx-5090-pci-express-scaling/33.html
[bar]: https://www.techpowerup.com/review/nvidia-pci-express-resizable-bar-performance-test/27.html
[switch]: https://github.com/Niko1221/Strata/pull/7151
[link]: https://learn.microsoft.com/en-us/windows/win32/api/netioapi/ns-netioapi-mib_if_row2
