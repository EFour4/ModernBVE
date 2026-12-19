use super::*;
use openbve_formats::train::{Consist, MotorTables, TrainDat};

/// BVE4 normally uses only [Motor] entries. For incomplete legacy banks,
/// recognize BVE2's MotorN.wav convention beside a matching explicit file.
/// Never override a configured name or fill a -1 (silence) row.
fn missing_paths(
    cfg: &openbve_formats::cab::SoundBank,
    tables: &MotorTables,
) -> Vec<(i32, String)> {
    use std::collections::BTreeSet;
    let Some(files) = cfg.files.get(&SoundGroup::Motor) else {
        return Vec::new();
    };
    let roots = files
        .iter()
        .filter_map(|(key, value)| {
            let index = key.parse::<i32>().ok()?;
            let start = value.rfind(['/', '\\']).map_or(0, |i| i + 1);
            value[start..]
                .eq_ignore_ascii_case(&format!("Motor{index}.wav"))
                .then_some(&value[..start])
        })
        .collect::<BTreeSet<_>>();
    let Some(&prefix) = roots.first().filter(|_| roots.len() == 1) else {
        return Vec::new();
    };
    let used = [&tables.p1, &tables.p2, &tables.b1, &tables.b2]
        .into_iter()
        .flatten()
        .map(|e| e.index)
        .filter(|&idx| idx >= 0)
        .collect::<BTreeSet<_>>();
    used.into_iter()
        .filter(|idx| !files.contains_key(&idx.to_string()))
        .map(|idx| (idx, format!("{prefix}Motor{idx}.wav")))
        .collect()
}

/// The nearest traction source can be a whole carriage behind a trailer
/// cab. Trim quiet recordings once at load. Preserve the authored relative
/// gain curve throughout each clip, with no per-frame loudness pumping.
fn trailer_tables(bank: &SoundBank, tables: &MotorTables) -> MotorTables {
    let gains = bank
        .iter()
        .filter_map(|(key, clip)| {
            let Sound::Motor(id) = key else { return None };
            let mut energy = 0.;
            let mut peak = 0f32;
            for &sample in clip.samples() {
                peak = peak.max(sample.abs());
                energy += f64::from(sample).powi(2);
            }
            let rms = (energy / clip.samples().len() as f64).sqrt() as f32;
            // Aim for -20 dBFS RMS, capping the lift at 12 dB and leaving
            // 6 dB peak headroom before spatialization and table gain.
            let gain = if rms > 0. {
                (0.1 / rms).min(0.5 / peak).clamp(1., 4.)
            } else {
                1.
            };
            Some((*id, gain))
        })
        .collect::<BTreeMap<_, _>>();
    let mut out = tables.clone();
    for entry in [&mut out.p1, &mut out.p2, &mut out.b1, &mut out.b2]
        .into_iter()
        .flatten()
    {
        if let Some(trim) = gains.get(&entry.index) {
            entry.gain *= trim;
        }
    }
    out
}

impl Soundscape {
    pub(super) fn prepare_motors(
        &mut self,
        cfg: &openbve_formats::cab::SoundBank,
        vfs: &AssetVfs,
        spec: &TrainDat,
        consist: &Consist,
        compatibility: bool,
    ) {
        if compatibility && !cfg.bve2 {
            for (id, name) in missing_paths(cfg, &spec.motor) {
                if self.clips.contains_key(&Sound::Motor(id)) {
                    continue;
                }
                let load = || -> Result<Option<Clip>> {
                    let path = vfs.file(Path::new("."), &name)?.0;
                    if !path.is_file() {
                        return Ok(None);
                    }
                    Ok(Some(Clip::decode(fs::read(path)?)?))
                };
                match load() {
                    Ok(Some(clip)) => {
                        self.clips.insert(Sound::Motor(id), clip);
                        self.report
                            .warnings
                            .push(format!("Motor {id} missing from sound.cfg, using {name}"));
                    }
                    Ok(None) => {}
                    Err(e) => self
                        .report
                        .warnings
                        .push(format!("Motor {id} fallback {name}: {e}")),
                }
            }
        }
        if consist.cars.get(spec.cab.car.0).is_some_and(|c| !c.motor) {
            self.cab_motor = Some(trailer_tables(&self.clips, &spec.motor));
        }
    }
}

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
    use openbve_formats::train::MotorEntry;

    #[test]
    fn conventional_motor_files_fill_only_unassigned_referenced_slots() -> Result<()> {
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
        let mut spec = crate::demo_train()?;
        let row = |index| MotorEntry {
            index,
            ..MotorEntry::default()
        };
        spec.motor = MotorTables {
            p1: vec![row(0), row(-1)],
            p2: vec![],
            b1: vec![row(5)],
            b2: vec![row(6)],
        };
        let consist = spec.consist()?;
        let load = |compat| Soundscape::load(Some(root), Some((&spec, &consist)), compat);
        let strict = load(false)?;
        assert!(strict.clips.contains_key(&Sound::Motor(0)));
        assert!(!strict.clips.contains_key(&Sound::Motor(5)));
        let scene = load(true)?;
        assert!(scene.clips.contains_key(&Sound::Motor(5)));
        assert!(!scene.clips.contains_key(&Sound::Motor(6)));
        assert!(!scene.clips.contains_key(&Sound::Motor(7)));
        assert!(openbve_audio::motors(&spec.motor, 1., 1., 1.)[0].is_none());
        Ok(())
    }

    #[test]
    fn trailer_cab_lifts_quiet_recordings_without_changing_pitch_or_silence() -> Result<()> {
        let row = |index, gain| MotorEntry {
            index,
            pitch: 1.25,
            gain,
        };
        let tables = MotorTables {
            p1: vec![row(1, 0.5), row(1, 0.), row(-1, 1.)],
            p2: vec![],
            b1: vec![row(2, 0.7)],
            b2: vec![],
        };
        let clips = SoundBank::from([
            (Sound::Motor(1), Clip::mono(48000, vec![0.02, -0.02])?),
            (Sound::Motor(2), Clip::mono(48000, vec![0.8, -0.8])?),
        ]);
        let cab = trailer_tables(&clips, &tables);
        assert_eq!(cab.p1[0], row(1, 2.));
        assert_eq!(cab.p1[1..], tables.p1[1..]);
        assert_eq!(cab.b1, tables.b1);
        assert_eq!(tables.p1[0].gain, 0.5);
        Ok(())
    }
}
