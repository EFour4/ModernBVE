//! 3D cab windscreen raindrop accumulation and wiper-blade sweep clearing.
//!
//! Tracks raindrop density across `WIPER_SECTORS` angular sectors spanning the
//! front windscreen wiper arc. As the actual animated wiper blade sweeps across
//! an angular interval (driven either by `panel2.cfg` `[Windscreen]` `Glass`
//! state or by the cab's `wiper_speed` switch when no 2D windscreen exists),
//! droplets along the swept path are cleared cleanly to zero while unswept
//! corners stay wet and wiped sectors gradually re-accumulate droplets.

/// Number of angular sectors packed into 4 `u32` words (4 bits per sector).
pub const WIPER_SECTORS: usize = 32;

/// Rain accumulation rate (full saturation in ~3.5 s at `rain_intensity = 1.0`).
const RAIN_ACCUM_RATE: f32 = 0.28;
/// Evaporation rate when precipitation stops.
const DRY_RATE: f32 = 0.30;

/// Deterministic 3D cab windscreen raindrop + wiper sweep state.
#[derive(Clone, Debug)]
pub struct WiperSweepState {
    blade_pos: f32,
    prev_blade_pos: f32,
    direction: f32,
    hold_timer: f32,
    sectors: [f32; WIPER_SECTORS],
}

impl Default for WiperSweepState {
    fn default() -> Self {
        Self::new()
    }
}

impl WiperSweepState {
    /// Create a dry, parked windscreen wiper state.
    pub fn new() -> Self {
        Self {
            blade_pos: 0.0,
            prev_blade_pos: 0.0,
            direction: 1.0,
            hold_timer: 0.0,
            sectors: [0.0; WIPER_SECTORS],
        }
    }

    /// Reset windscreen state on route start or station jump.
    pub fn reset(&mut self, initial_rain: f32) {
        let initial = initial_rain.clamp(0.0, 1.0);
        self.blade_pos = 0.0;
        self.prev_blade_pos = 0.0;
        self.direction = 1.0;
        self.hold_timer = 0.0;
        self.sectors = [initial; WIPER_SECTORS];
    }

    /// Advance raindrop accumulation and wiper-blade sweep clearing by `dt` seconds.
    ///
    /// When `external_blade_pos` is `Some(p)` (`0.0..=1.0`, e.g. from `panel2.cfg`
    /// `[Windscreen]` `Glass::position() / 100.0`), the mask follows the exact
    /// authored blade trajectory. Otherwise an OpenBVE-matched sweep oscillator
    /// advances from `wiper_speed` (`0` = park, `1` = intermittent, `2` = fast).
    pub fn update(
        &mut self,
        dt: f32,
        rain_intensity: f32,
        wiper_speed: u8,
        external_blade_pos: Option<f32>,
    ) {
        let dt = dt.clamp(0.0, 0.5);
        let rain = rain_intensity.clamp(0.0, 1.0);

        // 1. Update raindrop accumulation / drying across every sector.
        if dt > 0.0 {
            for s in &mut self.sectors {
                if rain > 0.005 {
                    *s = (*s + rain * RAIN_ACCUM_RATE * dt).min(1.0);
                } else {
                    *s = (*s - DRY_RATE * dt).max(0.0);
                }
            }
        }

        // 2. Advance wiper blade angle (0.0 = rest/left, 1.0 = full sweep/right).
        let prev = self.blade_pos;
        if let Some(pos) = external_blade_pos {
            self.blade_pos = pos.clamp(0.0, 1.0);
        } else if dt > 0.0 {
            self.advance_oscillator(dt, wiper_speed);
        }

        // 3. Clear every angular sector crossed by the moving wiper blade.
        if (self.blade_pos - prev).abs() > 1e-4 {
            let lo = prev.min(self.blade_pos);
            let hi = prev.max(self.blade_pos);
            let max_idx = (WIPER_SECTORS - 1) as f32;
            let start = (lo * max_idx).floor().clamp(0.0, max_idx) as usize;
            let end = (hi * max_idx).ceil().clamp(0.0, max_idx) as usize;
            for sector in &mut self.sectors[start..=end] {
                *sector = 0.0;
            }
        }
        self.prev_blade_pos = prev;
    }

    fn advance_oscillator(&mut self, dt: f32, wiper_speed: u8) {
        match wiper_speed {
            0 => {
                // Return smoothly to parked position.
                self.hold_timer = 0.0;
                self.direction = 1.0;
                self.blade_pos = (self.blade_pos - 1.25 * dt).max(0.0);
            }
            1 => {
                // Intermittent sweep with ~1.4 s pause at parked stop.
                if self.hold_timer > 0.0 {
                    self.hold_timer = (self.hold_timer - dt).max(0.0);
                    return;
                }
                self.blade_pos += self.direction * 1.35 * dt;
                if self.blade_pos >= 1.0 {
                    self.blade_pos = 1.0;
                    self.direction = -1.0;
                } else if self.blade_pos <= 0.0 {
                    self.blade_pos = 0.0;
                    self.direction = 1.0;
                    self.hold_timer = 1.4;
                }
            }
            _ => {
                // Continuous fast sweep.
                self.hold_timer = 0.0;
                self.blade_pos += self.direction * 2.1 * dt;
                if self.blade_pos >= 1.0 {
                    self.blade_pos = 1.0;
                    self.direction = -1.0;
                } else if self.blade_pos <= 0.0 {
                    self.blade_pos = 0.0;
                    self.direction = 1.0;
                }
            }
        }
    }

