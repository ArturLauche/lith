# Changelog

## Unreleased

### Added

- New interface with a sidebar, clip grid, favorites, game pages and diagnostics.
- Continuous recording beside the replay buffer, recovered on the next start after a crash.
- Diagnostics for capture size, encoder, frame counts, buffer use, free storage and recent notices.
- RGBx and RGBA screen capture, and a remembered screen choice on Linux.

### Changed

- Saving a replay waits for the moment you pressed save instead of dropping the last seconds.
- VAAPI converts colour on the GPU. FFmpeg's CPU use at 1080p60 fell from 73% to 20% of one Ryzen 5 5600 core.
- An encoder crash, long stall or resolution change starts a new encoder and recording continues.
- Audio sources reconnect after a device or audio server restart.
- The replay buffer moves to disk when runtime memory is too small for it.

### Fixed

- Games running through Proton were not detected.
- Recording lost nearly all audio with FFmpeg 9, and microphones failed to open.
- Desktop audio played ahead of video by the encoder's startup time.
- Microphone and per-application audio had regular dropouts.
- HD clips showed shifted colours.
- 60 FPS capture of a 60 Hz display repeated frames.
- Mixing halved the volume of each source.
- Studio previews stopped when background audio ended early.
