//! Play a pond story file at random: `cargo run --example pond_sim -- <file> [presses]`.

use std::collections::BTreeMap;

use mallard_bot::pond::{self, Action};
use rand::{rngs::StdRng, Rng, SeedableRng};

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("path to a pond file");
    let shown: usize = args.next().and_then(|n| n.parse().ok()).unwrap_or(80);
    let src = std::fs::read_to_string(&path).expect("read file");
    let pond = pond::parse(&src).unwrap_or_else(|e| panic!("{path}: {e}"));

    let mut rng = StdRng::seed_from_u64(7);
    let mut state = pond.newcomer();
    for _ in 0..shown {
        let out = pond.press(&state, &Action::Move, None, &mut rng);
        println!(
            "{:>4}  {}",
            out.state.presses,
            out.card.replace('\n', " / ")
        );
        state = out.state;
    }

    const PLAYERS: usize = 500;
    const PRESSES: usize = 600;
    let mut cards: BTreeMap<String, usize> = BTreeMap::new();
    let mut plain = 0;
    let mut firsts = Vec::new();
    let mut doors = Vec::new();
    for _ in 0..PLAYERS {
        let mut state = pond.newcomer();
        let verb = pond.place[&pond.start].verb.clone();
        let mut first = None;
        let mut door = None;
        for i in 1..=PRESSES {
            let menu = pond.menu(&state);
            // Mostly the button, now and then something else from the menu.
            let action = if rng.gen_range(0..12) == 0 {
                menu[rng.gen_range(0..menu.len())].0.clone()
            } else {
                Action::Move
            };
            let gift = (rng.gen_range(0..150) == 0).then_some("bread");
            let out = pond.press(&state, &action, gift, &mut rng);
            if out.card == verb {
                plain += 1;
            } else if first.is_none() {
                first = Some(i);
            }
            for line in out.card.lines() {
                *cards.entry(line.to_string()).or_default() += 1;
            }
            state = out.state;
            // Look through the door, then come straight back.
            if state.memory.room.take().is_some() {
                door.get_or_insert(i);
            }
        }
        doors.extend(door);
        firsts.push(first.unwrap_or(PRESSES));
    }
    let total = (PLAYERS * PRESSES) as f64;
    println!("\nпустых карточек: {:.0}%", 100.0 * plain as f64 / total);
    println!("первая находка не позже: {}", firsts.iter().max().unwrap());
    doors.sort_unstable();
    if let Some(middle) = doors.get(doors.len() / 2) {
        println!(
            "дошли до двери: {} из {PLAYERS}, обычно к нажатию {middle}, раньше всех к {}",
            doors.len(),
            doors[0]
        );
    }
    let mut cards: Vec<_> = cards.into_iter().collect();
    cards.sort_by_key(|(_, n)| std::cmp::Reverse(*n));
    for (line, n) in cards {
        println!(
            "{:>7.1} на игрока за {PRESSES}  {line}",
            n as f64 / PLAYERS as f64
        );
    }
}
