# Mount an NTFS data volume at boot

This optional Ubuntu setup mounts one NTFS volume at `/mnt/Data` before login.
The system service checks the volume, uses `ntfsfix --clear-dirty` if it finds a
dirty flag or an MFT mirror mismatch, and asks UDisks2 to mount it after the
check passes. Nekoland's graphical session shows a notification with the
mount result.

The setup uses systemd, UDisks2, NTFS-3G and `notify-send`.

1. Make a local copy of these files. Replace `@NTFS_UUID@` with the filesystem
   UUID of the intended volume from `sudo blkid`. Replace `@UID@` and `@GID@`
   with the IDs from `id -u` and `id -g` for the account that will use the files.
2. Create `/mnt/Data` and add the rendered `fstab.example` entry to
   `/etc/fstab`. Keep `noauto` so mounting runs through the boot service
   after the NTFS check.
3. Install `data-ntfs-check` and `data-ntfs-notify` in `/usr/local/libexec/`
   with mode `0755`. Install `data-ntfs-check.service` and
   `data-udisks-mount.service` in `/etc/systemd/system/`. Put
   `data-ntfs-notify.service` in `~/.config/systemd/user/`.
4. Enable both services for the next boot and graphical login.

   ```sh
   sudo systemctl daemon-reload
   sudo systemctl enable data-udisks-mount.service
   systemctl --user daemon-reload
   systemctl --user enable data-ntfs-notify.service
   ```
