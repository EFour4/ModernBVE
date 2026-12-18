//! Local channel evaluation from
//! `reference/OpenBVE-master/source/OpenBveApi/Objects/ObjectTypes/AnimatedObject/AnimatedObject.cs`
//! and the refresh scheduler in
//! `reference/OpenBVE-master/source/OpenBveApi/Objects/ObjectTypes/AnimatedObject/AnimatedWorldObject.cs`.
//! Moving channels follow `AnimatedObject/TrackFollowingObject.cs` and
//! `WorldSound.cs` in the same ObjectTypes directory.

use super::*;
use crate::script::{ScriptHost, ScriptState, Variable};
use openbve_math::TrackDistance;

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AxlePositions {
    pub front: TrackDistance,
    pub rear: TrackDistance,
}

#[derive(Debug, Clone, Copy, PartialEq)]
pub struct AnimationFrame {
    /// -1 hides the object. Empty state slots still carry their index.
    pub state: i32,
    /// Absolute positions for track-following objects only.
    pub axles: Option<AxlePositions>,
    pub translation: DVec3,
    /// Radians about the object's three rotation axes, in declaration order.
    pub angles: DVec3,
    pub scale: DVec3,
    pub uv_shift: DVec2,
}

pub struct AnimationInstance<'a> {
    object: std::borrow::Cow<'a, ObjectBlock>,
    origin: TrackDistance,
    visible: bool,
    follower: ScriptState,
    elapsed: f64,
    state: i32,
    selector: ScriptState,
    translation: [ScriptState; 3],
    rotation: [ScriptState; 3],
    translation_damping: [Option<Damping>; 3],
    damping: [Option<Damping>; 3],
    scale: [ScriptState; 3],
    shifts: [ScriptState; 2],
}
impl ObjectBlock {
    pub fn instance(&self) -> AnimationInstance<'_> {
        self.instance_at(TrackDistance::default())
    }

    pub fn instance_at(&self, origin: TrackDistance) -> AnimationInstance<'_> {
        AnimationInstance::new(std::borrow::Cow::Borrowed(self), origin)
    }

    /// For a streamed scene, the declaration may be evicted before playback ends.
    pub fn into_instance_at(self, origin: TrackDistance) -> AnimationInstance<'static> {
        AnimationInstance::new(std::borrow::Cow::Owned(self), origin)
    }
}
impl<'a> AnimationInstance<'a> {
    fn new(object: std::borrow::Cow<'a, ObjectBlock>, origin: TrackDistance) -> Self {
        Self {
            translation_damping: object.translation_damping,
            damping: object.damping,
            object,
            origin,
            visible: false,
            follower: ScriptState::default(),
            elapsed: 0.,
            // CreateObject calls Initialize(0) after cloning the declaration.
            state: 0,
            selector: ScriptState::default(),
            translation: Default::default(),
            rotation: Default::default(),
            scale: Default::default(),
            shifts: Default::default(),
        }
    }
}

struct Context<'a, H> {
    host: &'a mut H,
    position: TrackDistance,
    current: i32,
    total: usize,
}
impl<H: ScriptHost> ScriptHost for Context<'_, H> {
    fn random(&mut self) -> Option<&mut crate::script::ScriptRandom> {
        self.host.random()
    }
    fn query(&mut self, variable: Variable, index: Option<i32>) -> f64 {
        match variable {
            Variable::TotalStates => self.total as f64,
            Variable::CurrentObjectState => f64::from(self.current),
            _ => self.host.query_at_track(variable, index, self.position),
        }
    }
}

