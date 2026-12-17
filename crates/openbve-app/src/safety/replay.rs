//! Reproducible player input for the optional two-train integration runs.
//! Train.txt and assets/Controls/Default.controls map A2 to Delete and S
//! to Space. B8 is service on both test trains. All offsets are 120 Hz ticks.
use openbve_sim::{Controls, Direction, HZ};

pub enum Command {
    Key(i32, bool),
    Controls(Controls),
    Close,
}

pub fn launch(tml: bool) -> u64 {
    if tml {
        140 * u64::from(HZ)
    } else {
        90 * u64::from(HZ)
    }
}

pub fn actions(tml: bool, tick: u64) -> Vec<Command> {
    let hz = u64::from(HZ);
    let go = launch(tml);
    let arm = go - 8 * hz;
    let mut commands = Vec::new();
    if tick == 0
        || tick == hz
        || tick == arm
        || tick == arm + 15
        || tick == go - hz
        || tick == go - 15
    {
        commands.push(Command::Controls(Controls {
            direction: if !tml && tick == 0 {
                Direction::Neutral
            } else {
                Direction::Forward
            },
            brake: if tick == arm || tick == go - hz { 7 } else { 8 },
            ..Default::default()
        }));
    }
    if tick == go - 10 * hz {
        commands.push(Command::Close);
    }
    // One Delete press per selector detent from Off (5) to Auto (0).
    for (at, key) in (0..5).map(|n| (arm + 50 + n * hz, 2)).chain([(go, 0)]) {
        if key == 2 && !tml {
            continue;
        }
        if tick == at || tick == at + 15 {
            commands.push(Command::Key(key, tick == at));
        }
    }
    commands
}
