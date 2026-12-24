# Rescue stick

Writes the image of a whole disk back to a computer that no longer starts: from a USB stick or a
DVD, without the installed system. The computer needs a network cable to a network from which it
reaches your Hangar Backup server.

## Make the stick

You need a USB stick of 1 GB or more. **Everything on it is lost.** Any computer will do.

1. Download `hangar-backup-rescue-amd64.iso` and `SHA256SUMS` from the
   [release](https://github.com/feoren/hangar-backup/releases) of your server's version.
2. Compare the checksum of the image with its line in `SHA256SUMS`:

   ```powershell
   # Windows, PowerShell
   Get-FileHash hangar-backup-rescue-amd64.iso
   Select-String hangar-backup-rescue-amd64.iso SHA256SUMS
   ```

   ```sh
   # Linux
   sha256sum -c --ignore-missing SHA256SUMS
   # macOS
   shasum -a 256 -c --ignore-missing SHA256SUMS
   ```

   This finds a broken download, but not a release that somebody exchanged: whoever can replace the
   image can replace the checksum beside it. Against that, check with the
   [GitHub CLI](https://cli.github.com) that the image was built from the source code of Hangar
   Backup:

   ```sh
   gh attestation verify hangar-backup-rescue-amd64.iso -R feoren/hangar-backup
   ```

   When the release text says that `SHA256SUMS` is signed, `gpg --verify SHA256SUMS.asc SHA256SUMS`
   checks that too, with the release's key, whose fingerprint the project publishes on its website.
3. Write it to the stick **as an image**, not by copying the file:
   - **[balenaEtcher](https://etcher.balena.io)** (Windows, macOS, Linux): choose the file, choose
     the stick, *Flash*.
   - **[Rufus](https://rufus.ie)** (Windows): choose the stick and the file, *Start*, and in the
     question that follows *Write in DD Image mode*.
   - **Linux**, in a terminal. Find the stick with `lsblk -o NAME,SIZE,MODEL,TRAN`; it is the whole
     disk, such as `/dev/sdX`, not a partition such as `/dev/sdX1`. The wrong name destroys another
     disk:

     ```sh
     sudo dd if=hangar-backup-rescue-amd64.iso of=/dev/sdX bs=4M conv=fsync status=progress
     ```
   - **DVD:** burn the file as an image (Windows: right click, *Burn disc image*).

Windows may then offer to format the stick, because it cannot read all of it. Do not. To use the
stick for something else later, format it again.

Make the stick before you need it, and start it once on the computer it is for: only that shows
that the computer starts from it and finds its disk and its network card.

**Keep the finished stick where nobody else gets at it**, or write it afresh from a checked image
before you use it. Somebody who had it in their hands could have changed it, and the program on it
is given your access to the backups.

## Start from it

1. Connect the network cable and the stick, then switch the computer on.
2. Open the boot menu, on most computers with F12, F11, F10, F9, F8 or Esc right after switching on,
   and choose the stick. On Windows that still starts: hold Shift while you click *Restart*, then
   *Use a device*.
3. After 5 seconds the stick loads itself into memory, from a slow stick or a DVD for minutes, and
   starts the program that asks for everything else.

Once the program is on the screen you may pull the stick out: everything runs from memory. The stick
never offers itself as the disk to write to, nor a disk that it cannot read.

### Secure Boot

Leave it switched on. The stick starts with the boot loader and the kernel of Debian, signed for
Microsoft's keys, which nearly every computer trusts. If it says that the stick is not allowed
(*Security violation*, *Access denied*, *Invalid signature*):

- Some newer computers trust only Windows at first.
  Look in the settings of the computer for *Allow Microsoft 3rd Party UEFI CA* or, on a Surface,
  *Microsoft & 3rd party CA*, and switch it on. Secure Boot stays on.
- If BitLocker protects a disk you want to keep, have its recovery key at hand before you change
  anything there: Windows may ask for it at the next start.

Secure Boot covers the boot loader, the kernel and its drivers. The rest of the stick it does not
check, on this stick as on every other Linux. So check the image before you write it, and keep the
stick safe afterwards.

## Write the disk back

Before you start, make a code in the web interface at the computer you want back. It works once, for
one hour. Then follow the screen; you move with the arrow keys, take with Enter and go back with Esc.

1. **Language and keyboard.**
2. **Network.** The stick asks for an address by itself. Without DHCP you type in a fixed address,
   gateway and name server.
3. **Server.** Type the address you open in the browser. `https://` and the port may be left out;
   the stick tries port 8480 and 443. It never connects without encryption.
4. **Code.** Dashes and capitals do not matter, and O and 0 or I, L and 1 are taken for each other.
   The code names the certificate of your server: with another certificate the stick stops and the
   code is not sent. Behind a reverse proxy with a public certificate the certificate authorities
   decide, as in a browser, and then the clock of the stick has to be right.
5. **Backup.** The images of this computer, newest first, with date (UTC) and size.
6. **Disk.** Model, size, serial number and what is on it. Nothing is chosen for you. A disk that
   cannot be written says why: too small, in use, write protected, not readable, no serial number.
   The stick itself is not listed.
7. **Confirm** by typing the last characters of the serial number, as many as the screen shows. When
   they do not tell the disks apart, or there is no serial number, the name of the device (such as
   `sda`) belongs to it. Everything on that disk is lost.
8. **Writing and checking**, with progress and time left. The partition table is written last, so a
   disk that is not finished does not start. If the server or the network goes away, the stick waits
   and goes on. Esc asks before it cancels.
9. **Done.** Pull the stick out, restart, and switch BitLocker on again if the disk had it.

The access opened by the code lasts 24 hours, as long as it reads an image a day longer from each
read, but 7 days at most; it only reads the images of this one computer. After a disk was written the
stick gives it up, and leaving the list of backups or starting over gives it up after asking. It is
kept in the memory of the computer, so if the program ends and starts again, it offers to go on where
it was; after switching the computer off you need a new code. When the access ends meanwhile, the
stick asks for a new code and goes on. A larger disk than the original is fine: the second partition
table moves to its end, and the partitions keep their size. A disk whose sector size is not that of
the backed-up one is refused.

## What it can do

- 64-bit computers with Intel or AMD processors, with UEFI (with or without Secure Boot) or BIOS, and
  at least 1 GB of memory.
- Disks on SATA, NVMe, USB and SAS, memory cards and eMMC, also behind Intel VMD, and the common RAID
  controllers that show their disks as one (such as Broadcom MegaRAID, HPE Smart Array, Dell PERC).
- Wired network cards, also on USB, with an address by DHCP or typed in.
- The languages of Hangar Backup except Japanese and Chinese, which the console has no letters for;
  there it speaks English. More than 30 keyboards.

**Nothing is written by itself.** The stick does not mount, repair or put together any disk, uses no
swap space on them and does not set the clock of the computer. It has no login, no SSH and no open
port.

## What it cannot do

- **Wi-Fi.** Use a cable or a network adapter on USB. Nor networks that ask for a login (802.1X) or
  a proxy.
- **RAID that is made by the system** or by Intel Rapid Storage, Linux RAID, LVM and Storage Spaces:
  it shows the single disks, not the array. Do not write an image of an array to one of them.
- Disks of a storage network (iSCSI, Fibre Channel). They are left out, since other computers may be
  using them.
- Computers with ARM processors, Macs with Apple chips and 32-bit UEFI.
- Being one of several systems on a stick made with a tool such as Ventoy: this is not tested, and
  the stick would then not know itself. Give it a stick of its own.

## When something does not work

| What you see | What to do |
| --- | --- |
| The computer ignores the stick | Try another USB port, switch off *Fast Boot* in the settings of the computer, write the stick again as an image. |
| *The system on the stick is damaged* | Write it again; if that does not help, use another stick. |
| The screen stays black after the menu | Start the stick again and choose *with messages* in the menu. |
| No network | Is the cable in, and does the socket work? Without DHCP, type the address in. A few old cards need firmware that Debian does not have; `SOURCES.txt` on the stick lists them. A network adapter on USB helps. |
| The certificate of the server is not valid yet, or no longer | The clock is wrong, because no time server answers or it answers wrongly. Set the clock in the settings of the computer. |
| A disk is missing | A disk that does not answer or cannot be read is never offered: check its cable. Otherwise, in the settings of the computer, change *RAID* or *RST* to *AHCI* for the time of the restore, and back afterwards. |

## What is on it

Hangar Backup and unchanged packages of [Debian](https://www.debian.org) 13. `SOURCES.txt` on the
stick, also attached to the release as `hangar-backup-rescue-amd64.sources.txt`, lists every package
with its version and source; `licenses/` holds their licenses. Their source code is attached to the
same release as `hangar-backup-rescue-amd64.sources.tar`, and Debian keeps it on
[snapshot.debian.org](https://snapshot.debian.org). You do not need it to use the stick. How the
stick is built and tested: [tools/rescue-stick](../tools/rescue-stick/README.md).
