# LumaArc · TCOMAS LX800 AIO Display

[简体中文](README.md) · **English**　 |　[Windows x64](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/download/v1.3.1/LumaArc.Desktop_1.3.1_x64-setup.exe) · [Stock media](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/download/v1.2.0/TCOMAS-LX800-Stock-Media.zip) · [Releases and checksums](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/latest)

An independent Rust rewrite of the Windows display controller for the 480 × 480 round LX800. Play an animation with CPU, GPU, RAM and VRAM usage plus GPU temperature along the lower arc. Live readings update every 500 ms. An optional Windows service keeps playing after you close the panel.

## LumaArc Desktop 1.3.1

Install the Windows x64 package or choose **Settings → Check for updates → Install and restart** in 1.3.0. The installer upgrades an existing Windows service while preserving media, rotation and run state. Windows may request elevation. If startup or the display handshake fails, the installer attempts to restore the previous service. The panel flags mismatched versions and offers **Service → Sync service version** to retry.

Live and standby brightness range from **25% to 100%**. Screen-off and shutdown dimming use 25%. **Offline → Off** still turns off the backlight.

Select Graphite or Lime, then enter **1–30 Hz** on the home screen. The panel saves an integer after 280 ms of inactivity. The service picks it up automatically. Without the service, the rate applies to the preview. The clock runs at 30 fps independently of sensor sampling. Videos have a separate frame rate and a first-frame preview.

Settings follow the system language, appearance and accent by default. Choose Simplified Chinese or English, light or dark mode and a custom accent. Other languages fall back to English. The Windows service continues playback when the panel closes. The macOS and Linux code covers preview, metrics and preferences. Those platforms remain untested.

On Windows, install Rust MSVC, WebView2, PowerShell 7, Node.js 24 and FFmpeg. In [desktop](desktop), run `npm ci`, `pwsh -File prepare.ps1` and `npm run tauri dev`. Run `npm test` with Edge and simulated device data. See [signed builds](desktop/README.md). The downloads, screenshots and measurements below describe the previous app.

![LumaArc Desktop with simulated metrics](docs/desktop-zh.png)

![LumaArc in English showing Polar Night and five live readings](docs/LumaArc-en.png)

## Legacy portable panel (1.2.0)

