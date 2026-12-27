//! The pond — an inline game with one button.
//!
//! The rules live here; places and stories come from a TOML file that is not
//! part of this repository (see [`on_disk_path`]). Without the file the game
//! is simply off.
//!
//! Each player has a [`State`]. A press moves every running story one step
//! and renders a card: the first line is the place's verb, the lines below it
//! belong to the stories. Most presses change nothing.

use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::sync::{Arc, RwLock};

use rand::Rng;

use crate::adventure::{Facts, Memory, Player, Send, World};
use serde::{Deserialize, Serialize};

// ---------- the story file ----------

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pond {
    /// A quiet press starts a story once in this many.
    pub event_every: u32,
    /// The first story starts no later than this press.
    pub first_within: u64,
    /// Where new players begin.
    pub start: String,
    pub place: BTreeMap<String, Place>,
    #[serde(default)]
    pub item: BTreeMap<String, Item>,
    #[serde(rename = "story")]
    pub stories: Vec<Story>,
    /// The rooms behind the door.
    pub adventure: Option<World>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub verb: String,
    pub button: String,
    /// First line for a player looking in from outside.
    pub seen: Option<String>,
    /// Card for standing still; the verb if absent.
    pub wait: Option<String>,
    /// Story that starts on arrival.
    pub story: Option<String>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Item {
    /// Menu label for throwing it to another player.
    pub throw: String,
    pub thrown: String,
    /// Story that ends when the item leaves.
    pub story: String,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Story {
    pub id: String,
    pub place: String,
    /// Chance relative to other stories; 0 never starts by itself.
    #[serde(default)]
    pub weight: u32,
    /// Not before this press.
    #[serde(default)]
    pub after: u64,
    /// Presses before it can start again.
    #[serde(default)]
    pub rest: u64,
    #[serde(default)]
    pub when: Vec<String>,
    /// Starts at `gift_step` when another player throws this item.
    pub gift: Option<String>,
    pub gift_step: Option<String>,
    /// Checked before the current step's own branches.
    #[serde(default)]
    pub branch: Vec<Branch>,
    #[serde(rename = "step")]
    pub steps: Vec<Step>,
}

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Step {
    pub id: String,
    /// Replaces the verb line.
    pub head: Option<String>,
    /// Added under it.
    pub line: Option<String>,
    /// Presses this step stays; 0 stays until a branch leaves it.
    #[serde(default = "one")]
    pub lasts: u32,
    #[serde(default)]
    pub give: Vec<String>,
    /// Stories to end, together with their items.
    #[serde(default)]
    pub stop: Vec<String>,
    /// Place to move to.
    pub go: Option<String>,
    /// Through the door into the adventure's first room.
    #[serde(default)]
    pub enter: bool,
    /// Next step; the following one if absent, `end` to finish.
    pub then: Option<String>,
    #[serde(default)]
    pub branch: Vec<Branch>,
    pub on_wait: Option<String>,
    pub on_move: Option<String>,
}

fn one() -> u32 {
    1
}

/// Conditions: `story`, `story.step`, `ended.story`, `gift.item`, each optionally with a
/// leading `!`. All of them have to hold.
#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Branch {
    pub when: Vec<String>,
    pub to: String,
}

const END: &str = "end";
/// Set once the player has been through the door.
const BEEN: &str = "been";
/// [`Pond::whereabouts`] of everyone in the adventure.
pub const ROOMS: &str = "@rooms";

pub fn parse(src: &str) -> Result<Pond, String> {
    let pond: Pond = toml::from_str(src).map_err(|e| format!("toml: {e}"))?;
    pond.validate()?;
    Ok(pond)
}

impl Pond {
    fn story(&self, id: &str) -> Option<&Story> {
        self.stories.iter().find(|s| s.id == id)
    }

    fn validate(&self) -> Result<(), String> {
        let place = |p: &str, at: &str| match self.place.contains_key(p) {
            true => Ok(()),
            false => Err(format!("{at}: нет места {p:?}")),
        };
        let story = |s: &str, at: &str| match self.story(s) {
            Some(_) => Ok(()),
            None => Err(format!("{at}: нет истории {s:?}")),
        };
        place(&self.start, "start")?;
        if self.event_every == 0 {
            return Err("event_every: должно быть больше нуля".into());
        }
        for (id, p) in &self.place {
            if let Some(s) = &p.story {
                story(s, id)?;
            }
        }
        for (id, i) in &self.item {
            story(&i.story, id)?;
        }
        let mut ids = BTreeSet::new();
        for s in &self.stories {
            if !ids.insert(&s.id) {
                return Err(format!("история {:?} описана дважды", s.id));
            }
            place(&s.place, &s.id)?;
            if s.steps.is_empty() {
                return Err(format!("{}: нет шагов", s.id));
            }
            let step = |to: &str, at: &str| match to == END || s.steps.iter().any(|x| x.id == to) {
                true => Ok(()),
                false => Err(format!("{}.{at}: нет шага {to:?}", s.id)),
            };
            let cond = |c: &String, at: &str| -> Result<(), String> {
                let c = c.trim_start_matches('!');
                if let Some(item) = c.strip_prefix("gift.") {
                    return match self.item.contains_key(item) {
                        true => Ok(()),
                        false => Err(format!("{at}: нет предмета {item:?}")),
                    };
                }
                if let Some(id) = c.strip_prefix("ended.") {
                    return story(id, at);
                }
                let (id, st) = c.split_once('.').unwrap_or((c, ""));
                let other = self
                    .story(id)
                    .ok_or_else(|| format!("{at}: нет истории {id:?}"))?;
                match st.is_empty() || other.steps.iter().any(|x| x.id == st) {
                    true => Ok(()),
                    false => Err(format!("{at}: нет шага {c:?}")),
                }
            };
            s.when.iter().try_for_each(|c| cond(c, &s.id))?;
            match (&s.gift, &s.gift_step) {
                (None, None) => {}
                (Some(g), Some(to)) if self.item.contains_key(g) => step(to, "gift_step")?,
                _ => return Err(format!("{}: gift и gift_step нужны вместе", s.id)),
            }
            for b in &s.branch {
                b.when.iter().try_for_each(|c| cond(c, &s.id))?;
                step(&b.to, "branch")?;
            }
            for x in &s.steps {
                let at = format!("{}.{}", s.id, x.id);
                for b in &x.branch {
                    b.when.iter().try_for_each(|c| cond(c, &at))?;
                    step(&b.to, &x.id)?;
                }
                for to in [&x.then, &x.on_wait, &x.on_move].into_iter().flatten() {
                    step(to, &x.id)?;
                }
                x.stop.iter().try_for_each(|o| story(o, &at))?;
                if x.enter && self.adventure.is_none() {
                    return Err(format!("{at}: enter есть, а adventure нет"));
                }
                if let Some(p) = &x.go {
                    place(p, &at)?;
                }
                if let Some(i) = x.give.iter().find(|i| !self.item.contains_key(*i)) {
                    return Err(format!("{at}: нет предмета {i:?}"));
                }
            }
        }
        if let Some(world) = &self.adventure {
            world.validate(
                |p| self.place.contains_key(p),
                |c| match c.strip_prefix("ended.") {
                    Some(id) => self.story(id).is_some(),
                    None => self.item.contains_key(c),
                },
            )?;
            let unknown = |i: &&String| !self.item.contains_key(*i);
            if let Some(i) = world
                .acts
                .iter()
                .filter_map(|a| a.drop.as_ref())
                .find(unknown)
            {
                return Err(format!("act: нет предмета {i:?}"));
            }
        }
        Ok(())
    }
}

// ---------- a player ----------

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct State {
    pub place: String,
    #[serde(default)]
    pub presses: u64,
    #[serde(default)]
    pub items: BTreeSet<String>,
    /// Running stories by id.
    #[serde(default)]
    pub threads: BTreeMap<String, Thread>,
    /// Press on which a story last ended.
    #[serde(default)]
    pub ended: BTreeMap<String, u64>,
    /// The adventure; outlives trips back to the pond.
    #[serde(default)]
    pub memory: Memory,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Thread {
    pub step: String,
    pub left: u32,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Action {
    Move,
    Wait,
    Throw(String),
    /// Back through the door.
    Door,
}

impl Action {
    pub fn id(&self) -> String {
        match self {
            Self::Move => "move".to_string(),
            Self::Wait => "wait".to_string(),
            Self::Throw(item) => format!("throw.{item}"),
            Self::Door => "door".to_string(),
        }
    }
}

/// What a press would do. Nothing is applied until the player picks it.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Outcome {
    pub state: State,
    pub card: String,
    /// Item to hand to another player.
    #[serde(default)]
    pub thrown: Option<String>,
    /// To the one seen from the rooms, not to anyone.
    #[serde(default)]
    pub to_neighbour: bool,
    /// The offered gift was used up.
    #[serde(default)]
    pub took_gift: bool,
}

impl Pond {
    pub fn newcomer(&self) -> State {
        State {
            place: self.start.clone(),
            presses: 0,
            items: BTreeSet::new(),
            threads: BTreeMap::new(),
            ended: BTreeMap::new(),
            memory: Memory::default(),
        }
    }

    /// The rooms, if that is where the player is.
    pub fn rooms(&self, state: &State) -> Option<&World> {
        state.memory.room.as_ref().and(self.adventure.as_ref())
    }

    /// Where storage says the player is.
    pub fn whereabouts<'s>(&self, state: &'s State) -> &'s str {
        match state.memory.room {
            Some(_) => ROOMS,
            None => &state.place,
        }
    }

    /// Lines another player would see looking at this one.
    pub fn seen_from_outside(&self, state: &State) -> String {
        let p = Press::new(self, state, None);
        let seen = self.place_of(state).seen.as_deref();
        let lines: Vec<&str> = seen.into_iter().chain(p.lines()).collect();
        lines.join("\n")
    }

    /// Commands the current room offers.
    pub fn room_menu(&self, state: &State, facts: &Facts) -> Vec<String> {
        let Some(world) = self.rooms(state) else {
            return Vec::new();
        };
        let mut memory = state.memory.clone();
        let player = Player {
            memory: &mut memory,
            items: &state.items,
            ended: &state.ended,
        };
        let menu = world.menu(&player, facts);
        menu.into_iter().map(str::to_string).collect()
    }

    /// Answer a typed command. `None` outside the rooms.
    pub fn say(&self, state: &State, text: &str, facts: &Facts) -> Option<Outcome> {
        let world = self.rooms(state)?;
        let mut memory = state.memory.clone();
        let reply = world.say(
            &mut Player {
                memory: &mut memory,
                items: &state.items,
                ended: &state.ended,
            },
            text,
            facts,
        );
        let mut p = Press::new(self, state, None);
        p.state.presses += 1;
        p.state.memory = memory;
        if let Some(item) = reply.drop.as_deref().and_then(|i| self.item.get(i)) {
            p.stop(&item.story);
        }
        if let Some(place) = &reply.leave {
            p.arrive(place);
        }
        Some(Outcome {
            state: p.state,
            card: reply.card,
            thrown: reply.drop.filter(|_| reply.send.is_some()),
            to_neighbour: reply.send == Some(Send::Neighbour),
            took_gift: false,
        })
    }

    /// Menu entries for this state: action and label.
    pub fn menu(&self, state: &State) -> Vec<(Action, String)> {
        let mut out = vec![
            (Action::Move, self.place_of(state).button.clone()),
            (Action::Wait, "Замереть".to_string()),
        ];
        for id in &state.items {
            if let Some(item) = self.item.get(id) {
                out.push((Action::Throw(id.clone()), item.throw.clone()));
            }
        }
        if let Some(world) = self.adventure.as_ref().filter(|_| self.door_open(state)) {
            out.push((Action::Door, world.door.clone()));
        }
        out
    }

    /// Found the door before and is standing in the pond.
    fn door_open(&self, state: &State) -> bool {
        state.memory.flags.contains(BEEN) && state.place == self.start
    }

    /// A place where someone is stuck until this item falls on them.
    pub fn waiting_for(&self, item: &str) -> Option<&str> {
        let cond = format!("gift.{item}");
        self.stories
            .iter()
            .find(|s| s.branch.iter().any(|b| b.when.contains(&cond)))
            .map(|s| s.place.as_str())
    }

    pub fn button(&self, state: &State) -> &str {
        match self.rooms(state) {
            Some(world) => &world.button,
            None => &self.place_of(state).button,
        }
    }

    /// A player may be standing somewhere a newer file no longer has.
    fn place_of(&self, state: &State) -> &Place {
        self.place
            .get(&state.place)
            .unwrap_or_else(|| &self.place[&self.start])
    }

    /// Play one press. `gift` is an item another player threw to this one.
    pub fn press(
        &self,
        state: &State,
        action: &Action,
        gift: Option<&str>,
        rng: &mut impl Rng,
    ) -> Outcome {
        let mut p = Press::new(self, state, gift);
        if !self.place.contains_key(&p.state.place) {
            p.state.place = self.start.clone();
        }
        p.state.presses += 1;
        let mut thrown = None;

        if let (Action::Door, true, Some(world)) =
            (action, self.door_open(&p.state), &self.adventure)
        {
            p.state.memory.room = Some(world.start.clone());
            let card = world.look(
                &Player {
                    memory: &mut p.state.memory.clone(),
                    items: &p.state.items,
                    ended: &p.state.ended,
                },
                &Facts::default(),
            );
            return Outcome {
                state: p.state,
                card,
                thrown: None,
                to_neighbour: false,
                took_gift: false,
            };
        }
        if let Action::Throw(id) = action {
            if let (true, Some(item)) = (p.state.items.contains(id), self.item.get(id)) {
                p.stop(&item.story);
                p.state.items.remove(id);
                p.head = Some(item.thrown.clone());
                thrown = Some(id.clone());
            }
        }
        if *action == Action::Wait {
            p.wait();
        } else {
            p.advance();
            if thrown.is_none() && p.head.is_none() {
                p.maybe_start(rng);
            }
        }

        let place = self.place_of(&p.state);
        let mut card = p.head.take().unwrap_or_else(|| {
            match (&place.wait, action) {
                (Some(w), Action::Wait) => w,
                _ => &place.verb,
            }
            .clone()
        });
        // Nothing from the pond follows through the door.
        let lines = match p.state.memory.room {
            Some(_) => Vec::new(),
            None => p.lines(),
        };
        for line in lines {
            card.push('\n');
            card.push_str(line);
        }
        Outcome {
            state: p.state,
            card,
            thrown,
            to_neighbour: false,
            took_gift: p.took_gift,
        }
    }
}

