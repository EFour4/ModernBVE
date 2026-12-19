use glam::DVec3;
use openbve_audio::*;
use openbve_formats::train::{MotorEntry, MotorTables};
use std::path::Path;

fn fixture(ext: &str) -> Result<Vec<u8>, AudioError> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures")
        .join(format!("tone.{ext}"));
    Ok(std::fs::read(path)?)
}

// 100 ms stereo 500 Hz sine at 16 kHz, peaks 8000 and 6000 in signed PCM.
// ffmpeg -i tone.wav -metadata_header_padding 0 tone.flac
// ffmpeg -i tone.wav -c:a libvorbis tone.ogg
#[test]
fn stereo_decoders_agree_on_waveform() -> Result<(), AudioError> {
    for (ext, tolerance) in [("wav", 0.0001), ("flac", 0.0001), ("ogg", 0.02)] {
        let clip = Clip::decode(fixture(ext)?)?;
        assert_eq!(clip.rate(), 16000);
        assert_eq!(clip.samples().len(), 1600, "{ext}");
        for (i, sample) in clip.samples().iter().enumerate() {
            let expected = 7000. / 32768. * (std::f32::consts::PI * i as f32 / 16.).sin();
            assert!(
                (sample - expected).abs() < tolerance,
                "{ext} {i}: {sample} vs {expected}"
            );
        }
    }
    Ok(())
}

#[test]
fn silent_and_opposite_phase_channels_preserve_audible_source() -> Result<(), AudioError> {
    let mut data = fixture("wav")?;
    for right in [0i16, -16384] {
        for frame in data[44..].as_chunks_mut::<4>().0 {
            frame[..2].copy_from_slice(&16384i16.to_le_bytes());
            frame[2..].copy_from_slice(&right.to_le_bytes());
        }
        let clip = Clip::decode(data.clone())?;
        assert!(clip.samples().iter().all(|&s| s == 0.5));
    }
    data[44..].fill(0);
    assert!(Clip::decode(data)?.samples().iter().all(|&s| s == 0.));
    Ok(())
}

#[test]
fn ms_adpcm_predictor_and_adaptation() -> Result<(), AudioError> {
    // One mono block with a single-tap predictor and two packed error pairs.
    let mut wav = b"RIFF\x50\0\0\0WAVEfmt \x32\0\0\0".to_vec();
    for word in [2u16, 1, 8000, 0, 12000, 0, 9, 4, 32, 6, 7, 256, 0] {
        wav.extend(word.to_le_bytes());
    }
    wav.extend([0; 24]);
    wav.extend(b"data\x09\0\0\0");
    wav.extend([0, 16, 0, 200, 0, 100, 0, 0x1f, 0x6a, 0]);
    let clip = Clip::decode(wav)?;
    assert_eq!(
        clip.samples(),
        [100., 200., 216., 200., 296., 104.].map(|x| x / 32768.)
    );
    Ok(())
}

#[test]
fn invalid_data_returns_errors() -> Result<(), AudioError> {
    for ext in ["wav", "flac", "ogg"] {
        let data = fixture(ext)?;
        for end in [0, 3, 12, 32, 64] {
            assert!(Clip::decode(data[..end].to_vec()).is_err());
        }
    }
    let mut bad = fixture("flac")?;
    bad[500] ^= 1;
    assert!(Clip::decode(bad).is_err());
    Ok(())
}

#[test]
fn doppler_resampling_and_distance_gain() -> Result<(), AudioError> {
    let clip = Clip::mono(8000, vec![0., 0.25, 0.5, 0.75])?;
    let mut mixer = Mixer::new(16000)?;
    let emitter = Emitter {
        position: DVec3::X * 4.,
        velocity: DVec3::NEG_X * 171.5,
        radius: 2.,
    };
    mixer.play(clip, emitter, Playback::default(), false);
    let mut out = [[0.; 2]; 6];
    mixer.render(Listener::default(), &mut out);
    // 2x approaching Doppler cancels 2:1 rate conversion. At 2 radii gain = 0.5.
    assert_eq!(
        out,
        [
            [0., 0.],
            [0., 0.125],
            [0., 0.25],
            [0., 0.375],
            [0., 0.],
            [0., 0.]
        ]
    );
    assert_eq!(mixer.voices(), 0);
    Ok(())
}

