use crate::desktop::Behavior;
use crate::recorder::Settings;
use iced::theme::palette::{Background, Extended, Pair};
use iced::{Color, Theme, theme::Palette};
use serde::{Deserialize, Serialize};
use std::fs::{self, OpenOptions};
use std::io::Write;
#[cfg(unix)]
use std::os::unix::fs::OpenOptionsExt;
use std::path::PathBuf;

#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(default)]
pub struct Preferences {
    pub settings: Settings,
    pub mode: String,
    pub accent: String,
    pub export_presets: Vec<String>,
    pub auto_game_detection: bool,
    pub behavior: Behavior,
    /// Keeps the recording light steady instead of blinking.
    pub reduce_motion: bool,
}

impl Default for Preferences {
    fn default() -> Self {
        Self {
            settings: Settings::default(),
            mode: "System".into(),
            accent: "Lavender".into(),
            export_presets: ["8", "10", "25"].map(String::from).to_vec(),
            auto_game_detection: false,
            behavior: Behavior::default(),
            reduce_motion: false,
        }
    }
}

impl Preferences {
    pub fn validate(&self) -> Result<(), String> {
        self.settings.validate().map_err(|e| e.to_string())?;
        if !matches!(self.mode.as_str(), "System" | "Dark" | "Light")
            || !matches!(self.accent.as_str(), "Lavender" | "Blue" | "Teal")
        {
            return Err("Invalid appearance settings".into());
        }
        if !(1..=8).contains(&self.export_presets.len())
            || self
                .export_presets
                .iter()
                .any(|value| crate::smart_export::target_bytes(value).is_err())
        {
            return Err("Set 1–8 export presets between 0.01 and 10000 MB".into());
        }
        Ok(())
    }
}

pub fn theme(mode: &str, accent: &str, system_dark: bool) -> Theme {
    let dark = match mode {
        "Dark" => true,
        "Light" => false,
        _ => system_dark,
    };
    let color = |dark_hex: u32, light_hex: u32| {
        let [_, r, g, b] = (if dark { dark_hex } else { light_hex }).to_be_bytes();
        Color::from_rgb8(r, g, b)
    };
    let pair = |background, text| Pair::new(background, text);
    // The accent on this theme's surfaces, and the same accent for the panel that inverts them.
    let ((dark_accent, dark_text), (light_accent, light_text)) = match accent {
        "Blue" => ((0xa9c8ff, 0x0e2c55), (0x2f5fb0, 0xffffff)),
        "Teal" => ((0x8fdcd3, 0x063733), (0x14706a, 0xffffff)),
        _ => ((0xcdbbff, 0x2a1659), (0x6848b8, 0xffffff)),
    };
    let palette = Palette {
        background: color(0x242321, 0xfbf8f1),
        text: color(0xf4eee1, 0x2a2826),
        primary: color(dark_accent, light_accent),
        success: color(0x9fdcb9, 0x24744c),
        warning: color(0xffcb7d, 0x8a5300),
        danger: color(0xffa3a3, 0xb42f3f),
    };
    Theme::custom_with_fn("Lith", palette, move |palette| {
        let mut extended = Extended::generate(palette);
        let tone = |dark, light| pair(color(dark, light), palette.text);
        // Greys with ivory on them, or ivory with greys around it: the window's backdrop, the
        // page, raised containers, controls and outlines.
        extended.background = Background {
            base: tone(0x242321, 0xfbf8f1),
            weakest: tone(0x181716, 0xd9d6cf),
            weaker: tone(0x181716, 0xd9d6cf),
            weak: tone(0x2f2d2b, 0xf1ede3),
            neutral: tone(0x3a3835, 0xe7e2d7),
            strong: tone(0x474440, 0xdcd6ca),
            stronger: tone(0x57534e, 0xcbc4b7),
            strongest: tone(0x87817a, 0x857e73),
        };
        extended.primary.base = pair(palette.primary, color(dark_text, light_text));
        // Ivory on grey and graphite on ivory, with the accent that is readable there.
        extended.primary.weak = pair(color(0xf0e9da, 0x353330), color(0x2a2826, 0xf6f0e3));
        extended.primary.strong = pair(
            color(light_accent, dark_accent),
            color(light_text, dark_text),
        );
        extended.danger.base = pair(palette.danger, color(0x4a1018, 0xffffff));
        // The secondary color is the muted text color.
        extended.secondary.base = pair(color(0xb7b0a4, 0x635e57), palette.background);
        extended
    })
}

fn path() -> Result<PathBuf, String> {
    #[cfg(unix)]
    let base = std::env::var_os("XDG_CONFIG_HOME")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .or_else(|| std::env::var_os("HOME").map(|p| PathBuf::from(p).join(".config")))
        .ok_or("No configuration directory available")?;
    #[cfg(windows)]
    let base = std::env::var_os("APPDATA")
        .map(PathBuf::from)
        .filter(|p| p.is_absolute())
        .ok_or("APPDATA is unavailable")?;
    Ok(base
        .join(if cfg!(windows) { "Lith" } else { "lith" })
        .join("settings.toml"))
}

pub fn load() -> Result<Preferences, String> {
    let path = path()?;
    let data = match fs::read_to_string(path) {
        Ok(data) => data,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Preferences::default()),
        Err(e) => return Err(e.to_string()),
    };
    parse(&data)
}

fn parse(data: &str) -> Result<Preferences, String> {
    let mut prefs: Preferences = toml::from_str(data).map_err(|e| e.to_string())?;
    prefs.settings.microphone.volume = prefs.settings.microphone.volume.min(100);
    prefs.validate()?;
    Ok(prefs)
}

pub fn save(prefs: &Preferences) -> Result<(), String> {
    prefs.validate()?;
    let data = toml::to_string_pretty(prefs).map_err(|e| e.to_string())?;
    let path = path()?;
    let dir = path.parent().ok_or("Invalid configuration path")?;
    fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let nonce = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_err(|e| e.to_string())?
        .as_nanos();
    let temp = dir.join(format!(".settings-{}-{nonce}.tmp", std::process::id()));
    let mut options = OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    options.mode(0o600);
    let mut file = options.open(&temp).map_err(|e| e.to_string())?;
    let result = (|| {
        file.write_all(data.as_bytes())?;
        file.sync_all()?;
        drop(file);
        fs::rename(&temp, &path)
    })();
    let _ = fs::remove_file(temp);
    result.map_err(|e| e.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn preferences_round_trip_and_validate() {
        let mut prefs = Preferences::default();
        prefs.settings.microphone.source = "usb-mic-1".into();
        prefs.settings.audio_tracks = crate::recorder::AudioTrackMode::Separate;
        prefs.behavior.start_at_login = true;
        let data = toml::to_string(&prefs).unwrap();
        let mut loaded: Preferences = toml::from_str(&data).unwrap();
        assert!(loaded.validate().is_ok());
        assert_eq!(loaded.settings.microphone.source, "usb-mic-1");
        assert_eq!(
            loaded.settings.audio_tracks,
            crate::recorder::AudioTrackMode::Separate
        );
        assert_eq!(loaded.behavior, prefs.behavior);
        loaded.settings.filename_prefix = "../bad".into();
        assert!(loaded.validate().is_err());
    }

    #[test]
    fn clamps_invalid_microphone_gain_when_loading() {
        let mut prefs = Preferences::default();
        prefs.settings.microphone.volume = 255;
        let loaded = parse(&toml::to_string(&prefs).unwrap()).unwrap();
        assert_eq!(loaded.settings.microphone.volume, 100);
    }
}
