# Configuration

[Nekoland](../README.md) / [Documentation](../README.md#documentation)

Nekoland reads `~/.config/nekoland/config.toml`. Every key is optional.
[Settings](settings.md) applies most changes immediately. After editing the file
by hand, run `nekoland msg reload`. Use [`nekoland msg config`](commands.md#compositor-commands)
to inspect the active configuration.

The [example file](../data/config/config.toml) sets the wallpaper, pins Dock
applications and starts Fcitx5. Nekoland manages the wallpaper through swaybg.
An extra wallpaper started through `autostart` stays underneath it for the session.
X11 clients, including Wine, inherit `XMODIFIERS=@im=fcitx` unless `XMODIFIERS`
is already set.

[Displays](#displays) ·
[Startup and commands](#startup-and-commands) ·
[Desktop and applications](#desktop-and-applications) ·
[Dock](#dock) ·
[Menu bar](#menu-bar) ·
[System monitors](#system-monitors) ·
[File previews](#file-previews) ·
[Appearance](#appearance) ·
[Keyboard and pointer](#keyboard-and-pointer) ·
[Accessibility](#accessibility) ·
[Lock screen](#lock-screen) ·
[Power and battery](#power-and-battery) ·
[Notifications](#notifications) ·
[Window management](#window-management) ·
[Background agents](#background-agents)

## Displays

| Key | Meaning |
| --- | --- |
| `mode` | Display mode as `WIDTHxHEIGHT`, at its fastest rate, or `WIDTHxHEIGHT@HZ`; the display's preferred one otherwise |
| `scale` | How many pixels each point is drawn with: 2 on a display dense enough to be Retina (4K desktop displays, high-resolution laptop panels), 1 otherwise, and the host's own scale when running in a window |
| `rotation` | How far the picture is turned, clockwise, for a display stood on its side: 0 (the default), 90, 180 or 270 |
| `display_scales` | The scale of single displays, by name, as `{ "HDMI-A-1" = 1.5 }`, in place of `scale` for those |
| `mirror_displays` | Whether the displays show the same part of the desktop from its left edge, not side by side; off unless set |
| `display_order` | The displays' names, left to right; the first is the main display, with the menu bar and the Dock. Displays it leaves out follow in the order they were found |
| `show_fps` | Whether the frames drawn each second are counted in the top right corner; off unless set |
| `night_shift`, `night_shift_from`, `night_shift_to`, `night_shift_warmth` | Night Shift, warmer colours through the displays' gamma ramps: `off` (the default), `on`, `sunset` from the sun's setting to its rising where the time zone is, as worked out from its place in `zone1970.tab` (from `night_shift_from` to `night_shift_to` in a zone with none, as UTC), or `scheduled` from `22:00` to `07:00` unless set; and how warm, from 0 to 1, 0.7 unless set |
| `color_profile` | The path of an ICC profile whose calibration curves (its `vcgt` tag, as colord and DisplayCAL write it) the displays' gamma ramps follow, under Night Shift; none unless set |

## Startup and commands

| Key | Meaning |
| --- | --- |
| `autostart` | Shell commands started once the compositor is up |
| `terminal`, `launcher` | Commands behind the [keyboard shortcuts](commands.md#keyboard-shortcuts) |
| `launcher_search` | What the launcher takes before the text to search for |
| `volume_up`, `volume_down`, `volume_mute`, `brightness_up`, `brightness_down` | Commands behind the media keys |

## Desktop and applications

| Key | Meaning |
| --- | --- |
| `apps_view` | How the applications are shown: `overview` (the default), `launchpad`, `shelf` or `sidebar`; see [Overview](desktop.md#overview) |
| `wallpaper`, `wallpaper_mode` | A picture drawn on the desktop by swaybg, and `fill` (the default), `fit` or `center` |
| `desktop_icons`, `desktop_sort`, `desktop_free` | Whether the files in the Desktop folder show on the desktop, on unless set; their order: `name` (the default), `added`, `modified`, `created` or `kind`; and whether they stay where they are dragged instead, off unless set |
| `hot_corner_top_left`, `hot_corner_top_right`, `hot_corner_bottom_left`, `hot_corner_bottom_right` | What pointing into that corner of a display does: `none` (the default), `overview`, `apps` or `lock`, optionally prefixed with modifier keys such as `Super+overview`, `Alt+lock` or `Ctrl+Shift+apps` (`Super`/`Cmd`, `Ctrl`, `Alt`/`Option`, `Shift`) |

## Dock

| Key | Meaning |
| --- | --- |
| `dock` | The applications kept in the Dock, by desktop entry name; the Dock writes it back when they are rearranged |
| `stacks` | The folders at the Dock's right end, each `{ path, sort, show, view }`: `sort` is `name`, `added`, `modified`, `created` or `kind`, `show` is `stack` or `folder`, `view` is `fan`, `grid`, `list` or `auto`; the downloads folder unless set, written back by the Dock |
| `dock_size` | How big the Dock's icons are, from 24 to 96, the rest of it growing with them; 40 unless set, written back when the line between its icons is dragged |
| `dock_position` | The edge the Dock is at: `left`, `bottom` or `right`; at the bottom unless set |
| `dock_autohide` | Whether the Dock slides off its edge until the pointer reaches that edge, leaving windows the room; off unless set |
| `dock_magnify`, `dock_magnify_scale` | Whether the Dock's icons grow as the pointer passes over them, and how big the one under it grows: on, and 1.6 times, from 1 to 2, unless set |
| `dock_indicators`, `dock_bounce` | Whether a dot under an icon says its application runs, and whether an icon bounces when clicked: both on unless set |
| `dock_minimize_into_app` | Whether a minimized window goes into its application's icon instead of a tile of its own; off unless set |

## Menu bar

| Key | Meaning |
| --- | --- |
| `clock_24h`, `clock_date`, `clock_weekday`, `clock_seconds` | How the menu bar's clock reads: 24 hours, the date and the weekday unless set, no seconds |
| `clock_flash` | Whether the colon between the clock's hours and minutes flashes each second; off unless set |
| `menu_bar_network`, `menu_bar_sound` | Whether the menu bar shows the network's and the sound's icons; both unless set |
| `menu_bar_vpn` | Whether the menu bar shows the VPN helper's profiles: each turned on and off from its menu, and Settings opened for one that asks for a password; on unless set |
| `menu_bar_battery`, `menu_bar_battery_percent` | Whether the menu bar shows the computer's battery, where it has one, and its percentage beside it; the battery without its percentage unless set |
| `menu_bar_order` | The order of the menu bar's icons, left to right, as dragging one with Ctrl held leaves it: `battery`, `network`, `vpn`, `sound`, `stats:cpu` and the other readings below, and `item:` followed by an application's item's ID; ones not named go on the left |
| `menu_bar_spacing` | The room between the icons on the menu bar's right, in pixels, up to 32; 8 unless set |
| `menu_bar_background` | Whether the menu bar has its glass, or shows the desktop through it, its text dark or light as the wallpaper under it is; on unless set |

## System monitors

| Key | Meaning |
| --- | --- |
| `stats_cpu`, `stats_gpu`, `stats_ram`, `stats_disk`, `stats_network`, `stats_sensors` | Which of the system's readings the menu bar shows, as Stats does on the Mac: the CPU, the GPU (AMD's, NVIDIA's through `nvidia-smi` with its clocks, fan, power limit, encoder and PCIe link, or Intel's i915 from its clients' `fdinfo`), the memory, a disk's room with each disk's SMART, the network's speed, and the sensors: the temperatures, the fans, the board's voltages and the power, the whole machine's where Intel's platform domain or a battery running it says, else the CPU's from RAPL and the GPU's added. RAPL and SMART are root's to read; `nekoland-sensors.service`, which `install.sh` starts, publishes them in `/run/nekoland-sensors`, the power as a second's average. Each opens a panel with its history, what makes it up and the busiest processes, by CPU, memory, disk reads and writes, or network traffic (from `ss`). Settings has a page for each. None unless set |
| `stats_cpu_widgets` and the same for `gpu`, `ram`, `disk`, `network` and `sensors` | What each reading shows in the bar, left to right, as inline tables: `kind`, one of `label`, `mini` (a number), `line_chart`, `bar_chart`, `cores`, `pie_chart`, `tachometer`, `ring`, `memory` (use over size), `speed` (two speeds), `network_chart` (two speeds' lines), `sensors` (the readings `stats_sensors_shown` names), `text`, `state` (the memory's pressure, the network connected) and `icon`; and its options: `label` (the name beside it), `color` (`alert`, yellow past 80% and red past 90%, or `mono`), `frame` (`none`, `box` or `frame`), `value` (a line's value over it), `history` (readings a chart shows), `scale` (`linear`, `square`, `cube` or `log`, for two speeds' lines), `reverse` (two speeds the other way round, the memory's free in place of its use), `rows` (`two` or `one`), `symbols` (`arrows`, `dots`, `letters` or `none`) and `text` (filled in as `stats_text` is), such as `stats_cpu_widgets = [{ kind = "mini" }, { kind = "line_chart", frame = "frame" }]`. A number with its name unless set, the network's two speeds |
| `stats_cpu_interval`, `stats_cpu_processes`, `stats_cpu_history` and the same for the others | How many seconds apart each reading is taken, 1 to 10, 2 unless set; how many of the busiest processes the CPU's, the GPU's, the memory's, the disk's and the network's panels list, up to 10, 5 unless set, 0 for none; and how many readings each panel's chart holds, up to 300, 60 unless set |
| `stats_cpu_alert`, `stats_cpu_alert_system`, `stats_cpu_alert_user`, `stats_gpu_alert`, `stats_ram_alert`, `stats_ram_alert_free`, `stats_ram_alert_swap`, `stats_ram_alert_pressure`, `stats_disk_alert` | The percent past which a notification tells of a reading, after two readings in a row and again only after it has come back: the CPU's use in all, by the kernel and by programs, the GPU's, the memory's use, its free below it, its swap used and its pressure, and the disk's. 0, none, unless set |
| `stats_sensors_alerts` | Past what each sensor's reading notifies, by its name, in °C, or in W for `power`, `hottest` for the hottest temperature, such as `{ hottest = 90, power = 300 }`. None unless set |
| `stats_network_alert_connection`, `stats_network_alert_interface`, `stats_network_alert_address`, `stats_network_alert_public_ip` | Whether a notification tells of the network lost or back, of another interface, and of a new local or public address. Off unless set |
| `stats_sensors_shown` | The sensors' readings the bar shows, by name: `hottest`, `power`, or a temperature's, a fan's or a voltage's as their panel names it, the first in `mini` and all in `sensors`. `["hottest"]` unless set |
| `stats_cpu_cores` | Whether the CPU's panel has a bar a core. On unless set |
| `stats_gpu_shown` | The GPU shown, by its name, the first found unless set |
| `stats_disk_mount`, `stats_disk_smart`, `stats_disk_chart_scale` | The disk shown, by where it is mounted, `/` unless set; whether its panel shows the disks' SMART, on unless set; and how its panel's chart scales the two speeds, as `scale` above |
| `stats_network_interface`, `stats_network_bits`, `stats_network_threshold`, `stats_network_chart_scale`, `stats_network_reverse` | The interface whose speed is shown, the default route's unless set; speeds in bits rather than bytes; the speed in KB/s under which the bar shows none, 0 unless set; how its panel's chart scales the two speeds; and whether the panel puts the upload first |
| `stats_combined` | Whether the readings are one item in the menu bar, opening a panel of them all, each row opening its own. Off unless set |
| `stats_fahrenheit` | Whether temperatures are in Fahrenheit. Off unless set |
| `stats_text` | Text the readings show as one item in place of their own looks, with `$cpu`, `$gpu`, `$ram`, `$disk`, `$temp`, `$down`, `$up` and `$power` in it replaced by theirs, such as `CPU $cpu ↓ $down`. None unless set |
| `stats_fan_control` | Whether the sensors' panel sets the fans that can be set, each given back to its chip or set by hand with a slider, never below 20%. It writes their `pwm` through `nekoland-fan`, started as root through polkit at the first change and kept until the compositor exits, so the password is asked once a login. `install.sh` loads `nct6775` at boot where the board has its chip. Off unless set |
| `stats_network_public_ip` | Whether the network's panel shows the public address and its country, asked of `ip.mac-stats.com` every ten minutes. Off unless set |

## File previews

| Key | Meaning |
| --- | --- |
| `hover_info`, `hover_delay`, `hover_style` | Whether resting on a file shows its panel, on unless set; after how many seconds, 0.1 unless set; and `full` (the default) or `tooltip`, only its kind, size and date |
| `hover_follow`, `hover_offset_x`, `hover_offset_y` | Whether the panel moves with the pointer, off unless set, and how far right of and below it, 15 pixels each unless set |
| `hover_auto_hide`, `hover_large_file_protection` | Whether the panel goes as soon as the pointer leaves its file, or stays until it rests on another, and whether text over 8 MB is left unread (256 MB without it); both on unless set |
| `hover_glass`, `hover_opacity` | Whether the panel is on glass, on unless set, or plain and this opaque, 0.7 to 1, 0.98 unless set |
| `hover_width`, `hover_font_size`, `hover_compact` | The panel's width, 300 to 600 pixels, 300 unless set; its text's size, 9 to 14 points, 11 unless set; and whether its spacing is tighter, off unless set |
| `hover_hide` | The parts of the panel left out, of `icon`, `type`, `source`, `dates`, `file`, `location`, `notes` and `tags`; a kind's part, by its name such as `照片`; or one field, as `照片/焦距` or `dates/建立`; `file/屬性修改日期` unless set |

## Appearance

| Key | Meaning |
| --- | --- |
| `glass` | Other layer surfaces or windows drawn on glass, by namespace or application ID, with the corner radius they draw; none unless set |
| `dock_glass` | Whether the Dock is on glass or on its tint alone; on unless set |
| `bar_opacity`, `bar_blur`, `glass_opacity`, `glass_blur` | How solid the tint over glass is, from 0 to 1, and how far its blur spreads what is behind it, from 0, none, to 1: of the menu bar and the Dock themselves, and of all other glass, menus, notifications, the Dock's popups, the overview, and behind windows, as GTK's menus and sidebars show it. 0.5 and 0.8, each blurred 0.5, unless set |
| `window_buttons` | How Nekoland's look draws window buttons, in GTK's programs and on the bars it draws for X11 windows: `plain`, glyphs on grey circles; or traffic lights, close, minimize and maximize as 14px circles in red, yellow and green, their glyphs shown under the pointer, `soft` at half the Mac's saturation or `standard` in its colours. Settings' 外觀 page sets it, and which side of the title bar they are at, GNOME's `button-layout`. `plain` unless set |
| `cursor_theme`, `icon_theme` | The cursor and icon themes Nekoland draws with, by folder name; a common one, as `$XCURSOR_THEME`, Adwaita or Yaru, unless set. Icons already drawn change when drawn again |
| `font` | The family of Nekoland's own text, and of GTK's in Nekoland's look, with Noto Sans CJK TC for what it lacks; `Ubuntu Sans` unless set |

## Keyboard and pointer

| Key | Meaning |
| --- | --- |
| `natural_scroll`, `tap_to_click`, `pointer_speed` | For mice and touchpads: off, on, and 0, from -1 to 1, unless set |
| `swipe_desktops`, `swipe_overview`, `swipe_app_windows` | How many fingers on the touchpad swiped left or right go from desktop to desktop, up open the overview, and down show the windows of the application in front, as the Mac's: `three`, `four` or `off`; `three`, `three` and `off` unless set. See Touchpad gestures |
| `pinch_apps`, `spread_desktop` | Whether the thumb and three fingers pinched show the applications, and spread show the desktop; both on unless set |
| `swipe_notification_center` | Whether two fingers swiped in from the touchpad's right edge open the Notification Center; on unless set |
| `three_finger_drag` | Whether three fingers drag what is under the pointer, the swipes set to three fingers taking four; off unless set |
| `scroll_speed` | How far scrolling goes, times what the mouse or touchpad sends: 1 unless set |
| `pointer_acceleration`, `left_handed`, `disable_while_typing` | Whether the pointer goes further the faster it moves, the buttons are swapped for the left hand, and a touchpad ignores touches while typing: on, off and on unless set |
| `keyboard_layout`, `keyboard_variant`, `keyboard_options` | The XKB layout, variant and options keys are read with, as setxkbmap takes them; `us` and none unless set |
| `key_repeat`, `repeat_delay`, `repeat_rate` | Whether a held key repeats, how many milliseconds it waits before it does, and how many times a second it then repeats; on, 200 and 25 unless set |

## Accessibility

| Key | Meaning |
| --- | --- |
| `cursor_size` | How many points across Nekoland draws the cursor: 24 unless set |
| `zoom` | How many times the screen is magnified around the pointer, up to 8; 1 (off) unless set. Super Ctrl = and Super Ctrl - change it by 0.5 |
| `color_filter` | A filter the displays' colour matrix applies: `grayscale`, or the correction for `protanopia`, `deuteranopia` or `tritanopia`, so that it takes a display that has a colour matrix; `none` unless set |
| `invert_colors` | Whether the displays' colours are inverted, through their gamma ramps; off unless set |
| `slow_keys_ms` | Milliseconds a key is held before it counts; a key held that long is sent when it is let go; 0, which counts every press, unless set |
| `sticky_keys` | Whether a modifier key let go on its own stays on for the next key pressed; off unless set |
| `bounce_keys_ms` | Milliseconds after a key is let go within which pressing it again is ignored; 0, which ignores none, unless set |

## Lock screen

See also [locking and login](sessions.md#screen-lock). PIN setup is managed in Settings.

| Key | Meaning |
| --- | --- |
| `lock_wallpaper`, `lock_blur` | Whether the lock shows the wallpaper rather than dark paper, and blurs it; both on unless set |
| `lock_style` | The lock's layout: `quiet` (the time in the middle, a row of widgets under it), `poster` (the hours over the minutes, bold, on the left) or `dial` (a clock with hands, its widgets on its face); `quiet` unless set |
| `lock_clock_color`, `lock_clock_weight` | The lock's clock as `#rrggbb` or `rainbow` (through the colours), else a colour of the wallpaper's where the style has one; and `light`, `regular` or `bold`, else the style's |
| `lock_clock_text`, `lock_clock_image` | Words and a small picture laid under the lock's clock, as Good Lock's ClockFace has them |
| `lock_dial_numerals`, `lock_dial_hands` | The `dial` style's figures, `none`, `arabic` or `roman`, `none` unless set; and its hands, `classic`, `thin` or `bold`, `classic` unless set |
| `lock_clock_at`, `lock_notices_at`, `lock_message_at` | Where the lock's clock, notifications and message stand instead of where the style puts them: their middle as `[x, y]` shares of the screen |
| `lock_clock_font`, `lock_clock_size`, `lock_clock_align` | The lock's clock's family, `font`'s unless set; `small`, `medium` or `large`, `medium` unless set; and `left`, `center` or `right`, `center` unless set, but the poster's always left |
| `lock_clock_seconds`, `lock_show_date` | Whether the lock's clock shows seconds, off unless set, and the date, on unless set |
| `lock_widgets` | What the lock shows beside the time, of `battery`, `playing` (an MPRIS player's title, with buttons to go back, play or pause and go on), `calendar` (today's next event from the Calendar), `world_clock` and `weather`; `battery` and `playing` unless set |
| `lock_world_clock`, `lock_world_clock_name` | The `world_clock` widget's zone, as `Asia/Tokyo`, and the city it is shown as, else the zone's last part |
| `lock_wallpaper_subject` | A picture of the wallpaper's subject on transparency, framed as the wallpaper is, drawn over the time above the password field, as One UI's depth effect does; best with `lock_blur = false`. Settings › 鎖定畫面 › 前景主體 › 去背 has one cut out of the lock's wallpaper by the services AI 生成桌布 uses: Stability AI takes the background away; the others are asked for a mask of the subject. The picture goes to that service |
| `lock_weather_at`, `lock_weather_name` | The `weather` widget's place, as `[latitude, longitude]`, and the city it is shown as. The place is sent to MET Norway (api.met.no) every half hour while locked |

### Messages and effects

| Key | Meaning |
| --- | --- |
| `lock_notices` | The notifications that came in while locked: `hidden`, `count` (how many from each program) or `full`; `count` unless set |
| `lock_message`, `lock_show_name` | Words the lock shows, such as whom to call; and whether it shows the user's name and picture (`~/.face`), on unless set |
| `lock_message_size`, `lock_message_color`, `lock_message_opacity` | The message's size in points, 10 to 40, 13 unless set; its colour as `#rrggbb`; and how opaque it is, 10 to 100 percent, 100 unless set |
| `lock_lock_icon`, `lock_lock_icon_file`, `lock_lock_icon_color` | The sign at the top of the lock: `none`, `padlock`, `shield`, `key`, `heart`, `paw` or `picture` (the file's), `none` unless set, or `padlock` where the older `lock_show_lock_icon` is on; and its colour as `#rrggbb` |
| `lock_power_buttons` | Whether the lock has sleep, restart and power off buttons at its foot; on unless set |
| `lock_shortcuts`, `lock_shortcuts_layout`, `lock_shortcuts_unlocked` | Apps the lock opens, by desktop entry ID: two in the corners at its foot (`corners`) or six in a row (`row`), or six up the right edge (`column`), `corners` unless set; and whether they open over the lock without the password, off unless set |
| `lock_wallpaper_folder` | A folder whose pictures take turns as the lock's, in order of their names, the next each time the screen locks, as One UI's Dynamic Lock Screen; `lock_wallpaper_file` comes first, and `lock_wallpaper_subject` is not drawn over them |
| `lock_wallpaper_file`, `lock_dim` | A picture of the lock's own, the desktop's unless set; and how much darker the lock makes it, 0 to 80 percent, 0 unless set. Settings › 鎖定畫面 › AI 生成桌布 has one made from a description by OpenAI, Google Gemini or Stability AI with the person's API key, or by ChatGPT through the Codex CLI signed in with ChatGPT; the description goes to that service, and the keys are kept in `~/.config/nekoland/image-services`, readable by its owner alone |
| `lock_stickers` | Pictures placed on the lock, as `[{ file = "…", at = [x, y], size = 160 }]`: each one's centre as shares of the screen, `[0.78, 0.3]` unless set, and its longer side in points, 160 unless set. The older `lock_sticker`, `lock_sticker_at` and `lock_sticker_size` give one more |
| `lock_unlock_effect`, `lock_unlock_duration` | How the lock goes once the password is given: `lift`, `fade`, `slide`, `expand`, `spread`, `wave`, `warp`, `ripple`, `mosaic`, `wiper`, `paint`, `glitch` or `swirl`, `lift` unless set; and in how many milliseconds, 560 unless set |
| `lock_unlock_direction`, `lock_unlock_easing`, `lock_unlock_color` | The way `slide`, `wave`, `wiper` (`left` and `up` turn it the other way round), `paint` and `glitch` go: `left`, `right`, `up` or `down`, `right` unless set but `left` for `slide`; the pace, `out`, `inout` or `linear`, `out` unless set; and the colour of `spread`'s edge, `ripple`'s rings, `paint`'s brush and `glitch`'s bands as `#rrggbb`, the wallpaper's unless set |

### Power and authentication

| Key | Meaning |
| --- | --- |
| `lock_screen_off_after` | Seconds without input while locked after which the displays turn off, counted from locking at the soonest; as `screen_off_after` unless set |
| `lock_always_on` | Whether the locked displays dim to the time on black instead of turning off, after `lock_screen_off_after` (30 seconds unless set) |
| `lock_always_on_widgets`, `lock_always_on_stickers`, `lock_always_on_brightness` | Whether the always-on display also shows the widgets and the stickers, both off unless set; and how bright it is, 20 to 100 percent, 100 unless set |
| PIN | Settings › 使用者 › PIN sets six digits or more that unlock the lock screen as the password does, kept hashed (SHA-512 crypt, a million rounds) in `~/.local/share/nekoland/pin` for the user alone; five wrong ones in a lock leave only the password. Off until set |
| `lock_fingerprint` | Whether a finger enrolled with fprintd unlocks, as the password does (on unless set). Settings › 鎖定畫面 › 指紋 enrolls and removes fingers |
| `lock_fingerprint_effect` | What a finger on the reader shows around the fingerprint: `ripple`, `glow` or `none`, `ripple` unless set; in the wallpaper's colour when the reader knew it, red when not |

## Power and battery

| Key | Meaning |
| --- | --- |
| `screen_off_after`, `sleep_after` | Seconds without input after which the displays turn off, and after which the computer sleeps, unless a program keeps the screen awake; never unless set. On a computer with a battery these hold on the power adapter |
| `screen_off_after_battery`, `sleep_after_battery` | The same while running on the battery: 120 and 600 unless set, as the Mac's |
| `low_power_mode` | When Low Power Mode is on, as the Mac's: `never`, `always`, `battery` or `adapter`, `never` unless set. It puts power-profiles-daemon on `power-saver` (back on the profile before it after) and draws the menu bar's battery yellow; the battery's menu turns it on and off |
| `charging` | How far the battery charges, where its driver has `charge_control_end_threshold`: `full`, `optimized` (the Mac's Optimized Battery Charging: on the adapter it is held at 80% until 90 minutes before the time of day the history shows it usually pulled, once it has been pulled within 45 minutes of that three times; the battery's menu says until when) or `limit` (never past 80%); `full` unless set. The compositor sets the limit itself, once Settings › 電源 › 充電 has, as root, let the user's group write it, kept by `/etc/udev/rules.d/90-nekoland-charge-limit.rules`; `full` leaves a limit others set alone |
| `dim_on_battery` | Whether the backlight dims to three quarters as the battery takes over, and comes back as the adapter is plugged in, unless it was set otherwise in between; on unless set |
| Battery | The menu bar's battery is drawn as the Mac's: filled to the charge, red at 10% or less on battery, with a bolt while charging and a plug on the adapter otherwise. Its menu has the power source, the time left or to full, Low Power Mode, the applications with windows that kept a tenth of a core busy over the last 30 seconds, and Settings. Running on it, a notification warns at 20% and 10%, and the computer sleeps at 3%; plugging in plays `power-plug`. A line every five minutes in `~/.local/state/nekoland/battery-history` (31 days kept) feeds Settings › 電源's charts of the level and screen time over 24 hours or the battery used and screen time over 10 or 30 days. Pointing at a bar of the charts says its time and value. Settings › 電源 also shows the battery's health and `charging`, and the control center a Low Power Mode tile with the charge under it. `NEKOLAND_POWER_SUPPLY` names a folder laid out as `/sys/class/power_supply` to stand in for it, to try all this without a battery |
| `power_button`, `lid_close` | What the power button and closing the lid do: `shutdown`, which asks first, `sleep`, `lock` or `ignore`; `shutdown` and `sleep` unless set |

## Notifications

| Key | Meaning |
| --- | --- |
| `notification_seconds` | How many seconds a notification's banner stays when its program leaves that to Nekoland: 5 unless set |
| `notification_previews` | Whether a notification's banner shows its text, or its title alone; its text unless set |
| `quiet_scheduled`, `quiet_from`, `quiet_to` | Whether Do Not Disturb also holds each day from `quiet_from` to `quiet_to`, `22:00` to `07:00` unless set; off unless set |
| `notifications_off` | The programs, by the name they send notifications under, whose notifications never show, as banners or in the Notification Center; Settings' 通知 lists those that have sent one, kept in `~/.local/state/nekoland/notifiers` |

## Window management

| Key | Meaning |
| --- | --- |
| `focus_follows_pointer` | Whether the keyboard goes to the window the pointer moves into, without raising it, instead of the one clicked; off unless set |
| `edge_tiling` | Whether a window dragged to the display's edge fills the part that edge stands for, shown under it while it is held there: a side its half, a corner its quarter, the top all of it, as on Windows; on unless set |
| `window_gap` | Points left between windows put side by side, and around them, up to 64; none unless set |
| `animations` | Whether windows, desktops and menus move to where they go, as described in [Motion](desktop.md#motion), rather than jump there; on unless set |

## Background agents

See [background agent permissions](automation.md#permissions).

| Key | Meaning |
| --- | --- |
| `agent_clients` | Caller-name policy for background automation. False blocks requests. True still requires the window chooser on every new connection. |
| `agent_visual_overlay` | Whether a window being driven in the background shows the Agent highlight border, click ripple, and cursor badge; on unless set |
