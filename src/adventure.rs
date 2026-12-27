//! Rooms you play by typing: the pond's second act.
//!
//! The player writes a command after the bot's name. [`World::read`] turns it
//! into a verb and objects, forgiving about endings and prepositions, and the
//! first [`Act`] that fits answers. The world itself comes from the pond's
//! story file. Nothing here is random, so a command can be answered twice
//! with the same result: once as a preview and once when it is sent.

use std::collections::{BTreeMap, BTreeSet};

use serde::{Deserialize, Serialize};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct World {
    pub start: String,
    /// Button under the cards.
    pub button: String,
    /// Menu label in the pond for coming back here.
    pub door: String,
    /// Answer to a verb nobody thought of; `{text}` is the command.
    pub unknown: String,
    /// Words that carry no meaning.
    #[serde(default)]
    pub ignore: Vec<String>,
    #[serde(rename = "verb")]
    pub verbs: Vec<Verb>,
    pub object: BTreeMap<String, Object>,
    /// Flags shown by `{inventory}`, with their names.
    #[serde(default)]
    pub inventory: BTreeMap<String, String>,
    pub room: BTreeMap<String, Room>,
    #[serde(rename = "act")]
    pub acts: Vec<Act>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Verb {
    pub id: String,
    /// Stems or phrases.
    pub words: Vec<String>,
    /// Answer when no act fits.
    pub say: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Object {
    pub words: Vec<String>,
    /// Verb meant when only the object is typed.
    pub verb: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Room {
    /// The first text whose conditions hold.
    pub look: Vec<Text>,
    /// Every text whose conditions hold, added below.
    #[serde(default)]
    pub also: Vec<Text>,
    /// Commands offered without typing.
    #[serde(default)]
    pub menu: Vec<Choice>,
}

#[derive(Debug, Clone, PartialEq, Eq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Choice {
    #[serde(default)]
    pub when: Vec<String>,
    /// The command it stands for.
    pub say: String,
    /// Shown instead of the command.
    pub title: Option<String>,
    /// Smaller text under it.
    pub note: Option<String>,
}

/// Conditions: a flag, timer or item the player has, `ended.story`, or
/// `@fact` about other players; `!` negates. All of them have to hold.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Text {
    #[serde(default)]
    pub when: Vec<String>,
    pub say: String,
}

#[derive(Debug, Default, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct Act {
    /// Anywhere if empty.
    pub room: Vec<String>,
    pub verb: Vec<String>,
    pub object: Option<String>,
    pub when: Vec<String>,
    /// The room's own text if absent.
    pub say: Option<String>,
    pub set: Vec<String>,
    pub unset: Vec<String>,
    /// Flags that wear off after this many commands.
    pub timer: BTreeMap<String, u32>,
    pub go: Option<String>,
    /// Back to a place of the pond.
    pub leave: Option<String>,
    /// Item that leaves the player.
    pub drop: Option<String>,
    /// Who it lands on; nobody if absent.
    pub send: Option<Send>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Send {
    /// The player seen through `@pond`.
    Neighbour,
    /// Whoever needs it most.
    Anyone,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct Memory {
    /// Where the player stands; `None` while in the pond.
    pub room: Option<String>,
    pub flags: BTreeSet<String>,
    pub timers: BTreeMap<String, u32>,
}

/// What other players are up to right now.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Facts {
    /// Players seen this week.
    pub ducks: i64,
    /// Someone is in the soup.
    pub boiling: bool,
    /// Someone else is in these rooms.
    pub company: bool,
    /// Another player and the lines on their card.
    pub pond: Option<(i64, String)>,
}

/// The player as the rooms see them.
pub struct Player<'a> {
    pub memory: &'a mut Memory,
    pub items: &'a BTreeSet<String>,
    pub ended: &'a BTreeMap<String, u64>,
}

#[derive(Debug, Default, PartialEq, Eq)]
pub struct Reply {
    pub card: String,
    pub leave: Option<String>,
    pub drop: Option<String>,
    pub send: Option<Send>,
}

struct Command<'w> {
    verb: Option<&'w Verb>,
    objects: Vec<&'w str>,
}

