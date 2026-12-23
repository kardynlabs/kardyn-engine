use super::circuit::EXITS;
use kardyn_net::{Game, Snapshot};
use serde::{Deserialize, Serialize};

pub const BEAT: u8 = 24;
const STARTS: [u8; 2] = [21, 41];
pub const CELLS: [u8; 5] = [22, 51, 46, 19, 12];
const CRYSTALS: u64 = (u64::MAX >> 1) & !(1 << STARTS[0]) & !(1 << STARTS[1]);

#[derive(Default, Clone, Copy, Serialize, Deserialize, Debug, PartialEq, Eq)]
pub enum Control {
    #[default]
    Idle,
    Up,
    Right,
    Down,
    Left,
    Rematch,
}

impl Control {
    pub fn toward(from: u8, to: u8) -> Self {
        match to as i16 - from as i16 {
            1 => Self::Right,
            -1 => Self::Left,
            7 => Self::Down,
            -7 => Self::Up,
            _ => Self::Idle,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub struct Pilot {
    pub from: u8,
    pub to: u8,
    pub phase: u8,
}

impl Pilot {
    pub fn spawn(node: u8) -> Self {
        Self {
            from: node,
            to: node,
            phase: 0,
        }
    }
    pub fn position(&self) -> [f32; 3] {
        let point = |node: u8| {
            [
                (f32::from(node % 7) - 3.) * 1.44,
                5.8 - f32::from(node / 7) * 1.44,
                0.,
            ]
        };
        let a = point(self.from);
        let b = point(self.to);
        std::array::from_fn(|i| a[i] + (b[i] - a[i]) * f32::from(self.phase) / f32::from(BEAT))
    }
    fn step(&mut self, input: Control) {
        if matches!(input, Control::Idle | Control::Rematch) {
            return;
        }
        if self.phase == 0 {
            let Some(&next) = EXITS[self.from as usize]
                .iter()
                .find(|&&n| Control::toward(self.from, n) == input)
            else {
                return;
            };
            self.to = next;
        } else if Control::toward(self.to, self.from) == input {
            std::mem::swap(&mut self.from, &mut self.to);
            self.phase = BEAT - self.phase;
        }
        self.phase += 1;
        if self.phase == BEAT {
            *self = Self::spawn(self.to);
        }
    }
}

/// One shared race. A regular crystal pays two points, a gold cell ten.
/// Simultaneous arrivals split a pickup, independent of player ordering.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Race {
    pub pilots: [Pilot; 2],
    pub scores: [u16; 2],
    pub remaining: u64,
    pub rematch: [bool; 2],
    pub number: u32,
}

impl Default for Race {
    fn default() -> Self {
        Self {
            pilots: STARTS.map(Pilot::spawn),
            scores: [0; 2],
            remaining: CRYSTALS,
            rematch: [false; 2],
            number: 1,
        }
    }
}
impl Snapshot for Race {
    type Input = Control;
    const ID: u32 = 0x5350_0001;
    fn valid(&self) -> bool {
        self.remaining & !CRYSTALS == 0
            && self.pilots.iter().all(|p| {
                p.phase < BEAT
                    && EXITS.get(usize::from(p.from)).is_some_and(|neighbors| {
                        if p.phase == 0 {
                            p.from == p.to
                        } else {
                            neighbors.contains(&p.to)
                        }
                    })
            })
    }
    fn predict(&mut self, player: usize, input: Control) {
        if self.remaining != 0 {
            self.pilots[player].step(input);
        }
    }
}

impl Game for Race {
    fn advance(&mut self, inputs: [Control; 2]) {
        if self.remaining == 0 {
            for (vote, input) in self.rematch.iter_mut().zip(inputs) {
                *vote |= input == Control::Rematch;
            }
            if self.rematch == [true, true] {
                *self = Self {
                    number: self.number.wrapping_add(1),
                    ..Self::default()
                };
            }
            return;
        }
        for (pilot, input) in self.pilots.iter_mut().zip(inputs) {
            pilot.step(input);
        }
        for (index, pilot) in self.pilots.iter().enumerate() {
            let bit = 1u64 << pilot.from;
            if pilot.phase != 0 || self.remaining & bit == 0 {
                continue;
            }
            self.remaining &= !bit;
            let points = if CELLS.contains(&pilot.from) { 10 } else { 2 };
            if self.pilots[0] == self.pilots[1] {
                for score in &mut self.scores {
                    *score += points / 2;
                }
            } else {
                self.scores[index] += points;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn blocked_turn_reversal_and_invalid_state() {
        let mut race = Race::default();
        let start = race.clone();
        race.advance([Control::Left, Control::Right]);
        assert_eq!(race, start);
        for _ in 0..8 {
            race.advance([Control::Right, Control::Left]);
        }
        for _ in 0..8 {
            race.advance([Control::Left, Control::Right]);
        }
        assert_eq!(race, start);
        assert!(race.valid());
        race.pilots[0].phase = BEAT;
        assert!(!race.valid());
        race.pilots[0] = Pilot::spawn(255);
        assert!(!race.valid());
    }

    #[test]
    fn simultaneous_cell_and_rematch_vote() {
        let mut race = Race {
            pilots: [Pilot::spawn(21), Pilot::spawn(23)],
            remaining: 1 << 22,
            ..Race::default()
        };
        for _ in 0..BEAT {
            race.advance([Control::Right, Control::Left]);
        }
        assert_eq!(race.scores, [5, 5]);
        assert_eq!(race.remaining, 0);
        race.advance([Control::Rematch, Control::Idle]);
        assert_eq!(race.scores, [5, 5]);
        race.advance([Control::Idle, Control::Rematch]);
        assert_eq!(race.number, 2);
        assert_eq!(race.remaining, CRYSTALS);
    }
}
