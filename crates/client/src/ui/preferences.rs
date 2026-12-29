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

    pub fn theme(&self, system_dark: bool) -> Theme {
        let dark = match self.mode.as_str() {
            "Dark" => true,
            "Light" => false,
            _ => system_dark,
        };
        let color = |dark_hex: u32, light_hex: u32| {
            let [_, r, g, b] = (if dark { dark_hex } else { light_hex }).to_be_bytes();
            Color::from_rgb8(r, g, b)
        };
        let accent = match self.accent.as_str() {
            "Blue" => color(0x8fb3ea, 0x2f62b5),
            "Teal" => color(0x7cc4bd, 0x17756f),
            _ => color(0xc6b5ed, 0x6b55b0),
        };
        let palette = Palette {
            background: color(0x18181b, 0xf7f6fa),
            text: color(0xeeeae4, 0x232030),
            primary: accent,
            success: color(0x91c8a4, 0x2a7548),
            warning: color(0xe0c08a, 0x8a5a10),
            danger: color(0xe58a8a, 0xb3363e),
        };
        Theme::custom_with_fn("Lith", palette, |palette| {
            let mut extended = Extended::generate(palette);
            let pair = |color| Pair::new(color, palette.text);
            let surface = pair(color(0x202024, 0xffffff));
            extended.background = Background {
                base: pair(palette.background),
                weakest: surface,
                weaker: surface,
                weak: surface,
                neutral: pair(color(0x2c2935, 0xe9e5f5)),
                strong: pair(color(0x303036, 0xdddae3)),
                stronger: pair(color(0x39353f, 0xd5d0e0)),
                strongest: pair(color(0x48454e, 0xb4afbf)),
            };
            let on_accent = color(0x211c2b, 0xffffff);
            extended.primary.base = Pair::new(accent, on_accent);
            extended.danger.base = Pair::new(palette.danger, on_accent);
            // The secondary color is the muted text color.
            extended.secondary.base = Pair::new(color(0x929098, 0x67646f), palette.background);
            extended
        })
    }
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