    /// Current normalized wiper blade angle in `0.0..=1.0`.
    pub const fn blade_position(&self) -> f32 {
        self.blade_pos
    }

    /// Raw per-sector droplet density (`0.0` = freshly wiped clean, `1.0` = saturated).
    pub const fn sectors(&self) -> &[f32; WIPER_SECTORS] {
        &self.sectors
    }

    /// Mean droplet density across the swept fan arc (`0.0..=1.0`).
    pub fn average_wetness(&self) -> f32 {
        self.sectors.iter().sum::<f32>() / (WIPER_SECTORS as f32)
    }

    /// Pack all 32 sector densities into 4 `u32` words (8 4-bit nibbles per word)
    /// for zero-overhead upload inside the GPU lighting header.
    pub fn pack_u32_words(&self) -> [u32; 4] {
        let mut out = [0u32; 4];
        for (i, &density) in self.sectors.iter().enumerate() {
            let nibble = (density.clamp(0.0, 1.0) * 15.0).round() as u32;
            out[i / 8] |= (nibble & 0xF) << ((i % 8) * 4);
        }
        out
    }

    /// Decode and linearly interpolate sector density at normalized angle `u` in `0.0..=1.0`.
    /// Mirrors the WGSL shader sampler bit-for-bit.
    pub fn sample_from_words(words: [u32; 4], u: f32) -> f32 {
        let pos = u.clamp(0.0, 1.0) * ((WIPER_SECTORS - 1) as f32);
        let i0 = (pos.floor() as usize).min(WIPER_SECTORS - 1);
        let i1 = (i0 + 1).min(WIPER_SECTORS - 1);
        let frac = pos - (i0 as f32);
        let read = |idx: usize| -> f32 {
            let nibble = (words[idx / 8] >> ((idx % 8) * 4)) & 0xF;
            (nibble as f32) / 15.0
        };
        read(i0) * (1.0 - frac) + read(i1) * frac
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn partial_wiper_sweep_clears_swept_arc_and_leaves_unswept_sectors_wet() {
        let mut state = WiperSweepState::new();
        // Saturate windscreen in heavy rain with wipers parked.
        for _ in 0..40 {
            state.update(0.1, 1.0, 0, Some(0.0));
        }
        assert!(
            state.average_wetness() > 0.95,
            "expected saturated windscreen, got {}",
            state.average_wetness()
        );

        // Sweep blade across left half (0.0 -> 0.5) driven by external blade angle.
        for step in 1..=10 {
            let pos = (step as f32) * 0.05;
            state.update(0.03, 1.0, 1, Some(pos));
        }
        // Left-half swept sectors must be nearly dry (< 0.12), while unswept right sectors stay saturated (> 0.95).
        let swept_mean: f32 = state.sectors()[0..15].iter().sum::<f32>() / 15.0;
        let unswept_mean: f32 = state.sectors()[18..32].iter().sum::<f32>() / 14.0;
        assert!(
            swept_mean < 0.12,
            "expected swept arc clear, got mean={swept_mean}"
        );
        assert!(
            unswept_mean > 0.95,
            "expected unswept half still wet, got mean={unswept_mean}"
        );

        // Packing to GPU words preserves swept vs unswept contrast accurately.
        let words = state.pack_u32_words();
        assert!(WiperSweepState::sample_from_words(words, 0.25) < 0.15);
        assert!(WiperSweepState::sample_from_words(words, 0.85) > 0.90);
    }

    #[test]
    fn cleared_sectors_reaccumulate_between_intermittent_sweeps() {
        let mut state = WiperSweepState::new();
        state.reset(1.0);
        // Complete a full fast sweep from 0 -> 1.
        for step in 1..=20 {
            state.update(0.02, 0.8, 2, Some((step as f32) / 20.0));
        }
        let right_after = state.average_wetness();
        assert!(
            right_after < 0.15,
            "expected freshly wiped screen, got {right_after}"
        );

        // Hold parked for 2 seconds in rain -> droplets re-accumulate.
        for _ in 0..20 {
            state.update(0.1, 0.8, 0, Some(1.0));
        }
        let after_pause = state.average_wetness();
        assert!(
            after_pause > right_after + 0.35,
            "expected rain re-accumulation ({right_after} -> {after_pause})"
        );
    }

    #[test]
    fn internal_oscillator_sweeps_when_no_panel_windscreen_exists() {
        let mut state = WiperSweepState::new();
        state.reset(1.0);
        for _ in 0..30 {
            state.update(0.05, 0.9, 2, None);
        }
        assert!(
            state.average_wetness() < 0.30,
            "fast wiper oscillator should keep windscreen cleared, got {}",
            state.average_wetness()
        );
    }
}
