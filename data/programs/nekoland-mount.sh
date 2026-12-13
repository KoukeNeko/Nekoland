#!/bin/sh
# Mounts the disks built into the computer at /mnt/<label>, as root, for everyone, the way
# Windows gives each a letter at start:
#   nekoland-mount           every built-in partition not mounted yet, run at boot
#   nekoland-mount <device>  that one, for the Disks app's 掛載 and after it formats
# A partition /etc/fstab names is mounted where it says, and only when asked: at boot fstab's
# own entries are systemd's. Removable drives are left to udisks.
set -u
export LC_ALL=C

in_fstab() {
    findmnt --fstab --evaluate -rno SOURCE | xargs -r readlink -f | grep -qxF "$1"
}

# Prints the folder under /mnt for $1: its label, or its UUID as udisks names one without,
# and the kernel's name for it after either when another disk is there or fstab keeps it.
place() {
    name=$(blkid -p -s LABEL -o value "$1" | tr '/' '_')
    case $name in '' | .*) name=$(blkid -p -s UUID -o value "$1") ;; esac
    [ -n "$name" ] || name=${1##*/}
    point=/mnt/$name
    if mountpoint -q "$point" || findmnt --fstab -rn --target "$point" >/dev/null ||
        { [ -d "$point" ] && [ -n "$(ls -A "$point")" ]; }; then
        point=${point}_${1##*/}
    fi
    printf '%s\n' "$point"
}

mount_one() {
    dev=$1
    if findmnt -rn --source "$dev" >/dev/null; then
        return 0
    fi
    if in_fstab "$dev"; then
        mount "$dev"
        return
    fi
    fstype=$(blkid -p -s TYPE -o value "$dev")
    # Everyone may write, as on Windows. A Linux file system keeps its owners and modes, a new
    # one's root folder being 1777 as the Disks app makes it. NTFS keeps the owner of what Linux
    # writes to it, as ntfs3 does with no option to stop it, and what Windows wrote is
    # everyone's; exFAT and FAT have no owners, so each file is. Only folders are executable.
    shared=nosuid,nodev,fmask=0111,dmask=0000
    case $fstype in
        ext2 | ext3 | ext4 | btrfs | xfs) type=$fstype options=nosuid,nodev ;;
        ntfs) type=ntfs3 options=$shared ;;
        exfat) type=exfat options=$shared ;;
        vfat) type=vfat options=$shared,utf8 ;;
        *)
            # At boot, swap and the like are passed over; asked for, it says why not.
            [ "$boot" = 0 ] || return 0
            echo "nekoland-mount: $dev holds ${fstype:-no file system}, which is not mounted here" >&2
            return 1
            ;;
    esac
    point=$(place "$dev")
    mkdir -p "$point"
    if ! mount -t "$type" -o "$options" "$dev" "$point"; then
        rmdir "$point" 2>/dev/null
        return 1
    fi
}

boot=$((1 - $#))
if [ $# -eq 1 ]; then
    case $1 in
        /dev/*) [ -b "$1" ] || { echo "nekoland-mount: $1 is not a block device" >&2; exit 2; } ;;
        *) echo "usage: nekoland-mount [/dev/<partition>]" >&2; exit 2 ;;
    esac
    mount_one "$(readlink -f "$1")"
    exit
fi
[ $# -eq 0 ] || { echo "usage: nekoland-mount [/dev/<partition>]" >&2; exit 2; }

udevadm settle --timeout=10
failed=0
while read -r dev type removable hotplug; do
    [ "$type" = part ] && [ "$removable" = 0 ] && [ "$hotplug" = 0 ] || continue
    findmnt -rn --source "$dev" >/dev/null && continue
    in_fstab "$dev" && continue
    # What the system and Windows keep for themselves: the EFI and Windows' recovery partitions.
    case $(blkid -p -s PART_ENTRY_TYPE -o value "$dev") in
        c12a7328-f81f-11d2-ba4b-00a0c93ec93b | 0xef | de94bba4-06d1-4d40-a16a-bfd50179d6ac | 0x27) continue ;;
    esac
    # A disk Windows left hibernating, or one locked, stays unmounted; the log says why.
    mount_one "$dev" || failed=1
done <<EOF
$(lsblk -rnpo PATH,TYPE,RM,HOTPLUG)
EOF
exit $failed
