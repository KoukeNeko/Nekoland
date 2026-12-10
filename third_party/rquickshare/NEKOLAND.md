# rquickshare in Nekoland

rquickshare is Martichou's open implementation of Google's Quick Share (formerly Nearby Share) for
Linux and macOS. KoukeDrop uses its library, `core_lib` (`rqs_lib`), through `koukedrop-quickshare`
(the `quickshare/` folder), a small program that speaks the same JSON lines as the AirDrop engine,
`shell/koukedrop-engine.py`, so that `nekoland-koukedrop` lists Android devices beside Apple ones.
Quick Share runs over the ordinary Wi-Fi or wired network (mDNS and TCP), with Bluetooth LE to wake
phones nearby, so it needs no special Wi-Fi card.

- Source: https://github.com/Martichou/rquickshare at commit
  `378d8ae969941bee4bf60ad34ac9cf8bb7005eb7` (2025-06-16), `core_lib` only.
- License: GPL-3.0 (`LICENSE`). `koukedrop-quickshare` links it and so is GPL-3.0 too; it is its own
  program beside Nekoland.
- Left out: the Tauri app, the TypeScript builds of the bindings (`dist`, `esm`, npm files) and
  `Cross.toml`. `bindings/` stays: `build.rs` lists it.
- Changed: `src/hdl/inbound.rs` keeps only the last part of the name a sender gives each file,
  so that a name such as `../x` or `/etc/x` cannot write outside the download folder, and
  creates each file only where none is, so that one that took the name between the asking and
  the accepting is not written over.

Building it needs `protoc` (protobuf-compiler) for its `.proto` files and D-Bus headers for BlueZ.
Two of its dependencies come from git (Martichou's `mdns-sd` and `sys_metrics`), pinned by
`quickshare/Cargo.lock`.