#[test]
fn moving_listener_and_loop_wrap() -> Result<(), AudioError> {
    let mut mixer = Mixer::new(8000)?;
    let emitter = Emitter {
        position: DVec3::NEG_Y,
        velocity: DVec3::ZERO,
        radius: 1.,
    };
    mixer.play(
        Clip::mono(8000, vec![0., 1.])?,
        emitter,
        Playback::default(),
        true,
    );
    let mut out = [[0.; 2]; 5];
    mixer.render(
        Listener {
            right: DVec3::Y,
            velocity: DVec3::Y * 171.5,
            ..Listener::default()
        },
        &mut out,
    );
    // 1 radius, half rate, linear interpolation across both edges.
    assert_eq!(
        out,
        [
            [0., 0.],
            [0.40625, 0.],
            [0.8125, 0.],
            [0.40625, 0.],
            [0., 0.]
        ]
    );
    Ok(())
}

#[test]
fn tunable_tunnel_impulse_tail_survives_chunking() -> Result<(), AudioError> {
    let mut mixer = Mixer::new(8000)?;
    mixer.set_tunnel(Some(Tunnel {
        delay_seconds: 0.01,
        feedback: 0.5,
        wet: 0.4,
        damping: 0.0,
    }))?;
    mixer.play(
        Clip::mono(8000, vec![1.])?,
        Emitter::default(),
        Playback::default(),
        false,
    );
    let mut out = [[0.; 2]; 161];
    for chunk in out.chunks_mut(23) {
        mixer.render(Listener::default(), chunk);
    }
    assert!(out[1..80].iter().all(|x| *x == [0., 0.]));
    // Two all-pass diffusion stages each pass -0.5 of the direct tap.
    assert!((out[80][0] / out[0][0] - 0.1).abs() < 1e-6);
    assert!(out[81..160].iter().filter(|x| x[0] != 0.).count() > 8);
    assert!(out[81..160].iter().any(|x| x[0] != x[1]));
    Ok(())
}

#[test]
fn tunnel_feedback_is_stable_and_block_independent() -> Result<(), AudioError> {
    let render = |size| -> Result<Vec<[f32; 2]>, AudioError> {
        let mut mixer = Mixer::new(8000)?;
        let params = Tunnel {
            delay_seconds: 0.012,
            feedback: 0.6,
            wet: 0.7,
            damping: 0.25,
        };
        assert!(
            mixer
                .set_tunnel(Some(Tunnel {
                    feedback: 1.,
                    ..params
                }))
                .is_err()
        );
        mixer.set_tunnel(Some(params))?;
        mixer.play(
            Clip::mono(8000, vec![1.])?,
            Emitter::default(),
            Playback::default(),
            false,
        );
        let mut out = vec![[0.; 2]; 4096];
        for block in out.chunks_mut(size) {
            mixer.render(Listener::default(), block);
        }
        Ok(out)
    };
    let out = render(4096)?;
    assert_eq!(out, render(37)?);
    let energy = |frames: &[[f32; 2]]| frames.iter().flatten().map(|v| v * v).sum::<f32>();
    assert!(energy(&out[96..1024]) > 0.1);
    assert!(energy(&out[3072..]) < 1e-8);
    Ok(())
}

#[test]
fn axle_crossfades_flange_and_joint() {
    let mut car = CarAudio::default();
    let state = CarSoundState {
        speed: -10.,
        front: AxleSound {
            run: 1,
            flange: 2,
            side_dot: 0.01,
            cant_error: 0.1,
        },
        ..CarSoundState::default()
    };
    car.advance(state, 0.25);
    assert_eq!(
        car.run(1),
        Playback {
            pitch: 0.4,
            gain: 0.75
        }
    );
    let flange = car.flange(2);
    assert_eq!(flange.pitch, 0.25);
    assert!((flange.gain - 0.05125).abs() < 1e-8);
    car.advance(
        CarSoundState {
            speed: 1.,
            ..CarSoundState::default()
        },
        0.125,
    );
    assert_eq!(car.run(1).gain, 0.36 * 0.375);
    assert_eq!(joint(2.5), None);
    assert_eq!(
        joint(-5.),
        Some(Playback {
            pitch: 0.4,
            gain: 0.8
        })
    );
}

