//! OpenBVE/Game/RouteInfoOverlay.cs. Reuse the route illustration vectors,
//! keeping the train marker live without rebuilding the map every frame.
use super::{Route, Ui, shadow};
use openbve_formats::interface::Illustrations;

#[derive(Default, Copy, Clone, Debug, PartialEq)]
pub enum Mode {
    #[default]
    Off,
    Map,
    Gradient,
}
impl Mode {
    pub fn cycle(&mut self) {
        *self = match self {
            Self::Off => Self::Map,
            Self::Map => Self::Gradient,
            Self::Gradient => Self::Off,
        }
    }
}
#[derive(Default)]
pub(super) struct Chart {
    data: Option<Illustrations>,
    side: i32,
}

fn marker(distances: &[f64], path: &[[f32; 2]], at: f64) -> Option<[f32; 2]> {
    let upper = distances.partition_point(|d| *d <= at);
    let i = upper.saturating_sub(1);
    let start = *path.get(i)?;
    let Some(end) = path.get(upper) else {
        return Some(start);
    };
    let delta = distances[upper] - distances[i];
    if delta <= 0. {
        return Some(start);
    }
    let f = ((at - distances[i]) / delta).clamp(0., 1.) as f32;
    Some(std::array::from_fn(|j| start[j] + f * (end[j] - start[j])))
}

impl Chart {
    pub fn draw(&mut self, ui: &mut Ui, mode: Mode, route: &Route, at: f64, [w, h]: [i32; 2]) {
        if mode == Mode::Off {
            return;
        }
        let side = w.min(h).min(500);
        if side != self.side {
            self.data = Illustrations::new(route, side as u32, side as u32).ok();
            self.side = side;
        }
        let Some(chart) = self.data.as_ref() else {
            return;
        };
        let gradient = mode == Mode::Gradient;
        let path = if gradient {
            &chart.gradient
        } else {
            &chart.map
        };
        let area = [0, 0, side, side];
        ui.push(area);
        ui.fill(area, 0, 170);
        let point = |v: [f32; 2]| v.map(|x| x.round() as i32);
        for pair in path.windows(2) {
            let a = point(pair[0]);
            let b = point(pair[1]);
            if a == b {
                continue;
            }
            if gradient {
                for x in a[0]..b[0] {
                    let y = a[1] + (b[1] - a[1]) * (x - a[0]) / (b[0] - a[0]);
                    ui.fill([x, y, 1, side - y], 0xb09970, 195);
                }
            }
            ui.line(a, b, 0xe5e5e5);
        }
        let mut labels: Vec<[i32; 2]> = Vec::new();
        for s in &chart.stations {
            let [x, y] = point(if gradient { s.gradient } else { s.map });
            ui.rect(
                [x - 2, y - 2, 5, 5],
                if s.player_stops { 0xffc256 } else { 0xaaaaff },
            );
            let width = ui.width(&s.name, 12, false);
            let left = if x + width + 6 > side {
                x - width - 5
            } else {
                x + 5
            };
            if labels
                .iter()
                .all(|[a, b]| (a - left).abs() > width.max(80) || (b - y).abs() > 14)
            {
                shadow(ui, left, y - 7, &s.name, 12, 0xffffff);
                labels.push([left, y]);
            }
        }
        if let Some([x, y]) = marker(&chart.distances, path, at).map(point) {
            if gradient {
                ui.rect([x, side / 2, 2, side / 2], 0xffffff);
            } else {
                ui.rect([x - 4, y - 4, 8, 8], 0x00b034);
            }
        }
        ui.pop();
    }
}
#[test]
fn route_overlay_cycles_and_interpolates_irregular_samples() {
    let mut mode = Mode::default();
    for expected in [Mode::Map, Mode::Gradient, Mode::Off] {
        mode.cycle();
        assert_eq!(mode, expected);
    }
    let pos = |at| marker(&[2., 12., 42.], &[[0., 0.], [10., 4.], [8., 10.]], at);
    assert_eq!(pos(1.), Some([0., 0.]));
    assert_eq!(pos(27.), Some([9., 7.]));
    assert_eq!(pos(55.), Some([8., 10.]));
}