/// Lowercase words without punctuation; `ё` is `е`.
fn words(text: &str) -> Vec<String> {
    text.to_lowercase()
        .replace('ё', "е")
        .split(|c: char| !c.is_alphanumeric())
        .filter(|w| !w.is_empty())
        .map(str::to_string)
        .collect()
}

/// How well a typed word fits a stem: its length, more if exact, 0 if not.
fn fit(typed: &str, stem: &str) -> usize {
    let (t, s) = (typed.chars().count(), stem.chars().count());
    if typed == stem {
        s * 2 + 1
    } else if s >= 3 && typed.starts_with(stem) {
        s * 2
    } else if t >= 4 && stem.starts_with(typed) {
        t
    } else {
        0
    }
}

impl World {
    /// Best verb at the start of the command and how many words it took.
    fn verb_in(&self, typed: &[String]) -> Option<(&Verb, usize)> {
        let mut best: Option<(usize, &Verb, usize)> = None;
        for verb in &self.verbs {
            for phrase in &verb.words {
                let phrase = words(phrase);
                if phrase.len() > typed.len() {
                    continue;
                }
                let fits: Vec<usize> = phrase.iter().zip(typed).map(|(p, t)| fit(t, p)).collect();
                if fits.contains(&0) {
                    continue;
                }
                let score = fits.iter().sum();
                if best.is_none_or(|(s, ..)| score > s) {
                    best = Some((score, verb, phrase.len()));
                }
            }
        }
        best.map(|(_, verb, n)| (verb, n))
    }

    fn object_in(&self, typed: &str) -> Option<&str> {
        self.object
            .iter()
            .filter_map(|(id, o)| {
                let best = o
                    .words
                    .iter()
                    .map(|w| fit(typed, &words(w).concat()))
                    .max()?;
                (best > 0).then_some((best, id.as_str()))
            })
            .max()
            .map(|(_, id)| id)
    }