#[test]
fn motor_tables_round_ties_to_even_and_scale() {
    let row = MotorEntry {
        index: 4,
        pitch: 0.5,
        gain: 0.25,
    };
    let tables = MotorTables {
        p1: vec![
            row,
            MotorEntry {
                pitch: 1.5,
                gain: 0.75,
                ..row
            },
        ],
        p2: vec![],
        b1: vec![],
        b2: vec![row],
    };
    assert_eq!(
        motors(&tables, -0.5 / 18., 1., 16.),
        [
            Some((
                4,
                Playback {
                    pitch: 0.5,
                    gain: 0.125
                }
            )),
            None
        ]
    );
    assert_eq!(
        motors(&tables, 100., -1., 1.),
        [
            None,
            Some((
                4,
                Playback {
                    pitch: 0.5,
                    gain: 0.25
                }
            ))
        ]
    );
    assert_eq!(motors(&tables, 100., 0., 1.), [None, None]);
}

#[test]
fn car_drives_looping_and_transient_voices() -> Result<(), AudioError> {
    let mut mixer = Mixer::new(8000)?;
    let mut car = CarAudio::default();
    let mut bank = SoundBank::default();
    let clip = Clip::mono(8000, vec![1.; 4])?;
    for key in [
        Sound::Run(0),
        Sound::Flange(0),
        Sound::Joint(0),
        Sound::Motor(3),
    ] {
        bank.insert(key, clip.clone());
    }
    let tables = MotorTables {
        p1: vec![MotorEntry {
            index: 3,
            ..MotorEntry::default()
        }],
        p2: vec![],
        b1: vec![],
        b2: vec![],
    };
    let state = CarSoundState {
        speed: 25.,
        wheel_speed: 25.,
        acceleration: 1.,
        max_acceleration: 1.,
        front: AxleSound {
            side_dot: 0.3,
            ..AxleSound::default()
        },
        ..CarSoundState::default()
    };
    car.update(&mut mixer, &bank, &tables, state, 1.);
    car.play_joint(&mut mixer, &bank, None);
    assert_eq!(mixer.voices(), 4);
    let mut frames = [[0.; 2]; 8];
    mixer.render(Listener::default(), &mut frames);
    assert!(frames[0][0] > frames[7][0] && frames[7][0] > 0.);
    assert_eq!(mixer.voices(), 3);
    car.update(&mut mixer, &bank, &tables, CarSoundState::default(), 1.);
    assert_eq!(mixer.voices(), 0);
    Ok(())
}

#[test]
fn live_voice_limit_keeps_loop_phase_and_expires_virtual_one_shots() -> Result<(), AudioError> {
    let mut mixer = Mixer::new(8000)?;
    let near = Emitter::default();
    let quiet = Playback {
        gain: 0.25,
        ..Default::default()
    };
    mixer.play(
        Clip::mono(8000, vec![0.; 4])?,
        near,
        Playback::default(),
        true,
    );
    let loop_id = mixer.play(Clip::mono(8000, vec![0., 0., 1., 0.])?, near, quiet, true);
    let once = mixer.play(Clip::mono(8000, vec![1.; 2])?, near, quiet, false);
    mixer.set_voice_limit(1);
    let mut out = [[0.; 2]; 2];
    mixer.render(Listener::default(), &mut out);
    assert_eq!(out, [[0.; 2]; 2]);
    assert!(!mixer.is_playing(once));
    assert!(mixer.is_playing(loop_id));
    mixer.set_voice_limit(2);
    mixer.render(Listener::default(), &mut out);
    assert!(out[0][0] > 0.1 && out[1][0] == 0.);
    Ok(())
}