/// One press in progress.
struct Press<'p> {
    pond: &'p Pond,
    state: State,
    gift: Option<String>,
    took_gift: bool,
    head: Option<String>,
}

impl<'p> Press<'p> {
    fn new(pond: &'p Pond, state: &State, gift: Option<&str>) -> Self {
        Self {
            pond,
            state: state.clone(),
            gift: gift.map(str::to_string),
            took_gift: false,
            head: None,
        }
    }

    /// Move to a place and start the story that greets there.
    fn arrive(&mut self, place: &str) {
        self.state.place = place.to_string();
        let greeting = self.pond.place.get(place).and_then(|p| p.story.as_deref());
        if let Some(story) = greeting.and_then(|id| self.pond.story(id)) {
            self.enter(story, &story.steps[0].id);
        }
    }

    /// Stories running where the player is, in file order.
    fn here(&self) -> Vec<&'p Story> {
        let pond = self.pond;
        pond.stories
            .iter()
            .filter(|s| s.place == self.state.place && self.state.threads.contains_key(&s.id))
            .collect()
    }

    fn step(&self, story: &'p Story) -> Option<&'p Step> {
        let at = &self.state.threads.get(&story.id)?.step;
        story.steps.iter().find(|s| s.id == *at)
    }

    fn lines(&self) -> Vec<&'p str> {
        self.here()
            .into_iter()
            .filter_map(|s| self.step(s)?.line.as_deref())
            .collect()
    }

    /// Standing still: time stops, unless a step is waiting for exactly that.
    fn wait(&mut self) {
        for story in self.here() {
            if let Some(to) = self.step(story).and_then(|s| s.on_wait.as_deref()) {
                self.enter(story, to);
            }
        }
    }

    fn advance(&mut self) {
        let place = self.state.place.clone();
        for story in self.here() {
            // An earlier story may have ended this one or moved the player.
            if self.state.place != place || !self.state.threads.contains_key(&story.id) {
                continue;
            }
            let Some(step) = self.step(story) else {
                // The file changed under a running story.
                self.state.threads.remove(&story.id);
                continue;
            };
            if let Some(to) = &step.on_move {
                self.enter(story, to);
                continue;
            }
            let branch = story
                .branch
                .iter()
                .chain(&step.branch)
                .find(|b| b.when.iter().all(|c| self.holds(c)));
            if let Some(b) = branch {
                if b.when.iter().any(|c| c.starts_with("gift.")) {
                    self.took_gift = true;
                    self.gift = None;
                }
                self.enter(story, &b.to);
                continue;
            }
            if step.lasts == 0 {
                continue;
            }
            let left = &mut self.state.threads.get_mut(&story.id).unwrap().left;
            *left = left.saturating_sub(1);
            if *left == 0 {
                let next = step.then.as_deref().unwrap_or_else(|| {
                    let i = story.steps.iter().position(|s| s.id == step.id).unwrap();
                    story.steps.get(i + 1).map_or(END, |s| &s.id)
                });
                self.enter(story, next);
            }
        }
    }

    fn holds(&self, cond: &str) -> bool {
        let (want, cond) = match cond.strip_prefix('!') {
            Some(c) => (false, c),
            None => (true, cond),
        };
        let is = if let Some(item) = cond.strip_prefix("gift.") {
            self.gift.as_deref() == Some(item)
        } else if let Some(story) = cond.strip_prefix("ended.") {
            self.state.ended.contains_key(story)
        } else {
            let (story, step) = cond.split_once('.').unwrap_or((cond, ""));
            self.state
                .threads
                .get(story)
                .is_some_and(|t| step.is_empty() || t.step == step)
        };
        is == want
    }

    fn enter(&mut self, story: &'p Story, to: &str) {
        let Some(step) = story.steps.iter().find(|s| s.id == to) else {
            self.stop(&story.id);
            return;
        };
        self.state.threads.insert(
            story.id.clone(),
            Thread {
                step: step.id.clone(),
                left: step.lasts,
            },
        );
        self.state.items.extend(step.give.iter().cloned());
        for other in &step.stop {
            self.stop(other);
        }
        if let Some(head) = &step.head {
            self.head = Some(head.clone());
        }
        if let Some(place) = &step.go {
            self.arrive(place);
        }
        if let Some(world) = self.pond.adventure.as_ref().filter(|_| step.enter) {
            self.state.memory.room = Some(world.start.clone());
            self.state.memory.flags.insert(BEEN.to_string());
        }
    }

    /// End a story and drop the items that belong to it.
    fn stop(&mut self, id: &str) {
        if self.state.threads.remove(id).is_some() {
            self.state.ended.insert(id.to_string(), self.state.presses);
        }
        let items = &self.pond.item;
        self.state
            .items
            .retain(|i| items.get(i).is_some_and(|item| item.story != id));
    }

    fn maybe_start(&mut self, rng: &mut impl Rng) {
        let pond = self.pond;
        let can = |s: &&Story| {
            s.place == self.state.place
                && !self.state.threads.contains_key(&s.id)
                && s.when.iter().all(|c| self.holds(c))
        };
        let gifted = pond
            .stories
            .iter()
            .filter(can)
            .find(|s| s.gift.is_some() && s.gift == self.gift);
        if let Some((story, to)) = gifted.and_then(|s| Some((s, s.gift_step.as_deref()?))) {
            self.took_gift = true;
            self.enter(story, to);
            return;
        }

        let untouched = self.state.threads.is_empty() && self.state.ended.is_empty();
        let due = untouched && self.state.presses >= pond.first_within;
        if !due && rng.gen_range(0..pond.event_every) != 0 {
            return;
        }
        let presses = self.state.presses;
        let ready: Vec<&Story> = pond
            .stories
            .iter()
            .filter(can)
            .filter(|s| s.weight > 0 && presses >= s.after)
            .filter(|s| {
                let ended = self.state.ended.get(&s.id);
                ended.is_none_or(|e| presses >= e + s.rest)
            })
            .collect();
        let total: u32 = ready.iter().map(|s| s.weight).sum();
        if total == 0 {
            return;
        }
        let mut roll = rng.gen_range(0..total);
        for story in ready {
            if roll < story.weight {
                self.enter(story, &story.steps[0].id);
                return;
            }
            roll -= story.weight;
        }
    }
}