    fn read(&self, text: &str) -> Command<'_> {
        let typed = words(text);
        let (verb, used) = match self.verb_in(&typed) {
            Some((v, n)) => (Some(v), n),
            None => (None, 0),
        };
        let rest = || {
            typed[used..]
                .iter()
                .filter(|w| !self.ignore.iter().any(|i| words(i).concat() == **w))
        };
        let objects: Vec<&str> = rest().filter_map(|w| self.object_in(w)).collect();
        // «ковёр» alone means looking at it; «фыр ковёр» is an unknown verb.
        let bare = verb.is_none() && rest().next().is_some_and(|w| self.object_in(w).is_some());
        let verb = verb.or_else(|| {
            // In «к двери 8» the number says more than the door.
            let last = objects.last().filter(|_| bare)?;
            let id = &self.object[*last].verb;
            self.verbs.iter().find(|v| v.id == *id)
        });
        Command { verb, objects }
    }

    fn holds(cond: &str, p: &Player, facts: &Facts) -> bool {
        let (want, cond) = match cond.strip_prefix('!') {
            Some(c) => (false, c),
            None => (true, cond),
        };
        let is = match cond {
            "@boiling" => facts.boiling,
            "@company" => facts.company,
            "@pond" => facts.pond.is_some(),
            c => match c.strip_prefix("ended.") {
                Some(story) => p.ended.contains_key(story),
                None => {
                    p.memory.flags.contains(c)
                        || p.memory.timers.contains_key(c)
                        || p.items.contains(c)
                }
            },
        };
        is == want
    }

    fn all(when: &[String], p: &Player, facts: &Facts) -> bool {
        when.iter().all(|c| Self::holds(c, p, facts))
    }

    fn room<'w>(&'w self, p: &Player) -> (&'w str, &'w Room) {
        let id = p.memory.room.as_deref().unwrap_or(&self.start);
        self.room
            .get_key_value(id)
            // The file may have lost the room the player was in.
            .or_else(|| self.room.get_key_value(&self.start))
            .map(|(id, room)| (id.as_str(), room))
            .expect("start room is checked on load")
    }

    pub fn look(&self, p: &Player, facts: &Facts) -> String {
        let (_, room) = self.room(p);
        let main = room.look.iter().find(|t| Self::all(&t.when, p, facts));
        let also = room.also.iter().filter(|t| Self::all(&t.when, p, facts));
        let text: Vec<&str> = main
            .into_iter()
            .chain(also)
            .map(|t| t.say.as_str())
            .collect();
        self.fill(&text.join("\n"), "", p, facts)
    }

    /// Commands to offer in the current room.
    pub fn menu(&self, p: &Player, facts: &Facts) -> Vec<&Choice> {
        let (_, room) = self.room(p);
        room.menu
            .iter()
            .filter(|t| Self::all(&t.when, p, facts))
            .collect()
    }

    pub fn say(&self, p: &mut Player, text: &str, facts: &Facts) -> Reply {
        let text = text.trim();
        let command = self.read(text);
        let (here, _) = self.room(p);
        let running: Vec<String> = p.memory.timers.keys().cloned().collect();

        let Some(verb) = command.verb else {
            let card = self.fill(&self.unknown, text, p, facts);
            self.tick(p, &running);
            return Reply {
                card,
                ..Reply::default()
            };
        };
        let act = self.acts.iter().find(|a| {
            (a.room.is_empty() || a.room.iter().any(|r| r == here))
                && a.verb.contains(&verb.id)
                && a.object
                    .as_deref()
                    .is_none_or(|o| command.objects.contains(&o))
                && Self::all(&a.when, p, facts)
        });
        let Some(act) = act else {
            let card = self.fill(&verb.say, text, p, facts);
            self.tick(p, &running);
            return Reply {
                card,
                ..Reply::default()
            };
        };

        p.memory.flags.extend(act.set.iter().cloned());
        p.memory.flags.retain(|f| !act.unset.contains(f));
        self.tick(p, &running);
        for (flag, n) in &act.timer {
            p.memory.timers.insert(flag.clone(), *n);
        }
        if let Some(room) = &act.go {
            p.memory.room = Some(room.clone());
        }
        if act.leave.is_some() {
            p.memory.room = None;
        }
        Reply {
            card: match &act.say {
                Some(say) => self.fill(say, text, p, facts),
                None => self.look(p, facts),
            },
            leave: act.leave.clone(),
            drop: act.drop.clone(),
            send: act.send,
        }
    }

    /// One command has passed for timers that were already running.
    fn tick(&self, p: &mut Player, running: &[String]) {
        for flag in running {
            if let Some(left) = p.memory.timers.get_mut(flag) {
                *left = left.saturating_sub(1);
            }
        }
        p.memory.timers.retain(|_, left| *left > 0);
    }

    fn fill(&self, say: &str, text: &str, p: &Player, facts: &Facts) -> String {
        if !say.contains('{') {
            return say.to_string();
        }
        let has = |id: &str| Self::holds(id, p, facts);
        let things: Vec<&str> = self
            .inventory
            .iter()
            .filter(|(id, _)| has(id))
            .map(|(_, name)| name.as_str())
            .collect();
        let things = match things.is_empty() {
            true => "Пусто".to_string(),
            false => things.join("\n"),
        };
        let text: String = text.chars().take(100).collect();
        let pond = facts.pond.as_ref().map_or("", |(_, lines)| lines);
        // The player's own words go in last, so they can't add placeholders.
        say.replace("{ducks}", &facts.ducks.to_string())
            .replace("{ducks+1}", &(facts.ducks + 1).to_string())
            .replace("{inventory}", &things)
            .replace("{pond}", pond)
            .replace("{text}", &text)
            .trim_end()
            .to_string()
    }

    /// `known` lists conditions that come from outside: items, `ended.story`.
    pub fn validate(
        &self,
        is_place: impl Fn(&str) -> bool,
        known: impl Fn(&str) -> bool,
    ) -> Result<(), String> {
        let conds = |when: &[String], at: &str| {
            let bad = when.iter().map(|c| c.trim_start_matches('!')).find(|c| {
                let set = |a: &Act| a.set.iter().any(|f| f == c) || a.timer.contains_key(*c);
                !matches!(*c, "@boiling" | "@company" | "@pond")
                    && !known(c)
                    && !self.acts.iter().any(set)
            });
            match bad {
                Some(c) => Err(format!("{at}: условие {c:?} никогда не наступит")),
                None => Ok(()),
            }
        };
        let verb = |v: &str, at: &str| match self.verbs.iter().any(|x| x.id == v) {
            true => Ok(()),
            false => Err(format!("{at}: нет глагола {v:?}")),
        };
        let room = |r: &str, at: &str| match self.room.contains_key(r) {
            true => Ok(()),
            false => Err(format!("{at}: нет комнаты {r:?}")),
        };
        room(&self.start, "start")?;
        for (id, o) in &self.object {
            verb(&o.verb, id)?;
        }
        for (id, r) in &self.room {
            if !r.look.iter().any(|t| t.when.is_empty()) {
                return Err(format!("{id}: нужен look без условий"));
            }
            for t in r.look.iter().chain(&r.also) {
                conds(&t.when, id)?;
            }
            for t in &r.menu {
                conds(&t.when, id)?;
            }
            for choice in &r.menu {
                if self.read(&choice.say).verb.is_none() {
                    return Err(format!("{id}: непонятно, что значит {:?}", choice.say));
                }
            }
        }
        for (i, a) in self.acts.iter().enumerate() {
            let at = match &a.say {
                Some(s) => format!("act {:?}", s.lines().next().unwrap_or("")),
                None => format!("act №{}", i + 1),
            };
            if a.verb.is_empty() {
                return Err(format!("{at}: нет глагола"));
            }
            conds(&a.when, &at)?;
            a.verb.iter().try_for_each(|v| verb(v, &at))?;
            a.room.iter().try_for_each(|r| room(r, &at))?;
            if let Some(r) = &a.go {
                room(r, &at)?;
            }
            if let Some(o) = a.object.as_ref().filter(|o| !self.object.contains_key(*o)) {
                return Err(format!("{at}: нет предмета {o:?}"));
            }
            if let Some(p) = a.leave.as_ref().filter(|p| !is_place(p)) {
                return Err(format!("{at}: нет места {p:?}"));
            }
            if a.say.is_none() && a.go.is_none() {
                return Err(format!("{at}: нечего сказать"));
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = r#"
start = "hall"
button = "…"
door = "Дверь"
unknown = "Вы хотите {text}\nСтена не против."
ignore = ["в", "на", "к"]

[[verb]]
id = "look"
words = ["осмотр", "смотр"]
say = "Тут такого нет"
[[verb]]
id = "go"
words = ["войти", "открыть", "идти"]
say = "Некуда"
[[verb]]
id = "take"
words = ["взять", "бер", "возьм"]
say = "Не берётся"
[[verb]]
id = "no"
words = ["нет", "не горит"]
say = "Вас не спрашивали"
[[verb]]
id = "bag"
words = ["инвентарь"]
say = "{inventory}"

[object.rug]
words = ["ковер", "ковр"]
verb = "look"
[object.door6]
words = ["6", "шест"]
verb = "go"
[object.door]
words = ["двер"]
verb = "look"

[inventory]
key = "Ключ"

[room.hall]
look = [{ when = ["key"], say = "Коридор, ключ у вас" }, { say = "Коридор" }]
also = [{ when = ["@company"], say = "Тут кто-то есть" }]
menu = [{ say = "Осмотреть ковёр", title = "Что вы делаете?" }, { when = ["key"], say = "Открыть 6" }]
[room.kitchen]
look = [{ say = "Кухня, уток {ducks}" }]

[[act]]
verb = ["look"]
object = "rug"
room = ["hall"]
say = "Мокрый"
[[act]]
verb = ["take"]
object = "rug"
room = ["hall"]
say = "Под ним ключ"
set = ["key"]
timer = { rush = 2 }
[[act]]
verb = ["go"]
object = "door6"
when = ["key"]
go = "kitchen"
[[act]]
verb = ["go"]
object = "door6"
say = "Вас слышат"
leave = "soup"
"#;

    struct Game {
        world: World,
        memory: Memory,
        facts: Facts,
    }

    impl Game {
        fn new() -> Self {
            let world: World = toml::from_str(SAMPLE).unwrap();
            world.validate(|p| p == "soup", |_| false).unwrap();
            Self {
                world,
                memory: Memory {
                    room: Some("hall".into()),
                    ..Memory::default()
                },
                facts: Facts::default(),
            }
        }

        fn say(&mut self, text: &str) -> Reply {
            let mut p = Player {
                memory: &mut self.memory,
                items: &BTreeSet::new(),
                ended: &BTreeMap::new(),
            };
            self.world.say(&mut p, text, &self.facts)
        }
    }

    #[test]
    fn understands_endings_prepositions_and_shortcuts() {
        let mut g = Game::new();
        for text in [
            "осмотреть ковёр",
            "Осмотри ковер!",
            "посмотреть на ковёр",
            "ковром",
            "осмотр ковра",
        ] {
            let card = g.say(text).card;
            let want = match text {
                // «посмотреть» is not in this small dictionary.
                "посмотреть на ковёр" => {
                    "Вы хотите посмотреть на ковёр\nСтена не против."
                }
                _ => "Мокрый",
            };
            assert_eq!(card, want, "{text}");
        }
        assert_eq!(g.say("не горит").card, "Вас не спрашивали");
        assert_eq!(g.say("осмотреть потолок").card, "Тут такого нет");
        assert_eq!(
            g.say("пылесосить {ducks}").card,
            "Вы хотите пылесосить {ducks}\nСтена не против."
        );
    }

    #[test]
    fn acts_change_rooms_flags_and_the_menu() {
        let mut g = Game::new();
        assert_eq!(g.say("инвентарь").card, "Пусто");
        let out = g.say("войти в 6");
        assert_eq!(
            (out.card.as_str(), out.leave.as_deref()),
            ("Вас слышат", Some("soup"))
        );
        assert_eq!(g.memory.room, None);

        g.memory.room = Some("hall".into());
        assert_eq!(g.say("возьми ковёр").card, "Под ним ключ");
        assert_eq!(g.say("инвентарь").card, "Ключ");
        g.facts.ducks = 7;
        assert_eq!(g.say("к двери 6").card, "Кухня, уток 7");
        g.memory.room = Some("hall".into());
        assert_eq!(g.say("6").card, "Кухня, уток 7");
        assert_eq!(g.memory.room.as_deref(), Some("kitchen"));
    }

    #[test]
    fn timers_wear_off() {
        let mut g = Game::new();
        g.say("взять ковёр");
        g.say("ковёр");
        assert!(g.memory.timers.contains_key("rush"));
        g.say("ковёр");
        assert!(g.memory.timers.is_empty());
    }

    #[test]
    fn rooms_describe_company_and_offer_commands() {
        let mut g = Game::new();
        g.facts.company = true;
        g.memory.flags.insert("key".into());
        let p = Player {
            memory: &mut g.memory,
            items: &BTreeSet::new(),
            ended: &BTreeMap::new(),
        };
        assert_eq!(
            g.world.look(&p, &g.facts),
            "Коридор, ключ у вас\nТут кто-то есть"
        );
        let menu = g.world.menu(&p, &g.facts);
        let says: Vec<&str> = menu.iter().map(|c| c.say.as_str()).collect();
        assert_eq!(says, ["Осмотреть ковёр", "Открыть 6"]);
        assert_eq!(menu[0].title.as_deref(), Some("Что вы делаете?"));
    }

    #[test]
    fn mistakes_are_named() {
        let bad = |from: &str, to: &str| {
            let world: World = toml::from_str(&SAMPLE.replace(from, to)).unwrap();
            world.validate(|p| p == "soup", |_| false).unwrap_err()
        };
        assert!(bad("go = \"kitchen\"", "go = \"attic\"").contains("attic"));
        assert!(bad("leave = \"soup\"", "leave = \"moon\"").contains("moon"));
        assert!(bad("say = \"Осмотреть ковёр\"", "say = \"Фыр\"").contains("Фыр"));
        assert!(bad("when = [\"key\"]", "when = [\"kye\"]").contains("kye"));
    }
}
