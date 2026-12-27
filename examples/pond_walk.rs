//! Play a story file's text adventure from the console:
//! `cargo run --example pond_walk -- <file> [item...]`, one command per line.

use std::io::{BufRead, Write};

use mallard_bot::adventure::Facts;
use mallard_bot::pond;

fn main() {
    let mut args = std::env::args().skip(1);
    let path = args.next().expect("path to a pond file");
    let src = std::fs::read_to_string(&path).expect("read file");
    let pond = pond::parse(&src).unwrap_or_else(|e| panic!("{path}: {e}"));
    let world = pond.adventure.as_ref().expect("no [adventure] in the file");

    let mut state = pond.newcomer();
    state.items.extend(args);
    state.memory.room = Some(world.start.clone());
    let facts = Facts {
        ducks: 7,
        boiling: true,
        company: true,
        pond: Some((1, pond.seen_from_outside(&pond.newcomer()))),
    };
    for line in std::io::stdin().lock().lines() {
        let line = line.expect("read command");
        if line.trim().is_empty() {
            for command in pond.room_menu(&state, &facts) {
                let title = command.title.as_ref().unwrap_or(&command.say);
                match &command.note {
                    Some(note) => println!("  [{title}]  {note}"),
                    None => println!("  [{title}]"),
                }
            }
            continue;
        }
        println!("> {line}");
        let Some(out) = pond.say(&state, &line, &facts) else {
            println!("(вы не в комнатах, место: {})", state.place);
            break;
        };
        println!("{}\n", out.card);
        if let Some(item) = &out.thrown {
            println!("({item} улетает к другому игроку)\n");
        }
        state = out.state;
        std::io::stdout().flush().ok();
    }
}