// ---------- the live file ----------

static LIVE: RwLock<Option<Arc<Pond>>> = RwLock::new(None);

/// `$MALLARD_POND_PATH`, `pond.toml` in the working directory by default.
pub fn on_disk_path() -> PathBuf {
    std::env::var_os("MALLARD_POND_PATH")
        .map(PathBuf::from)
        .unwrap_or_else(|| PathBuf::from("pond.toml"))
}

pub fn current() -> Option<Arc<Pond>> {
    LIVE.read().unwrap().clone()
}

/// Load the file from disk. A missing file turns the game off; a broken one
/// leaves whatever was running.
pub fn reload() -> Result<Option<usize>, String> {
    let path = on_disk_path();
    if !path.exists() {
        *LIVE.write().unwrap() = None;
        return Ok(None);
    }
    let src = std::fs::read_to_string(&path).map_err(|e| format!("{}: {e}", path.display()))?;
    let pond = parse(&src)?;
    let n = pond.stories.len();
    *LIVE.write().unwrap() = Some(Arc::new(pond));
    Ok(Some(n))
}

/// Check, save and switch to an uploaded file.
pub fn replace(src: &str) -> Result<Option<usize>, String> {
    parse(src)?;
    let path = on_disk_path();
    // Written next to the target first, so a crash can't leave half a file.
    let tmp = path.with_extension("toml.new");
    std::fs::write(&tmp, src)
        .and_then(|()| std::fs::rename(&tmp, &path))
        .map_err(|e| format!("{}: {e}", path.display()))?;
    reload()
}

