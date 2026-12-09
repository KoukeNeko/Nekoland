# OWL in Nekoland

OWL (Open Wireless Link) is seemoo-lab's open implementation of Apple Wireless Direct Link (AWDL),
the Wi-Fi link that AirDrop runs over. KoukeDrop runs it as root through `nekoland-owl@.service` on
the Wi-Fi card chosen in Settings, which then becomes the `awdl0` interface the KoukeDrop engine
talks over.

- Source: https://github.com/seemoo-lab/owl at commit `0ee3263f944ea721c355f826aa90d636d012a512`
  (2026-10-12), with its `radiotap` submodule at `94984dd829a605a2d7af55241145c159607f3b30`.
- License: GPL-3.0 (`COPYING`); radiotap's own is in `radiotap/COPYING`. OWL is built into its
  own program and run beside Nekoland, never linked into it.
- Left out: the `googletest` submodule and the CI files.
- Changed: `CMakeLists.txt` builds the tests only where googletest was put back, so the daemon
  configures without it.

The card must support *active* monitor mode with frame injection, and while OWL has it the card
is not connected to a Wi-Fi network (README, "Limitations").
