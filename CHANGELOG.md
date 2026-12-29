# Changelog

## Unreleased

### Added

- Lith is licensed under the GNU General Public License, version 3 or later.
- New interface: one panel for the recorder with a line that fills as footage is ready, large clip pictures with actions on hover, game filters, favorites, selecting several clips, and dark and light themes in ivory and grey.
- Studio is a timeline with film, a waveform for each sound track, text, pictures and music. Everything is edited by dragging, saved automatically and can be undone, and exports show their progress.
- Continuous recording beside the replay buffer, recovered on the next start after a crash.
- Diagnostics for capture size, encoder, frame counts, buffer use, free storage and recent notices.
- Tray icon on Linux: closing the window keeps the buffer running, and opening Lith again brings the window back.
- A sound and a notification when a replay is saved or cannot be saved.
- Options to open Lith at login and start the buffer when it opens.
- RGBx and RGBA screen capture, and a remembered screen choice on Linux.

- Alt+F9 turns instant replay on or off from anywhere, and `lith-client toggle` does the same. Both shortcuts work as long as Lith runs, and Settings shows what the desktop really assigned.
- After replay is turned off, its footage can still be saved for a minute. Turning it on again within that time continues the same footage. The time can be changed.
- Every button and switch can be reached with Tab and used with Enter or Space.

- The Windows package brings FFmpeg along, so nothing has to be installed.
- Diagnostics counts gaps in sound, lost blocks and interruptions by the sound device, and shows how long the last save took. `lith-client --check` says which FFmpeg is used and whether it works.

### Changed

- The recorder keeps running if the window crashes.
- Lith redraws its window only when something changes.
- Deleted clips go to the desktop's trash instead of being erased.
- Renaming a clip keeps its Studio edits.
- Saving a replay waits for the moment you pressed save instead of dropping the last seconds.
- VAAPI converts colour on the GPU. FFmpeg's CPU use at 1080p60 fell from 73% to 20% of one Ryzen 5 5600 core.
- An encoder crash, long stall or resolution change starts a new encoder and recording continues.
- Audio sources reconnect after a device or audio server restart.
- The replay buffer moves to disk when runtime memory is too small for it.

### Fixed

- On Windows, recorded sound was torn into short pieces, because blocks were placed by a clock that lags behind.
- Saving a replay could hold up the recording while files were linked, which lost picture and sound on slow or scanned disks.
- Windows no longer opens console windows.
- Studio edits open again after the clip folder was moved, and other videos that moved along are found.
- A missing video no longer keeps a whole Studio project from opening. You can say where the video is now.
- Damaged settings and Studio edits are kept as `.damaged` files instead of being lost, and valid settings still apply.
- Software-encoded recordings had a gap of two frames, two seconds after they started.
- Games running through Proton were not detected.
- Recording lost nearly all audio with FFmpeg 9, and microphones failed to open.
- Desktop audio played ahead of video by the encoder's startup time.
- Microphone and per-application audio had regular dropouts.
- HD clips showed shifted colours.
- 60 FPS capture of a 60 Hz display repeated frames.
- Mixing halved the volume of each source.
- On Windows, a file still held by a crashed encoder ended the recording instead of being cleaned up later.
- Quitting during an export could leave a hidden Lith that kept recording.
- Pressing Enter in the search field could delete a clip.
- One damaged piece no longer blocks recovering the rest of a recording, and recordings that cannot be recovered are reported.
- Opening Lith twice at once could start two copies or crash.
- Studio previews stopped when background audio ended early.