#[cfg(test)]
mod tests {
    use super::*;
    use rand::{rngs::StdRng, SeedableRng};

    const SAMPLE: &str = r#"
event_every = 1000000
first_within = 2
start = "pond"

[place.pond]
verb = "Вы плаваете"
button = "Плавать"
wait = "Вы стоите"

[place.pot]
verb = "Вы варитесь"
button = "Вариться"
story = "pot"

[item.bread]
throw = "Бросить"
thrown = "Вы бросили хлеб"
story = "bread"

[[story]]
id = "bread"
place = "pond"
weight = 1
gift = "bread"
gift_step = "fell"
[[story.step]]
id = "found"
head = "Вы нашли хлеб"
give = ["bread"]
then = "dry"
[[story.step]]
id = "fell"
head = "Упал хлеб"
give = ["bread"]
[[story.step]]
id = "dry"
line = "Хлеб"
lasts = 2
[[story.step]]
id = "gone"
line = "Хлеба нет"
stop = ["bread"]

[[story]]
id = "seal"
place = "pond"
[[story.step]]
id = "near"
line = "Рядом тюлень"
lasts = 0
branch = [{ when = ["bread.dry"], to = "eats" }]
[[story.step]]
id = "eats"
line = "Тюлень доволен"
stop = ["bread"]
then = "near"

[[story]]
id = "cook"
place = "pond"
[[story.step]]
id = "looks"
head = "Повар смотрит"
on_wait = "lost"
on_move = "caught"
[[story.step]]
id = "lost"
head = "Повар сбился"
then = "end"
[[story.step]]
id = "caught"
stop = ["bread", "cook"]
go = "pot"

[[story]]
id = "pot"
place = "pot"
branch = [{ when = ["gift.bread"], to = "saved" }]
[[story.step]]
id = "boil"
lasts = 0
[[story.step]]
id = "saved"
head = "В суп упал хлеб"
go = "pond"
stop = ["pot"]
"#;

