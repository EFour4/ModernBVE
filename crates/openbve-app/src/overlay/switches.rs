//! OpenBVE/Game/SwitchChange/SwitchChangeDialog.cs.
use super::{Language, Ui};
use openbve_formats::route::Route;
use openbve_math::TrackDistance;
use openbve_render::{switch_map::SwitchMap, ui::Rect};
use openbve_sim::World;

pub struct Dialog {
    center: f64,
    player: f64,
    radius: i32,
    map: SwitchMap,
    pub pointer: [i32; 2],
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Hit {
    Close,
    Zoom(bool),
    Switch(usize),
}

fn buttons([w, h]: [i32; 2]) -> [(Hit, Rect, &'static str, &'static str); 3] {
    let y = h - 42;
    [
        (
            Hit::Zoom(false),
            [w - 324, y, 101, 30],
            "switchmenu.zoom_out",
            "Zoom Out",
        ),
        (
            Hit::Zoom(true),
            [w - 218, y, 101, 30],
            "switchmenu.zoom_in",
            "Zoom In",
        ),
        (Hit::Close, [w - 98, y, 88, 30], "panel_close", "Close"),
    ]
}
fn inside([x, y]: [i32; 2], [a, b, w, h]: Rect) -> bool {
    x >= a && x < a + w && y >= b && y < b + h
}

impl Dialog {
    pub fn new(route: &Route, world: &World<'_>, player: f64, center: f64) -> Self {
        let map = SwitchMap::new(route, center, 500., |p| world.rail_at(p));
        Self {
            center,
            player,
            radius: 500,
            map,
            pointer: [-1, -1],
        }
    }
    fn markers(
        &self,
        world: &World<'_>,
        size: [i32; 2],
    ) -> impl Iterator<Item = (usize, [i32; 2])> {
        let projection = self.map.projection(size);
        world
            .switches()
            .iter()
            .enumerate()
            .filter_map(move |(i, s)| {
                if (self.center - s.position).abs() > f64::from(self.radius) {
                    return None;
                }
                let at = world
                    .track_for(s.rail, s.position)
                    .follow(TrackDistance(s.position), false)
                    .ok()?;
                Some((i, projection.marker(at.position.0)))
            })
    }
    pub fn hit(&self, world: &World<'_>, size: [i32; 2]) -> Option<Hit> {
        for (hit, rect, _, _) in buttons(size) {
            if inside(self.pointer, rect) {
                return Some(hit);
            }
        }
        self.markers(world, size)
            .find(|(_, [x, y])| inside(self.pointer, [x - 10, y - 10, 20, 20]))
            .map(|(i, _)| Hit::Switch(i))
    }
    pub fn activate(&mut self, route: &Route, world: &mut World<'_>, hit: Hit) -> bool {
        match hit {
            Hit::Close => return true,
            Hit::Zoom(true) if self.radius >= 50 => self.radius /= 2,
            Hit::Zoom(false) if self.radius <= 1000 => self.radius *= 2,
            Hit::Switch(i) if world.toggle_switch(i) => {}
            _ => return false,
        }
        self.map = SwitchMap::new(route, self.center, f64::from(self.radius), |p| {
            world.rail_at(p)
        });
        false
    }
    pub fn draw(&self, ui: &mut Ui, lang: &Language, world: &World<'_>, size: [i32; 2]) {
        let [w, h] = size;
        let proj = self.map.projection(size);
        let hover = self.hit(world, size);
        ui.rect([0, 0, w, h], 0x101318);
        for (a, b, active) in self.map.segments(&proj) {
            ui.line(a, b, if active { 0xffca34 } else { 0x8f979f });
            if active {
                ui.line([a[0] + 1, a[1]], [b[0] + 1, b[1]], 0xffca34);
            }
        }
        if let Ok(p) = world
            .track_at(self.player)
            .follow(TrackDistance(self.player), false)
        {
            let [x, y] = proj.marker(p.position.0);
            ui.rect([x - 3, y - 8, 7, 17], 0x32dc86);
        }
        for (i, [x, y]) in self.markers(world, size) {
            let switch = &world.switches()[i];
            let color = if switch.run_through {
                0xff5a3b
            } else if switch.fixed {
                0x777777
            } else if hover == Some(Hit::Switch(i)) {
                0xffcc22
            } else {
                0xffffff
            };
            ui.rounded_button([x - 6, y - 6, 13, 13], color, 0x212735);
        }
        if let Some(Hit::Switch(i)) = hover {
            let s = &world.switches()[i];
            let mut y = 32;
            let mut detail = |key, fallback: &str, value: &str| {
                let label = format!("{} {}", lang.get(key).unwrap_or(fallback).trim_end(), value);
                super::shadow(ui, 10, y, &label, 16, 0xffffff);
                y += 21;
            };
            detail("switchmenu.selected", "Selected switch", &s.name);
            if !s.fixed {
                let name = &s.tracks[usize::from(s.selected == s.other)];
                let default = format!("Rail {}", s.selected.0);
                detail(
                    "switchmenu.current",
                    "Current setting",
                    if name.is_empty() { &default } else { name },
                );
            }
            detail(
                "switchmenu.distance",
                "Distance from player",
                &format!("{:.1} m", self.player - s.position),
            );
        }
        let title = lang
            .get("switchmenu.title")
            .unwrap_or("Select a switch to change");
        let len = ui.width(title, 18, true);
        ui.text((w - len) / 2, 6, title, 18, true, 0xffffff);
        for (hit, r, key, fallback) in buttons(size) {
            let text = lang.get(key).unwrap_or(fallback);
            ui.rounded_button(
                r,
                if hover == Some(hit) {
                    0x596985
                } else {
                    0x303b49
                },
                0xf0f0f0,
            );
            let len = ui.width(text, 15, false);
            ui.text(r[0] + (r[2] - len) / 2, r[1] + 5, text, 15, false, 0xffffff);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn click_changes_the_path_but_cannot_move_a_fixed_player_path() -> anyhow::Result<()> {
        let route = openbve_formats::route::parse_route(
            &std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("demo/switch.csv"),
            "With Track\n0,.RailStart 1;0;0,.Switch 0;1;0;false;A;Main;Loop\n25,.Rail 1;5;0\n200,.Rail 1;0;0,.PlayerPath 1;0;B\n250,.RailEnd 1;0;0",
            1,
        )?;
        let mut world = World::new(&route);
        let mut map = Dialog::new(&route, &world, 10., 10.);
        let size = [1024, 768];
        let points = map.markers(&world, size).collect::<Vec<_>>();
        assert_eq!(points.len(), 2);
        for (i, p) in points {
            map.pointer = p;
            let hit = map.hit(&world, size);
            assert_eq!(hit, Some(Hit::Switch(i)));
            let before = world.switches()[i].selected;
            assert!(!map.activate(&route, &mut world, Hit::Switch(i)));
            assert_eq!(
                before == world.switches()[i].selected,
                world.switches()[i].fixed
            );
        }
        map.activate(&route, &mut world, Hit::Zoom(true));
        assert_eq!(map.radius, 250);
        map.pointer = [950, 736];
        assert_eq!(map.hit(&world, size), Some(Hit::Close));
        Ok(())
    }
}