impl AnimationInstance<'_> {
    /// Accumulate offscreen time without advancing any script channels.
    pub fn update_offscreen(&mut self, elapsed: f64) {
        self.visible = false;
        self.elapsed += elapsed;
    }

    /// Advance a visible object. None means retain the last sample until
    /// the refresh interval has passed. A forced tick flushes accumulated time.
    pub fn update(
        &mut self,
        host: &mut impl ScriptHost,
        elapsed: f64,
        force: bool,
        enable_damping: bool,
    ) -> Result<Option<AnimationFrame>, FormatError> {
        let obj = &*self.object;
        if let Some((_, path)) = obj.external_scripts.first() {
            return Err(FormatError::Unsupported(format!(
                "external animation script {path}"
            )));
        }
        let was_visible = self.visible;
        self.visible = true;
        if self.elapsed < obj.refresh_rate && !force {
            self.elapsed += elapsed;
            return Ok(None);
        }
        let dt = self.elapsed + elapsed;
        self.elapsed = 0.;
        let mut ctx = Context {
            host,
            position: self.origin,
            current: self.state,
            total: 0,
        };
        // The follower reads the old state at the placement position. Other
        // channels read the resulting front axle, including the state selector.
        let axles = obj.track_follower.as_ref().map(|program| {
            let delta = if was_visible {
                program.evaluate(&mut ctx, &mut self.follower, dt)
            } else {
                self.follower.last_result
            };
            let front = TrackDistance(self.origin.0 + obj.axles.x + delta);
            ctx.position = front;
            AxlePositions {
                front,
                rear: TrackDistance(self.origin.0 + obj.axles.y + delta),
            }
        });
        ctx.total = obj.states.len();
        let selected = obj
            .state_function
            .as_ref()
            .map_or(0., |program| {
                program.evaluate(&mut ctx, &mut self.selector, dt)
            })
            .round_ties_even();
        self.state = if selected >= 0. && selected < ctx.total as f64 {
            selected as i32
        } else {
            -1
        };
        ctx.current = self.state;
        // ConfigSection supplies the state count to StateFunction only.
        ctx.total = 0;
        let mut frame = AnimationFrame {
            state: self.state,
            axles,
            translation: obj.position,
            angles: DVec3::ZERO,
            scale: DVec3::ONE,
            uv_shift: DVec2::ZERO,
        };
        if self.state == -1 {
            return Ok(Some(frame));
        }
        for (i, p) in obj.translation.iter().enumerate() {
            if let Some(p) = p {
                let target = p.evaluate(&mut ctx, &mut self.translation[i], dt);
                let distance = self.translation_damping[i]
                    .as_mut()
                    .map_or(target, |d| d.update(dt, target, enable_damping));
                frame.translation += obj.translation_axes[i] * distance;
            }
        }
        for (i, p) in obj.rotation.iter().enumerate() {
            if let Some(p) = p {
                let angle = p.evaluate(&mut ctx, &mut self.rotation[i], dt);
                frame.angles[i] = self.damping[i]
                    .as_mut()
                    .map_or(angle, |d| d.update(dt, angle, enable_damping));
            }
        }
        for (i, p) in obj.scale.iter().enumerate() {
            if let Some(p) = p {
                frame.scale[i] = p.evaluate(&mut ctx, &mut self.scale[i], dt);
            }
        }
        for (i, p) in obj.texture_shift.iter().enumerate() {
            if let Some(p) = p {
                let value = p.evaluate(&mut ctx, &mut self.shifts[i], dt);
                frame.uv_shift += obj.texture_axes[i] * (value - value.floor());
            }
        }
        Ok(Some(frame))
    }
}

/// Evaluated `[Sound]` channels for the host. The local offset and file stay
/// on the declaration. State-change sounds use [SoundBlock::file_for_transition].
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct SoundFrame {
    pub track_position: TrackDistance,
    pub volume: f64,
    pub pitch: f64,
}

pub struct SoundInstance<'a> {
    sound: std::borrow::Cow<'a, SoundBlock>,
    origin: TrackDistance,
    position: TrackDistance,
    follower: ScriptState,
    volume: ScriptState,
    pitch: ScriptState,
}

impl SoundBlock {
    pub fn instance_at(&self, origin: TrackDistance) -> SoundInstance<'_> {
        SoundInstance::new(std::borrow::Cow::Borrowed(self), origin)
    }
    pub fn into_instance_at(self, origin: TrackDistance) -> SoundInstance<'static> {
        SoundInstance::new(std::borrow::Cow::Owned(self), origin)
    }
}
impl<'a> SoundInstance<'a> {
    fn new(sound: std::borrow::Cow<'a, SoundBlock>, origin: TrackDistance) -> Self {
        SoundInstance {
            sound,
            origin,
            position: origin,
            follower: ScriptState::default(),
            volume: ScriptState::default(),
            pitch: ScriptState::default(),
        }
    }
}

impl SoundInstance<'_> {
    /// Sample a visible or forced world sound. WorldSound.Update skips ticks
    /// longer than 50 ms without accumulating time or advancing script state.
    pub fn update(&mut self, host: &mut impl ScriptHost, elapsed: f64) -> Option<SoundFrame> {
        if elapsed > 0.05 {
            return None;
        }
        let mut ctx = Context {
            host,
            position: self.position,
            current: 0,
            total: 0,
        };
        if let Some(program) = &self.sound.track_follower {
            let delta = program.evaluate(&mut ctx, &mut self.follower, elapsed);
            // WorldSound passes placement + delta to TrackFollower.UpdateRelative.
            self.position.0 += self.origin.0 + delta;
            ctx.position = self.position;
        }
        Some(SoundFrame {
            track_position: self.position,
            volume: self
                .sound
                .volume_function
                .as_ref()
                .map_or(self.sound.volume, |p| {
                    p.evaluate(&mut ctx, &mut self.volume, elapsed)
                }),
            pitch: self
                .sound
                .pitch_function
                .as_ref()
                .map_or(self.sound.pitch, |p| {
                    p.evaluate(&mut ctx, &mut self.pitch, elapsed)
                }),
        })
    }
}