#[test]
fn voice_pressure_ranks_motors_by_attenuated_gain_like_other_sources() -> Result<(), AudioError> {
    let mut mixer = Mixer::new(8000)?;
    mixer.set_voice_limit(16);
    let near = Emitter {
        radius: 10.,
        ..Emitter::default()
    };
    // Run and ATS loops have high nominal gain even during silent portions.
    for _ in 0..32 {
        mixer.play(Clip::mono(8000, vec![0.])?, near, Playback::default(), true);
    }
    let row = MotorEntry {
        index: 0,
        pitch: 1.,
        gain: 1.,
    };
    let tables = MotorTables {
        p1: vec![row],
        p2: vec![MotorEntry { index: 1, ..row }],
        b1: vec![],
        b2: vec![],
    };
    let bank = SoundBank::from([
        (Sound::Motor(0), Clip::mono(8000, vec![0.4, 0.])?),
        (Sound::Motor(1), Clip::mono(8000, vec![0., 0.2])?),
    ]);
    let mut car = CarAudio::default();
    let mut state = CarSoundState {
        emitter: Emitter {
            position: DVec3::Z * 38.,
            ..near
        },
        acceleration: 1.,
        max_acceleration: 1.,
        wheel_speed: 10.,
        ..CarSoundState::default()
    };
    let mut out = [[0.; 2]; 2];
    car.update(&mut mixer, &bank, &tables, state, 1. / 120.);
    let mut motor = [[0.; 2]; 2];
    mixer.render_with_motors(Listener::default(), &mut out, &mut motor);
    // Sounds.Update.cs ranks by distance-adjusted gain before panning.
    assert_eq!(motor, [[0.; 2]; 2]);
    mixer.set_voice_limit(34);
    mixer.render_with_motors(Listener::default(), &mut out, &mut motor);
    assert_eq!(out, motor);
    assert!(out.iter().all(|frame| frame[0] > 0.01));
    state.acceleration = 0.;
    car.update(&mut mixer, &bank, &tables, state, 1. / 120.);
    mixer.render_with_motors(Listener::default(), &mut out, &mut motor);
    assert_eq!(motor, [[0.; 2]; 2]);
    assert_eq!(out, [[0.; 2]; 2]);
    Ok(())
}

#[test]
fn bve4_power_to_brake_restarts_even_when_both_use_the_same_file() -> Result<(), AudioError> {
    let mut mixer = Mixer::new(8000)?;
    let entry = MotorEntry {
        index: 0,
        ..Default::default()
    };
    let tables = MotorTables {
        p1: vec![entry],
        b1: vec![entry],
        p2: vec![],
        b2: vec![],
    };
    let bank = SoundBank::from([(Sound::Motor(0), Clip::mono(8000, vec![1., 0., 0.])?)]);
    let mut car = CarAudio::default();
    let mut frame = [[0.; 2]];
    for (acceleration, expected) in [(1., true), (0.5, false), (-1., true), (0., false)] {
        car.update(
            &mut mixer,
            &bank,
            &tables,
            CarSoundState {
                acceleration,
                ..Default::default()
            },
            0.01,
        );
        mixer.render(Listener::default(), &mut frame);
        assert_eq!(frame[0][0] > 0., expected);
    }
    Ok(())
}

#[test]
fn brake_shoe_follows_cylinder_pressure_speed_and_derailment() {
    // BrakeSystem.cs UpdateBrakeSystem, including its low-speed polynomial.
    for (speed, gain) in [(0., 0.), (-1., 0.404352), (5., 0.5), (22.5, 0.5 / 11.)] {
        let state = CarSoundState {
            speed,
            cylinder_fraction: 0.5,
            ..Default::default()
        };
        assert!((state.shoe().gain - gain).abs() < 1e-9);
        assert_eq!(state.shoe().pitch, 1. + 1. / (speed.abs() + 1.));
        assert_eq!(
            CarSoundState {
                derailed: true,
                ..state
            }
            .shoe()
            .gain,
            0.
        );
    }
}

#[test]
fn equipment_loop_only_runs_on_powered_cars_even_at_rest() -> Result<(), AudioError> {
    let mut mixer = Mixer::new(8000)?;
    let bank = SoundBank::from([(Sound::Noise, Clip::mono(8000, vec![0.25, 0.5])?)]);
    let tables = MotorTables {
        p1: vec![],
        p2: vec![],
        b1: vec![],
        b2: vec![],
    };
    let mut car = CarAudio::default();
    for (powered, level) in [
        (false, 0.),
        (true, 0.25),
        (true, 0.5),
        (true, 0.25),
        (false, 0.),
    ] {
        car.update(
            &mut mixer,
            &bank,
            &tables,
            CarSoundState {
                powered,
                ..Default::default()
            },
            0.01,
        );
        let mut frame = [[0.; 2]];
        mixer.render(Listener::default(), &mut frame);
        assert!((frame[0][0] * 2f32.sqrt() - level).abs() < 1e-6);
    }
    Ok(())
}