    struct Game {
        pond: Pond,
        state: State,
        rng: StdRng,
    }

    impl Game {
        fn new() -> Self {
            let pond = parse(SAMPLE).unwrap();
            Self {
                state: pond.newcomer(),
                pond,
                rng: StdRng::seed_from_u64(1),
            }
        }

        fn with(mut self, story: &str, step: &str) -> Self {
            let step = Thread {
                step: step.into(),
                left: 1,
            };
            self.state.threads.insert(story.into(), step);
            self
        }

        fn act(&mut self, action: Action, gift: Option<&str>) -> Outcome {
            let out = self.pond.press(&self.state, &action, gift, &mut self.rng);
            self.state = out.state.clone();
            out
        }

        fn go(&mut self) -> String {
            self.act(Action::Move, None).card
        }
    }

    #[test]
    fn first_find_is_guaranteed_and_a_story_plays_through() {
        let mut g = Game::new();
        assert_eq!(g.go(), "Вы плаваете");
        assert_eq!(g.go(), "Вы нашли хлеб");
        assert_eq!(g.go(), "Вы плаваете\nХлеб");
        assert_eq!(g.go(), "Вы плаваете\nХлеб");
        assert!(g.state.items.contains("bread"));
        g.go();
        assert!(g.state.items.is_empty());
        assert_eq!(g.go(), "Вы плаваете");
        assert!(g.state.threads.is_empty());
    }