1. Extract the x64 ZIP to a writable folder and open **LumaArc.exe**. The native clock works immediately. For video, GIFs, images and the three included animations, install [FFmpeg](https://ffmpeg.org/download.html) and put its executable on PATH. Prepared LXV files play directly.
2. Exit other applications sending frames to the same device. Drop a video on the window or pick an animation, then select **Bottom**. Try 20 fps and 90° clockwise rotation first. Use the language button at the top to switch between English and Simplified Chinese.
3. Select **Start display** to try it. For automatic playback, select **Service → Save and start service** and confirm the Windows prompt. Return to this tab to apply changes, stop playback or uninstall the service. The panel runs a local preview while the service owns the device.

**Hardware**　Windows x64 and a single TCOMAS LX800 with USB ID `1A2C:151D`. The playback pipeline has been tested with V75 and V78. This app controls only the display. It leaves pump speed, fans, motherboard settings and firmware untouched. Your computer must stream custom animations continuously. When all players stop, the controller determines its idle screen.

## Why rewrite the controller?

Closing the vendor window left a group of processes in memory. Exiting those processes stopped the animation. LumaArc separates the panel, media conversion and playback so only the components in use need to run.

| Vendor version and observation | Practical impact and evidence | LumaArc approach |
|---|---|---|
| T’OWEI 2.1.37 and 2.1.43 hide an Electron window in tray mode and disable background throttling | In isolated idle tests, five processes retained over 110 MiB of private working set with the window hidden | Native Win32 panel. A single playback service requires no tray or browser runtime |
| Custom media can require decoding, scaling, rotation, compositing and JPEG encoding | Intermediate and preview buffers add up. One 960 × 960 RGBA frame needs about 3.52 MiB. This does not establish that the entire video stays in memory | Convert to a frame-addressable LXV stream during import. FFmpeg exits after conversion. Reuse the rotation buffer and skip late frames to bound the queue |
| LX800 transmission targets changed from 80 Hz in 2.1.37 to 30 Hz in 2.1.43 | Keeping the connection active can require repeated writes of the same frame | Target 30 Hz transport, independently paced 5–30 fps content and a separate sensor timer |
| The 1.0.2.17 sensor loop sleeps for about 5 seconds. Some 2.x paths default to 3–5 second sampling or forwarding | A redraw can repeat cached readings. Actual intervals depend on settings | Sample overlays every 500 ms and update the clock once per second. Unavailable readings use placeholders |
| In 1.x code, GPU core and memory loads can share one output field | Static inspection suggests an ordering-dependent overwrite risk | Separate busiest GPU engine use and resident VRAM percentage |
| Historical 2.x crash reports included faults in a GPU management library and a Chromium allocation failure | Crash locations alone cannot establish the root cause or a memory leak | Windows graphics and system counters. No NVML, HWiNFO or additional monitoring driver in the playback path |
| Custom playback ended when the vendor processes exited | Live mode needs a continuous host stream. Multiple writers can contend for USB | Optional auto-start service or a per-login background player. Exclusive access to both verified HID interfaces and service retries |
| [Vendor firmware V78](https://tcomas.cn/FirmwareUpgradeTest) addressed malformed data, blank screens and repeated disconnects | These device issues are distinct from application memory usage | Check JPEG dimensions, size and packet boundaries. Record connection status. Prefer the USB parent's bus-reported name to avoid the five-second string query timeout observed after idle |
| Limited custom overlay positions and a circular aperture | The physical screen clips corners that look fine in a square preview | The panel and player share the layout. Text and shadows stay within a 225 px radius. Use the upper arc or turn overlays off when needed |

## Measurements and limits

Windows x64 with 16 logical processors. CPU is normalized to total system capacity. Memory figures are means. The workloads differ, so these rows do not imply a percentage saving.

| Version and workload | Processes | Private working set | Private commit | CPU |
|---|---:|---:|---:|---:|
| T’OWEI 2.1.37, isolated idle | 5 | 124.95 MiB | 190.77 MiB | 0.13% |
| T’OWEI 2.1.43, isolated idle | 5 | 114.48 MiB | 183.58 MiB | 0.08% |
| LumaArc 1.1.1 service, V78 hardware, 3 minutes | 1 | 6.00 MiB | 6.74 MiB | 0.474% |

The vendor tests loaded each application package under its matching Electron version with the window hidden, no connected device, sensor collection or screen output. The service ran a 20 fps animation with live readings and the panel closed. Import costs were excluded. All 180 one-second intervals recorded writes, handles went from 159 to 156, and 360 sensor intervals averaged 500.0 ms. A short test cannot rule out a slow leak. USB writes cannot prove that the physical screen stayed lit. The bilingual UI ships in 1.2.0. The table identifies the version actually measured.

## Media and scope

- The base download includes the clock, First Light, Polar Night and Lightwaves. Extract the [optional stock media ZIP](https://github.com/lazyalex616/TCOMAS-LX800-AIO-Rust-Rewrite/releases/download/v1.2.0/TCOMAS-LX800-Stock-Media.zip) beside the executable. Keep the `presets`, `legacy`, `thumbs` and `extras` folders intact and reopen the panel.
- Version 1.0.2.17 contributes 18 round-screen assets, 12 compatible skins and 50 auxiliary components. The [official 2.x LX800 manifest](https://upgrade-1318931438.cos.ap-beijing.myqcloud.com/TCOMAS/tcomas2/resource/lx800/manifest.json) lists 20 videos and one default image. The archive includes per-file SHA-256 values. Extras are layers and static examples, separate from the gallery. Third-party rights remain with the original owners. No new license for these assets is granted.
- Twelve gauge layouts and twelve clock faces support live readings or hands. Weather backdrops have no online forecast. Unavailable CPU and memory-module temperatures are left blank. Game detection, music effects, desktop mirroring and permanent flashing are outside the scope.
- Media conversion stays local. Each LXV is limited to 512 MiB and 108,000 frames. The service runs under LocalService and preserves the original service identifier `LX800Studio`. Save the service configuration again to apply a new interface language to the service.

## Build and diagnostics

Install Rust for x64 MSVC, Visual Studio C++ Build Tools, the Windows SDK and PowerShell 7. Run from the repository root.

```powershell
cargo test --locked -- --test-threads=1
cargo clippy --locked --all-targets -- -D warnings
./build.ps1
```

The app is built at `dist\LumaArc\LumaArc.exe`. The release binary is unsigned. Compare the archive with SHA256SUMS.txt using `Get-FileHash`. Use `--lang en` or `--lang zh-CN` for a session override. Use `--status --report status.txt` for service diagnostics. The read-only descriptor check `--probe --report probe.txt` can fail while another player owns the device.

References include the [TCOMAS application](https://tcomas.cn/downloads), [vendor release notes](https://tw.tcomastech.com/software.html), [community LX800 protocol implementation](https://github.com/12-yuba/lx800ctl/blob/main/lx800ctl.py) and [Microsoft Windows bindings for Rust](https://github.com/microsoft/windows-rs). LumaArc is independent and unaffiliated with TCOMAS.
