//! WorldSound.cs and AnimatedWorldObject.StateSound.cs. Pages own immutable
//! prototypes. Voices and script state follow placements across page swaps.
use super::*;
use crate::assets::{Inputs, LoadReport};
use openbve_formats::animated::{
    AnimationInstance, LoadedSound, ObjectBlock, SoundBlock, SoundInstance,
};
use openbve_render::Pose;
use std::{path::PathBuf, sync::Arc};

pub(crate) struct Speaker {
    declaration: SoundBlock,
    clips: Vec<Option<Clip>>,
    state: Option<Box<ObjectBlock>>,
}
impl Speaker {
    // Runs with mesh loading, never on the simulation or output thread.
    pub fn decode(source: &LoadedSound, report: &mut LoadReport) -> Self {
        let clips = source
            .files
            .iter()
            .map(|path| {
                let path = &path.as_ref()?.0;
                let read = || -> Result<Clip> { Ok(Clip::decode(fs::read(path)?)?) };
                match read() {
                    Ok(clip) => Some(clip),
                    Err(error) => {
                        report.warnings.push(format!("{}: {error}", path.display()));
                        None
                    }
                }
            })
            .collect();
        Self {
            declaration: *source.declaration.clone(),
            clips,
            state: source.object.as_ref().map(|s| s.declaration.clone()),
        }
    }
}

pub(crate) struct Placement {
    z: f64,
    pose: Pose,
    file: PathBuf,
    index: usize,
    speaker: Arc<Speaker>,
}
impl Placement {
    pub fn new(z: f64, pose: Pose, path: &Path, index: usize, speaker: &Arc<Speaker>) -> Self {
        Self {
            z,
            pose,
            file: path.to_owned(),
            index,
            speaker: Arc::clone(speaker),
        }
    }
    fn matches(&self, other: &Self) -> bool {
        self.index == other.index
            && self.z == other.z
            && self.pose.position == other.pose.position
            && self.pose.orientation == other.pose.orientation
            && self.file == other.file
    }
}

struct Active {
    source: SoundInstance<'static>,
    object: Option<AnimationInstance<'static>>,
    last: Option<i32>,
    voice: Option<VoiceId>,
    previous: Option<DVec3>,
}
impl Active {
    fn new(p: &Placement) -> Self {
        let origin = TrackDistance(p.z);
        Self {
            source: p.speaker.declaration.clone().into_instance_at(origin),
            object: p
                .speaker
                .state
                .as_deref()
                .map(|o| o.clone().into_instance_at(origin)),
            last: None,
            voice: None,
            previous: None,
        }
    }
    fn stop(&mut self, mixer: &mut Mixer) {
        if let Some(id) = self.voice.take() {
            mixer.stop(id);
        }
        self.previous = None;
    }
}
#[derive(Default)]
pub(super) struct Sources {
    page: Arc<[Placement]>,
    active: Vec<Active>,
    chimes: Vec<VoiceId>,
}
impl Sources {
    pub(super) fn reset(&mut self, mixer: &mut Mixer) {
        for active in &mut self.active {
            active.stop(mixer);
        }
        for id in self.chimes.drain(..) {
            mixer.stop(id);
        }
        *self = Self::default();
    }
    fn switch(&mut self, mixer: &mut Mixer, page: &Arc<[Placement]>) {
        if Arc::ptr_eq(&self.page, page) {
            return;
        }
        let mut old = std::mem::take(&mut self.active)
            .into_iter()
            .map(Some)
            .collect::<Vec<_>>();
        for p in page.iter() {
            let prior = self
                .page
                .iter()
                .zip(&mut old)
                .find_map(|(q, a)| if p.matches(q) { a.take() } else { None });
            self.active.push(prior.unwrap_or_else(|| Active::new(p)));
        }
        for mut orphan in old.into_iter().flatten() {
            orphan.stop(mixer);
        }
        self.page = Arc::clone(page);
    }
}

impl Soundscape {
    pub fn world_tick(
        &mut self,
        page: &Arc<[Placement]>,
        inputs: &Inputs,
        route: &Route,
        ear: DVec3,
    ) -> Result<()> {
        self.world.switch(&mut self.mixer, page);
        self.world.chimes.retain(|&id| self.mixer.is_playing(id));
        for (p, a) in page.iter().zip(&mut self.world.active) {
            let speaker = &p.speaker;
            let d = &speaker.declaration;
            let mut host = inputs.at(p.z, p.pose);
            let Some(frame) = a.source.update(&mut host, STEP) else {
                continue;
            };
            let mut position = p.pose.position.0 + p.pose.orientation.transform_vector(d.position);
            if d.track_follower.is_some() {
                position += route.track.follow(frame.track_position, false)?.position.0
                    - route.track.follow(TrackDistance(p.z), false)?.position.0;
            }
            if ear.distance_squared(position) > (16. * d.radius).powi(2) {
                a.stop(&mut self.mixer);
                a.last = None;
                continue;
            }
            let velocity = a
                .previous
                .replace(position)
                .map_or(DVec3::ZERO, |prev| (position - prev) / STEP);
            let emitter = Emitter {
                position,
                velocity,
                radius: d.radius,
            };
            let playback = Playback {
                pitch: frame.pitch,
                gain: frame.volume.max(0.),
            };
            if let Some(object) = &mut a.object {
                let Some(current) = object.update(&mut host, STEP, a.last.is_none(), true)? else {
                    continue;
                };
                // Establish the loading state silently. Never chime on page replacement.
                let Some(old) = a.last.replace(current.state) else {
                    continue;
                };
                if d.file_for_transition(old, current.state).is_none() {
                    continue;
                }
                let slot = if d.single_buffer {
                    0
                } else {
                    current.state as usize
                };
                if let Some(Some(clip)) = speaker.clips.get(slot)
                    && playback.pitch > 0.
                {
                    self.world
                        .chimes
                        .push(self.mixer.play(clip.clone(), emitter, playback, false));
                }
            } else if let Some(Some(clip)) = speaker.clips.first() {
                if playback.pitch <= 0. {
                    a.stop(&mut self.mixer);
                } else if let Some(id) = a.voice {
                    self.mixer.update(id, emitter, playback);
                } else {
                    a.voice = Some(self.mixer.play(clip.clone(), emitter, playback, true));
                }
            }
        }
        Ok(())
    }
}