    #[test]
    fn waiting_stops_time() {
        let mut g = Game::new().with("bread", "dry");
        for _ in 0..5 {
            assert_eq!(g.act(Action::Wait, None).card, "Вы стоите\nХлеб");
        }
        assert!(g.state.threads.contains_key("bread"));
    }

    #[test]
    fn stories_see_each_other() {
        let mut g = Game::new().with("seal", "near").with("bread", "dry");
        g.state.threads.get_mut("bread").unwrap().left = 2;
        g.state.items.insert("bread".into());
        assert_eq!(g.go(), "Вы плаваете\nТюлень доволен");
        assert!(g.state.items.is_empty());
        assert_eq!(g.go(), "Вы плаваете\nРядом тюлень");
    }

    #[test]
    fn cook_reacts_to_moving_and_standing_still() {
        let mut g = Game::new().with("cook", "looks");
        assert_eq!(g.act(Action::Wait, None).card, "Повар сбился");
        assert_eq!(g.go(), "Вы плаваете");

        let mut g = Game::new().with("cook", "looks").with("seal", "near");
        assert_eq!(g.go(), "Вы варитесь");
        assert_eq!(g.state.place, "pot");
        // The seal stays behind in the pond.
        assert_eq!(g.go(), "Вы варитесь");
        let out = g.act(Action::Move, Some("bread"));
        assert_eq!(out.card, "В суп упал хлеб\nРядом тюлень");
        assert!(out.took_gift);
        assert_eq!(g.state.place, "pond");
        assert!(!g.state.threads.contains_key("pot"));
    }

