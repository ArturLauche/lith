# Lith

**Something great just happened in your game. Press a key, and the last 30 seconds are saved as a video.**

Lith is an instant replay recorder for Linux, with an early Windows preview. It aims to be a local-first alternative to Medal and NVIDIA ShadowPlay: no account, no uploads, and no particular graphics card required.

> **Early preview.** Lith has not had a release yet. The recorder passes its automated tests, but it still needs testing on real desktops, games and Windows PCs. See [what has been tested](#what-has-been-tested).

## How it works

```text
your screen + sound ──► encoder ──► replay buffer ──► press save ──► MP4 clip
                                    (last 30 s,
                                     older video is thrown away)
```

1. **You turn on instant replay.** Lith records your screen and sound, but keeps only the last few seconds or minutes. You choose how long.
2. **You play.** Old footage is deleted as new footage arrives, so the buffer does not fill your disk.
3. **You press save.** The buffered footage becomes a normal MP4 file in your clip folder, and recording continues.

Everything stays on your computer. Lith records the screen through your desktop's own screen-sharing system and does not inject anything into games.

## What it can do

- **Instant replay:** save the last 2 seconds to 10 minutes. High quality settings can shorten the longest replays.
- **Continuous recording:** record a whole session while instant replay keeps running.
- **Sound your way:** record desktop audio and your microphone, mixed or as separate tracks. On Linux you can record only the applications you choose.
- **Graphics card encoding:** uses VAAPI or NVENC when available, and the processor otherwise.
- **Clip library:** search, sort, rename, favorite and group clips by game.
- **Smart Export:** make a copy that fits under a file size limit, such as 10 MB.
- **Studio:** cut clips on a timeline, and add text, pictures or music by dragging.
- **Out of the way:** on Linux, Lith runs from the tray with its window closed, can open at login, and tells you when a replay is saved.
- **Crash recovery:** if the encoder fails, Lith restarts it and keeps the finished footage.

## Quick start on Linux

You need a Wayland desktop with screen sharing support, PipeWire, and FFmpeg with `libx264`. There is no download yet, so build Lith with a current stable [Rust toolchain](https://rustup.rs):

```sh
git clone https://github.com/ariisadev/lith.git
cd lith
cargo build --release -p lith-client
./packaging/install.sh
```

<details>
<summary>Packages needed to build and run</summary>

- **To build on Debian or Ubuntu:** `build-essential pkg-config libclang-dev libpipewire-0.3-dev libspa-0.2-dev libasound2-dev`
- **To run:** `ffmpeg` (including `ffprobe`), `pipewire`, `xdg-desktop-portal` and the portal backend for your desktop
- **For desktop audio:** `pipewire-pulse` or PulseAudio, and an FFmpeg with the `pulse` input
- **To open clips and folders:** `xdg-open`, usually from `xdg-utils`

The installer copies Lith and its menu entry into `~/.local`. Set `PREFIX` to change that, or `DESTDIR` to stage a package. `./packaging/package-linux.sh` creates `target/lith-linux-x86_64.tar.gz` from the release build. That archive needs a glibc at least as new as the build machine's.

</details>

Then save your first clip:

1. Open Lith from your application menu, or run `lith-client`.
2. On **Overview**, press **Turn on** and approve the screen when your desktop asks.
3. Wait for the line to fill a little, then press **F9** or **Save replay**. Your desktop may ask you to confirm the shortcut or give it a different key.
4. Find the video under **Clips**, or in `~/Videos/Lith`.

You can close the window while you play. Lith keeps running in the tray; right-click its icon and choose **Quit Lith** to stop it. On desktops without a tray, such as standard GNOME, closing the window quits Lith and turns instant replay off.

### If the shortcut does not work

Some desktops do not let applications register global shortcuts. Add shortcuts in your desktop's keyboard settings that run `lith-client save` and `lith-client toggle`. For example:

- **Sway:**
  ```text
  bindsym F9 exec lith-client save
  bindsym Alt+F9 exec lith-client toggle
  ```
- **Hyprland:**
  ```text
  bind = , F9, exec, lith-client save
  bind = ALT, F9, exec, lith-client toggle
  ```

**Alt+F9** turns instant replay on or off, also inside a game. If that was a slip, you have a minute: **F9** still saves the footage, and Alt+F9 again continues it.

### Command line

On Linux, `lith-client` also accepts:

- `lith-client save` — save the current replay buffer and print the clip path
- `lith-client toggle` — turn instant replay on or off
- `lith-client --background` — start hidden in the tray (used by login autostart)
- `lith-client --check` — verify `ffmpeg`, `ffprobe`, and available H.264 encoders

## Windows preview

The Windows version is experimental. It starts and records on a real PC, but it has had little testing.

1. Extract the whole ZIP file, and keep its `ffmpeg` folder beside `lith-client.exe`. Lith uses that copy, so you do not have to install FFmpeg.
2. Run `lith-client.exe`. Windows may warn that the publisher is unknown.
3. For the first test, choose **Processor** under **Recording → Advanced → Record with**. Lith records the primary display.
4. Keep the window open. The tray icon is not available on Windows yet, so closing the window quits Lith.

There is no release to download yet. To build the ZIP file yourself, you need Rust and the MSVC build tools:

```powershell
cargo build --locked --release -p lith-client
./packaging/package-windows.ps1
```

This downloads a fixed version of FFmpeg, checks its checksum and packs it into `target/lith-windows-x64.zip`. `./packaging/test-windows.ps1` checks the result.

<details>
<summary>Windows details</summary>

- **Check FFmpeg:** `./lith-client.exe --check | Out-String` in PowerShell shows which FFmpeg Lith uses and whether it can record with it. Without the `ffmpeg` folder, Lith looks for an installed one on your `PATH`.
- **Audio:** choose an output device under **Recording**. Lith records what that device plays, and reopens it if it disconnects or the default changes. That includes the sound Lith plays when a replay is saved; you can turn it off under **Settings → Startup and alerts**.
- **Sound problems:** **Diagnostics** counts short gaps, lost blocks and interruptions by the device, and shows how long the last save took.
- **Shortcuts:** set them under **Settings → Shortcuts**. If another program uses one, choose a different one.
- **Files:** settings are in `%APPDATA%\Lith`, the replay buffer in `%LOCALAPPDATA%\Lith\Replay`, the encoder's messages in `%LOCALAPPDATA%\Lith\ffmpeg.log`, and clips in `%USERPROFILE%\Videos\Lith`.
- **FFmpeg licensing:** FFmpeg is a separate program under the GPL, version 3. Its licence, its origin and where to find its source code are in the `ffmpeg` folder. If you pass the ZIP file on, those duties pass on to you.

</details>

## Choosing settings

The defaults are 30 seconds at 30 FPS. Changes under **Recording** apply the next time you turn on instant replay.

| Setting | What it means | Good starting point |
| --- | --- | --- |
| Replay length | How far back a saved clip goes (2–600 s) | 30–60 seconds |
| Frame rate | How smooth the video looks (1–120 FPS) | 60 for games, 30 for slower PCs |
| Quality | Video detail per second (500–100,000 kbps in Advanced) | **Balanced** (6 Mbps), or **High** (12 Mbps) for fast games |
| Resolution | Size of the video (under Advanced, even sizes up to 7680×4320) | **Same as the screen** |
| Record with | The hardware that compresses the video (under Advanced) | **Automatic** |
| Sound tracks | Whether sounds are combined or kept apart for editing | **Mixed** |

The microphone is off until you enable it.

Under **Settings → Startup and alerts**, Lith can open at login, turn on instant replay when it opens, and play a sound or show a notification for each saved replay. The sound also ends up in recordings of desktop audio.

### Keyboard shortcuts inside Lith

| Where | Shortcut | Action |
| --- | --- | --- |
| Anywhere | `Ctrl+1`–`Ctrl+6` | Switch pages (Overview, Clips, Games, Recording, Settings, Diagnostics) |
| Anywhere | `Ctrl+S` | Save changes on Recording/Settings, or save a replay when ready |
| Overview | `Ctrl+R` | Turn instant replay on or off |
| Clips | `Ctrl+F` | Focus the search box |
| Clips | `Ctrl+A` / `Ctrl+click` | Select all matching clips / toggle individual clips |
| Clips | Arrow keys / `Enter` / `Delete` / `Esc` | Move selection, open, move to trash (with confirmation), or cancel |
| Studio | `Space` | Play or pause |
| Studio | `S` / `I` / `O` | Split, set start, or set end at the playhead |
| Studio | `M` / `N` | Toggle magnet (ripple edits) / snapping |
| Studio | `Left` / `Right` (`+ Shift`) | Step playhead by 0.1 s (1 s with `Shift`) |
| Studio | `Alt` + drag | Temporarily pause snapping |
| Studio | `Delete` / `Backspace` | Remove selected part, overlay, or music |
| Studio | `Ctrl+Z` / `Ctrl+Shift+Z` | Undo / redo |

Deleted clips go to your desktop's trash, where you can restore them.

## Troubleshooting

Open **Diagnostics** first. It shows the encoder in use, dropped frames and recent problems, and can copy a report.

| Problem | What to try |
| --- | --- |
| The wrong screen is recorded | Use **Recording → Choose another screen**, then turn on instant replay again. |
| FFmpeg or encoder errors | Run `lith-client --check` to see which `ffmpeg`/`ffprobe` binaries and H.264 encoders Lith detects. |
| No desktop audio | Run `pactl info`. Lith needs `pipewire-pulse` or PulseAudio, and an FFmpeg with the `pulse` input. |
| The encoder keeps failing | Choose **Processor** under **Recording → Advanced**. If that works, check the graphics driver with `vainfo` or `nvidia-smi`. |
| Dropped frames keep rising | Use VAAPI or NVENC, then lower the frame rate or resolution. |
| "Not enough free space for the replay buffer" | Shorten the replay, lower the quality, or free space under `~/.cache`. |
| The shortcut does nothing | Bind `lith-client save` in your desktop's keyboard settings. |

## What has been tested

| Area | Status |
| --- | --- |
| Automated tests on Linux | Pass |
| 1080p at 60 FPS for 60 seconds, generated video | Passes with VAAPI on an RX 9060 XT and with software encoding on a Ryzen 5 5600 |
| Sound in time with video | Within 0.1 s in a test audio setup |
| Tray icon, closing and reopening the window | Tested on KDE Plasma (Wayland) |
| Real screen, game and microphone capture | Not tested yet |
| GNOME, Sway, Hyprland | Not tested yet |
| NVENC | Implemented, not tested on a real card |
| Effect on game FPS | Not measured yet |
| Windows | Automated tests pass. Starts on one real PC; recording there had distorted sound, whose fix is not confirmed yet |

Known limits:

- Lith records one screen at a time.
- Clip lengths are approximate, because footage is stored in pieces of about two seconds.
- There is no live microphone level meter.

## More detail

<details>
<summary>Where files are stored</summary>

- **Clips:** `$XDG_VIDEOS_DIR/Lith`, or `~/Videos/Lith`. You can change this in Settings.
- **Settings:** `$XDG_CONFIG_HOME/lith/settings.toml`, or `~/.config/lith/settings.toml`.
- **Replay buffer:** a private folder under `$XDG_RUNTIME_DIR`, which is usually memory. If there is not enough room, Lith uses the cache folder on disk. The buffer is limited to 512 MiB, so high quality settings can shorten long replays. It is removed when you stop, and leftovers from a crash are cleaned up on the next start.

</details>

<details>
<summary>What happens when something goes wrong</summary>

- **The encoder crashes or stalls:** Lith restarts it and keeps the finished footage. **Automatic** then switches to software encoding. After repeated failures within a minute the buffer stops, but you can still save what it holds.
- **The computer cannot keep up:** Lith drops frames instead of using more and more memory. Short stalls look like repeated frames, and stalls over two seconds leave a jump.
- **A sound source disappears:** on Linux, Lith records silence and reconnects when it returns. If a source cannot start, recording continues without it.
- **The screen size changes:** replays use the older footage until the new size has a finished piece. A continuous recording is split into separate clips.
- **Lith crashes during a continuous recording:** turning on instant replay again recovers the copied footage. Recording also ends by itself when less than 512 MiB of disk space is left.

</details>

<details>
<summary>Encoders and Smart Export</summary>

Lith records H.264 video. **Automatic** tries VAAPI, then NVENC, then software encoding, using a short test each time. If you choose an encoder that does not work, Lith reports an error instead of switching.

Smart Export writes an H.264 copy beside the original and keeps every audio track. Sizes use 1 MB = 1,000,000 bytes. Very small sizes can need several attempts or fail. You can edit the sizes under **Settings → Clips**.

</details>

<details>
<summary>Audio options</summary>

- **Desktop audio** is on by default. On Linux the source is `@DEFAULT_MONITOR@` or the name of a playback monitor.
- **Chosen apps**, on Linux, records up to eight application streams at once.
- **Audio tracks** can be **Mixed**, **Separate** or **Mixed + separate**. The last one puts the combined track first, so ordinary players still play everything.
- **Microphone volume** changes only the recording, not your system's microphone level.

</details>

## Development

Running the full test suite requires `ffmpeg` (with `libx264`) and `ffprobe` on `PATH`, plus the Linux build packages listed above.

```sh
cargo fmt --all -- --check
cargo check --workspace
cargo clippy --workspace --all-targets -- -D warnings
cargo test --workspace
```

Workspace layout:

- `crates/client` — desktop interface, recorder, Studio editor, Smart Export, tray, and global shortcuts
- `crates/shared` — frame pacing, frame gate, and Windows capture helpers
- `crates/server` — unused scaffold

The interface uses the [Rubik](https://github.com/googlefonts/rubik) font under the SIL Open Font License, included in `crates/client/assets/fonts`.

Tests marked `ignored` need a private PipeWire setup (`LITH_ISOLATED_PIPEWIRE=1`) or run for a minute, for example:

```sh
LITH_TEST_ENCODER=VAAPI cargo test --release -p lith-client sustains_1080p60 -- --ignored --nocapture
```

Changes are listed in the [changelog](CHANGELOG.md).

## Contributing

Please open an issue before you write a larger change. Outside code needs a contributor agreement that also lets the maintainer offer Lith under other licences. That agreement is not written yet, so ask first.

## Licence

Lith is free software under the [GNU General Public License](LICENSE), version 3 or later. You may use, share and change it. If you distribute it or a program based on it, you must do so under the same licence and provide the source code. It comes without any warranty.

Copyright © 2026 Ari ([ariisadev](https://github.com/ariisadev)). The Rubik font has its own licence, the [SIL Open Font License](crates/client/assets/fonts/OFL.txt). FFmpeg is a separate program with its own licence. The Windows package brings a copy along.
