//! Short sounds that answer a hotkey, for when the pill on the screen cannot be seen.

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Sound {
    Start,
    Stop,
    Clip,
    Marker,
}

impl Sound {
    fn wav(self) -> &'static [u8] {
        match self {
            Self::Start => include_bytes!("../../../assets/sounds/start.wav"),
            Self::Stop => include_bytes!("../../../assets/sounds/stop.wav"),
            Self::Clip => include_bytes!("../../../assets/sounds/clip.wav"),
            Self::Marker => include_bytes!("../../../assets/sounds/marker.wav"),
        }
    }

    /// Returns at once. A new sound cuts off the one before.
    #[cfg(target_os = "windows")]
    pub fn play(self) {
        use windows::core::PCWSTR;
        use windows::Win32::Media::Audio::{PlaySoundW, SND_ASYNC, SND_MEMORY, SND_NODEFAULT};
        unsafe {
            let _ = PlaySoundW(
                PCWSTR(self.wav().as_ptr().cast()),
                None,
                SND_MEMORY | SND_ASYNC | SND_NODEFAULT,
            );
        }
    }

    /// The players there only take files, so the sound is written once.
    #[cfg(not(target_os = "windows"))]
    pub fn play(self) {
        let dir = zergvod_core::persistent_data_dir()
            .join("cache")
            .join("sounds");
        let file = dir.join(format!("{self:?}.wav").to_lowercase());
        std::thread::spawn(move || {
            if !file.exists() {
                let _ = std::fs::create_dir_all(&dir);
                let _ = std::fs::write(&file, self.wav());
            }
            let player = if cfg!(target_os = "macos") {
                "afplay"
            } else {
                "paplay"
            };
            let _ = std::process::Command::new(player).arg(&file).status();
        });
    }
}

#[cfg(test)]
mod tests {
    use super::Sound;

    #[test]
    fn every_sound_is_a_wave_file() {
        for sound in [Sound::Start, Sound::Stop, Sound::Clip, Sound::Marker] {
            let wav = sound.wav();
            assert_eq!((&wav[..4], &wav[8..12]), (&b"RIFF"[..], &b"WAVE"[..]));
        }
    }
}
