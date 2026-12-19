//! Track.MicSound, ProcessControls.Digital.cs:642 and Sounds.Update.cs
//! RecAndPlay. Open the live input only after a player control press on a
//! desktop session with route mic sources. Never retain or save a recording.
use super::*;
use openbve_rhi::desktop::MonoInput;

struct Source {
    position: DVec3,
    back: f64,
    front: f64,
}
trait Capture {
    fn read(&mut self, out: &mut [f32]) -> Result<()>;
}
impl Capture for MonoInput {
    fn read(&mut self, out: &mut [f32]) -> Result<()> {
        Ok(MonoInput::read(self, out)?)
    }
}
#[derive(Default)]
pub(super) struct Monitor {
    sources: Vec<Source>,
    input: Option<Box<dyn Capture>>,
    interior: bool,
}
impl Monitor {
    pub(super) fn stop(&mut self) {
        self.input = None;
    }
    pub(super) fn load(&mut self, route: &Route) -> Result<()> {
        self.stop();
        self.sources.clear();
        for event in &route.events {
            if let Event::Microphone {
                offset,
                back,
                front,
            } = event.kind
            {
                let p = route.track.follow(event.position, false)?;
                self.sources.push(Source {
                    position: p.position.0
                        + p.orientation.side * offset.x
                        + p.orientation.up * offset.y,
                    back,
                    front,
                });
            }
        }
        Ok(())
    }
    fn gain(&self, ear: Listener) -> [f32; 2] {
        let mut gain = [0.; 2];
        for source in &self.sources {
            // The original test is world Z, not longitudinal track distance.
            let dz = ear.position.z - source.position.z;
            if dz < -source.back || dz > source.front {
                continue;
            }
            let emitter = Emitter {
                position: source.position,
                radius: if self.interior { 7.5 } else { 15. },
                ..Default::default()
            };
            let [left, right] = emitter.stereo_gain(ear, 1.);
            gain[0] += left;
            gain[1] += right;
        }
        gain
    }
    pub(super) fn mix(&mut self, ear: Listener, block: &mut [[f32; 2]; BLOCK], muted: bool) {
        let Some(input) = &mut self.input else { return };
        let mut mono = [0.; BLOCK];
        if let Err(e) = input.read(&mut mono) {
            eprintln!("Microphone disconnected: {e}");
            self.stop();
            return;
        }
        if !muted {
            let [left, right] = self.gain(ear);
            for (stereo, sample) in block.iter_mut().zip(mono) {
                stereo[0] += left * sample;
                stereo[1] += right * sample;
            }
        }
    }
}
impl Soundscape {
    pub fn set_interior(&mut self, interior: bool) {
        self.interior = interior;
        self.mic.interior = interior;
    }
    pub fn toggle_mic(&mut self) {
        if self.mic.input.is_some() {
            self.mic.stop();
            return;
        }
        if self.output.is_none() || self.mic.sources.is_empty() {
            return;
        }
        match MonoInput::open() {
            Ok(input) => self.mic.input = Some(Box::new(input)),
            Err(e) => eprintln!("Microphone unavailable: {e}"),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn local_monitor_stops_on_toggle_route_reload_and_drop() -> Result<()> {
        use std::{cell::Cell, rc::Rc};
        struct Probe(Rc<Cell<usize>>);
        impl Drop for Probe {
            fn drop(&mut self) {
                self.0.set(self.0.get() + 1);
            }
        }
        impl Capture for Probe {
            fn read(&mut self, out: &mut [f32]) -> Result<()> {
                out.fill(0.5);
                Ok(())
            }
        }
        let closed = Rc::new(Cell::new(0));
        let route = openbve_formats::route::parse_route(
            Path::new("test.csv"),
            "With Track\n0,.Pitch 0\n50,.MicSound 0;0;5;5\n100,.Pitch 0",
            1,
        )?;
        let mut s = Soundscape::new(None)?;
        s.mic.load(&route)?;
        assert!(s.mic.input.is_none());
        let ear = Listener {
            position: s.mic.sources[0].position,
            ..Default::default()
        };
        let mut block = [[0.; 2]; BLOCK];
        s.mic.input = Some(Box::new(Probe(closed.clone())));
        s.mic.mix(ear, &mut block, true);
        assert_eq!(block[0], [0., 0.]);
        s.mic.mix(ear, &mut block, false);
        assert!(block[0][0] > 0. && block[0][0] == block[0][1]);
        s.toggle_mic();
        assert_eq!(closed.get(), 1);
        s.mic.input = Some(Box::new(Probe(closed.clone())));
        s.mic.load(&route)?;
        assert_eq!(closed.get(), 2);
        s.mic.input = Some(Box::new(Probe(closed.clone())));
        drop(s);
        assert_eq!(closed.get(), 3);
        Ok(())
    }
    #[test]
    fn microphone_is_opt_in_spatial_and_silent_outside_world_z_window() -> Result<()> {
        let path = Path::new("test.csv");
        let route = openbve_formats::route::parse_route(
            path,
            "With Track\n0,.Pitch 0\n50,.MicSound 30;0;2;3\n100,.Pitch 0",
            1,
        )?;
        let mut s = Soundscape::new(None)?;
        s.mic.load(&route)?;
        assert_eq!(s.mic.sources.len(), 1);
        assert!(s.mic.input.is_none());
        s.toggle_mic();
        assert!(s.mic.input.is_none(), "headless capture forbidden");
        let mut ear = Listener {
            position: s.mic.sources[0].position - DVec3::X * 30.,
            ..Default::default()
        };
        assert_eq!(s.mic.gain(ear), [0., 0.5]);
        s.set_interior(true);
        assert_eq!(s.mic.gain(ear), [0., 0.25]);
        for (dz, audible) in [(-2.1, false), (-2., true), (3., true), (3.1, false)] {
            ear.position.z = s.mic.sources[0].position.z + dz;
            assert_eq!(s.mic.gain(ear)[1] > 0., audible);
        }
        Ok(())
    }
}