    #[test]
    fn bread_can_be_thrown_and_caught() {
        let mut g = Game::new().with("bread", "dry");
        g.state.items.insert("bread".into());
        assert_eq!(g.pond.menu(&g.state).len(), 3);
        let out = g.act(Action::Throw("bread".into()), None);
        assert_eq!(out.card, "Вы бросили хлеб");
        assert_eq!(out.thrown.as_deref(), Some("bread"));
        assert_eq!(g.pond.menu(&g.state).len(), 2);
        // Nothing left to throw.
        let out = g.act(Action::Throw("bread".into()), None);
        assert_eq!(out.thrown, None);

        let out = Game::new().act(Action::Move, Some("bread"));
        assert_eq!((out.card.as_str(), out.took_gift), ("Упал хлеб", true));
    }

    #[test]
    fn mistakes_in_the_file_are_named() {
        let broken = SAMPLE.replace("then = \"near\"", "then = \"nowhere\"");
        assert!(parse(&broken).unwrap_err().contains("nowhere"));
        let broken = SAMPLE.replace("bread.dry", "bread.stale");
        assert!(parse(&broken).unwrap_err().contains("bread.stale"));
        let broken = SAMPLE.replace("go = \"pot\"", "go = \"moon\"");
        assert!(parse(&broken).unwrap_err().contains("moon"));
    }

    #[test]
    fn a_changed_file_does_not_strand_players() {
        let mut g = Game::new().with("bread", "removed_step");
        g.state.place = "removed_place".into();
        assert_eq!(g.go(), "Вы плаваете");
        assert_eq!(g.state.place, "pond");
    }
}
