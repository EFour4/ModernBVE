use super::*;

/// Pre-master, pre-microphone levels. Accumulate one second of actual
/// samples so a short inverter transition is not lost between log entries.
#[derive(Default)]
pub(super) struct Levels {
    motor: f64,
    mix: f64,
    frames: u32,
    pub(super) last_motor_rms: f64,
}
impl Levels {
    pub(super) fn observe(
        &mut self,
        motor: &[[f32; 2]; BLOCK],
        mix: &[[f32; 2]; BLOCK],
        speed: f64,
        muted: bool,
        interior: bool,
    ) {
        let energy = |block: &[[f32; 2]; BLOCK]| {
            block
                .iter()
                .flatten()
                .map(|&v| f64::from(v).powi(2))
                .sum::<f64>()
        };
        self.motor += energy(motor);
        self.mix += energy(mix);
        self.frames += BLOCK as u32;
        if self.frames >= RATE {
            let rms = |v: f64| (v / (2. * f64::from(self.frames))).sqrt();
            self.last_motor_rms = rms(self.motor);
            crate::debug::event(
                crate::debug::Level::Debug,
                "audio",
                "Traction and full mix before master volume",
                serde_json::json!({"motor_rms":self.last_motor_rms,"mix_rms":rms(self.mix),"kmh":speed*3.6,"muted":muted,"interior":interior}),
            );
            self.motor = 0.;
            self.mix = 0.;
            self.frames = 0;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn bve4_only_uses_explicit_motor_files() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = folder.path();
        fs::create_dir(root.join("sound"))?;
        let wav = include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav");
        for id in [0, 5, 6, 7] {
            fs::write(root.join(format!("sound/Motor{id}.wav")), wav)?;
        }
        fs::write(
            root.join("sound.cfg"),
            "Version 1.0\n[Motor]\n0 = sound\\Motor0.wav\n6 = sound\\other.wav\n",
        )?;
        let scene = Soundscape::new(Some(root))?;
        assert!(scene.clips.contains_key(&Sound::Motor(0)));
        for id in [5, 6, 7] {
            assert!(!scene.clips.contains_key(&Sound::Motor(id)));
        }
        // With no sound.cfg the separate BVE2 loader should discover Motor5.
        let legacy = tempfile::tempdir()?;
        fs::write(legacy.path().join("Motor5.wav"), wav)?;
        assert!(
            Soundscape::new(Some(legacy.path()))?
                .clips
                .contains_key(&Sound::Motor(5))
        );
        Ok(())
    }

    #[test]
    fn sound_cfg_noise_and_shoe_are_decoded_and_audible_at_rest_with_power_off() -> Result<()> {
        let folder = tempfile::tempdir()?;
        let root = folder.path();
        fs::write(
            root.join("hum.wav"),
            include_bytes!("../../../openbve-audio/tests/fixtures/tone.wav"),
        )?;
        fs::write(
            root.join("sound.cfg"),
            "Version 1.0\n[Others]\nNoise = hum.wav\nShoe = hum.wav\n[Switch]\n0 = hum.wav\n",
        )?;
        let mut scene = Soundscape::new(Some(root))?;
        assert!(scene.clips.contains_key(&Sound::Shoe));
        assert!(scene.clips.contains_key(&Sound::Joint(0)));
        let route = crate::demo_route()?;
        let train = Train::new(crate::demo_train()?, 400., 0.)?;
        let ear = route.track.follow(TrackDistance(400.), false)?.position.0;
        scene.set_interior(true);
        scene.tick(&train, &route, ear)?;
        assert!(scene.peak > 0.);
        scene.reset_announcements();
        assert_eq!(scene.mixer.voices(), 0);
        Ok(())
    }
}
