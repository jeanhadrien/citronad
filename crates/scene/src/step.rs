//! Tutorial steps: a scene, what the player must do in it, what fails the
//! attempt, and a solution the lab checks. Times are in seconds.
//!
//! ```toml
//! [[step]]
//! message = "Reach the squares."    # shown before the ride, over the frozen scene
//! objective = "Reach the squares"   # shown while riding
//! show_keys = true                  # optional: draw the turn keys on screen
//! timeout = 20                      # seconds from the start of the ride
//! solution = ["2.9 left"]           # optional: moves that pass (lab check)
//! must_fail = [["1.5 left"]]        # optional: near misses that must not pass
//! goal = { kind = "reach", areas = [[300, 200, 600, 500]] }  # in this order
//! # or { kind = "rubber_spent_then_alive" }, { kind = "kill", rider = "bot" }
//! fail = { leave = [-900, -900, 900, 900], rider_dead = ["guide"] }  # optional
//! # Optional: what to say instead of `message` after a fail of that kind.
//! hint = { crash = "...", trail = "...", timeout = "..." }
//!
//! [step.pause]                      # optional: the step is played twice, first
//! rubber_below = 0.6                # with a freeze when rubber falls below this
//! message = "Turn {left} or {right}!"  # share (a turn ends it), then without
//! after = "Well turned!"            # the objective once the freeze is over
//! solo = "Now without help."        # the message of the second ride
//!
//! [step.physics]                    # optional `SimParams` overrides, for every
//! trail_max_length = 30             # rider of the step
//!
//! [step.scene]                      # a `Scene`, times in seconds
//! [[step.scene.rider]]
//! name = "player"                   # the rider the human plays
//! at = [-500, -400]
//! heading = "+x"
//! ```
//!
//! Texts may name the player's keys: `{left}`, `{right}`, `{brake}`.
//!
//! Death and timeout always fail. [`Judge`] decides an attempt from rider
//! states each tick; every runner (`game`, `lab`) feeds the same one.

use std::collections::BTreeMap;

use glam::Vec2;
use serde::Deserialize;
use shared::{ArenaSize, SimParams};
use toml::Table;

use crate::{Action, Scene, Time, parse_script};

/// The scene rider the human plays.
pub const PLAYER: &str = "player";
/// Every runner places a step's scene with this seed (`Scene::place`): the
/// same spawns at every attempt, in `game` as in `lab`.
pub const SEED: u64 = 0;
/// How long the player must stay alive after a wall contact ends.
pub const SURVIVE_SECS: f64 = 1.5;
const SURVIVE_TICKS: u32 = (SURVIVE_SECS * shared::TICK_HZ) as u32;

/// What a text may hold in braces: the player's keys for an action.
const KEY_NAMES: [&str; 3] = ["{left}", "{right}", "{brake}"];

/// The tutorial the client ships.
pub const BUILTIN: &str = include_str!("../tutorials/basics.toml");

/// An axis-aligned area of the arena.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Area {
    pub min: Vec2,
    pub max: Vec2,
}

impl Area {
    /// From two opposite corners `[x1, y1, x2, y2]`, in any order.
    fn from_corners([x1, y1, x2, y2]: [f32; 4]) -> Self {
        let (a, b) = (Vec2::new(x1, y1), Vec2::new(x2, y2));
        Self {
            min: a.min(b),
            max: a.max(b),
        }
    }

    pub fn contains(&self, p: Vec2) -> bool {
        p.cmpge(self.min).all() && p.cmple(self.max).all()
    }
}

#[derive(Clone, Debug)]
pub struct Step {
    /// Shown before the ride.
    pub message: String,
    /// Shown while riding.
    pub objective: String,
    /// Draw the turn keys on screen.
    pub show_keys: bool,
    /// Ticks the player has, counted from placement.
    pub timeout: u32,
    pub goal: Goal,
    pub fails: Fails,
    pub hints: Hints,
    pub pause: Option<Pause>,
    /// The player's script that passes, counted from placement. Empty for a
    /// step only tuned by hand.
    pub solution: BTreeMap<u32, Action>,
    /// Near misses: player scripts that must not pass (lab check).
    pub must_fail: Vec<BTreeMap<u32, Action>>,
    pub scene: Scene,
    /// Index of the [`PLAYER`] rider in `scene.riders`.
    pub player: usize,
    /// The physics of every rider of the step. Only for forgiving a mistake or
    /// leaving out what is not taught yet, never for another feel.
    pub physics: SimParams,
}

impl Step {
    /// What to say before the attempt that follows `fail`, if the step has
    /// something to say about it.
    pub fn hint(&self, fail: &Fail) -> Option<&str> {
        match fail {
            Fail::Crash => &self.hints.crash,
            Fail::Trail(_) => &self.hints.trail,
            Fail::Timeout => &self.hints.timeout,
            Fail::Leave | Fail::RiderDead(_) => &None,
        }
        .as_deref()
    }
}

/// The freeze in the middle of a ride. A step that has one is played twice:
/// with it, then without.
#[derive(Clone, Debug, PartialEq, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pause {
    /// Freeze once the player's rubber is below this share of full.
    pub rubber_below: f32,
    pub message: String,
    /// The objective once the freeze is over.
    pub after: String,
    /// The message before the ride without the freeze.
    pub solo: String,
}

impl Pause {
    pub fn due(&self, player: &RiderState, physics: &SimParams) -> bool {
        player.alive && player.rubber < self.rubber_below * physics.base_rubber
    }
}

/// What to say after a fail, by its kind.
#[derive(Clone, Debug, Default, PartialEq, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Hints {
    /// On a wall or the player's own trail.
    pub crash: Option<String>,
    /// On another rider's trail.
    pub trail: Option<String>,
    pub timeout: Option<String>,
}

#[derive(Clone, Debug, PartialEq)]
pub enum Goal {
    /// The player's head inside each area, in order.
    Reach { areas: Vec<Area> },
    /// The player lost rubber against an obstacle, then stayed alive
    /// `SURVIVE_SECS` after the contact ended.
    RubberSpentThenAlive,
    /// `rider` died on the player's trail.
    Kill { rider: String },
}

/// Fail conditions on top of death and timeout.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Fails {
    /// The player must stay inside this area.
    pub leave: Option<Area>,
    /// These riders must stay alive.
    pub rider_dead: Vec<String>,
}

/// Why an attempt failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Fail {
    /// The player died on a wall or its own trail.
    Crash,
    /// The player died on this rider's trail.
    Trail(String),
    Timeout,
    Leave,
    RiderDead(String),
}

impl Fail {
    pub fn label(&self) -> String {
        match self {
            Self::Crash => "You crashed.".into(),
            Self::Trail(name) => format!("You crashed into {name}'s trail."),
            Self::Timeout => "Out of time.".into(),
            Self::Leave => "You left the area.".into(),
            Self::RiderDead(name) => format!("{name} crashed."),
        }
    }
}

/// The player as a runner sees it at the end of a tick.
#[derive(Clone, Copy, Debug)]
pub struct RiderState {
    pub alive: bool,
    pub position: Vec2,
    /// In the rubber zone of an obstacle ahead (the sim's `IsColliding`).
    pub colliding: bool,
    pub rubber: f32,
}

/// A death this tick: `killer` owns the trail the victim died on, if any.
#[derive(Clone, Copy, Debug)]
pub struct Death<'a> {
    pub victim: &'a str,
    pub killer: Option<&'a str>,
}

/// Decides one attempt. Feed it once per simulated tick from placement.
#[derive(Clone, Debug)]
pub struct Judge {
    goal: Goal,
    fails: Fails,
    timeout: u32,
    /// Ticks observed.
    ticks: u32,
    /// How many areas of a `Reach` goal are behind the player.
    reached: usize,
    /// Ticks since the last contact that cost rubber, once there was one.
    since_contact: Option<u32>,
    /// The player's rubber at the previous tick.
    rubber: Option<f32>,
}

impl Judge {
    pub fn new(step: &Step) -> Self {
        Self {
            goal: step.goal.clone(),
            fails: step.fails.clone(),
            timeout: step.timeout,
            ticks: 0,
            reached: 0,
            since_contact: None,
            rubber: None,
        }
    }

    pub fn ticks_left(&self) -> u32 {
        self.timeout.saturating_sub(self.ticks)
    }

    /// The area to go to now, if the goal has one.
    pub fn area(&self) -> Option<Area> {
        match &self.goal {
            Goal::Reach { areas } => areas.get(self.reached).copied(),
            _ => None,
        }
    }

    /// Judge the end of one tick from the player's state and the tick's
    /// deaths. `None` while the attempt goes on.
    pub fn observe(&mut self, player: &RiderState, deaths: &[Death]) -> Option<Result<(), Fail>> {
        self.ticks += 1;
        // The edge of the rubber zone can count as contact with nothing paid.
        let paid = player.colliding && self.rubber.is_some_and(|before| player.rubber < before);
        self.rubber = Some(player.rubber);
        if !player.alive {
            let killer = deaths
                .iter()
                .find(|d| d.victim == PLAYER)
                .and_then(|d| d.killer);
            return Some(Err(
                killer.map_or(Fail::Crash, |name| Fail::Trail(name.to_owned()))
            ));
        }
        if let Some(name) = self
            .fails
            .rider_dead
            .iter()
            .find(|name| deaths.iter().any(|d| d.victim == name.as_str()))
        {
            return Some(Err(Fail::RiderDead(name.clone())));
        }
        if self
            .fails
            .leave
            .is_some_and(|area| !area.contains(player.position))
        {
            return Some(Err(Fail::Leave));
        }
        let passed = match &self.goal {
            Goal::Reach { areas } => {
                if areas
                    .get(self.reached)
                    .is_some_and(|area| area.contains(player.position))
                {
                    self.reached += 1;
                }
                self.reached == areas.len()
            }
            Goal::RubberSpentThenAlive => {
                // Survival counts from the end of the contact.
                if paid {
                    self.since_contact = Some(0);
                } else if let Some(ticks) = &mut self.since_contact
                    && !player.colliding
                {
                    *ticks += 1;
                }
                self.since_contact.is_some_and(|t| t >= SURVIVE_TICKS)
            }
            Goal::Kill { rider } => deaths
                .iter()
                .any(|d| d.victim == rider.as_str() && d.killer == Some(PLAYER)),
        };
        if passed {
            return Some(Ok(()));
        }
        (self.ticks >= self.timeout).then_some(Err(Fail::Timeout))
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFile {
    step: Vec<RawStep>,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RawStep {
    message: String,
    objective: String,
    #[serde(default)]
    show_keys: bool,
    timeout: f64,
    goal: RawGoal,
    #[serde(default)]
    fail: RawFails,
    #[serde(default)]
    hint: Hints,
    #[serde(default)]
    pause: Option<Pause>,
    #[serde(default)]
    physics: SimParams,
    #[serde(default)]
    solution: Vec<String>,
    #[serde(default)]
    must_fail: Vec<Vec<String>>,
    scene: Table,
}

#[derive(Deserialize)]
#[serde(tag = "kind", rename_all = "snake_case", deny_unknown_fields)]
enum RawGoal {
    Reach { areas: Vec<[f32; 4]> },
    // A struct variant: a unit variant would ignore unknown keys.
    RubberSpentThenAlive {},
    Kill { rider: String },
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct RawFails {
    #[serde(default)]
    leave: Option<[f32; 4]>,
    #[serde(default)]
    rider_dead: Vec<String>,
}

/// Parse and check a step file for the default arena: at least one step,
/// scene limits under the step's physics, one `player` rider with neither bot nor script,
/// areas inside the arena, a freeze that can happen, and names and keys that
/// exist.
pub fn parse(text: &str) -> Result<Vec<Step>, String> {
    let file: RawFile = toml::from_str(text).map_err(|e| e.to_string())?;
    if file.step.is_empty() {
        return Err("no [[step]]".into());
    }
    file.step
        .into_iter()
        .enumerate()
        .map(|(i, raw)| raw.resolve().map_err(|e| format!("step {}: {e}", i + 1)))
        .collect()
}

impl RawStep {
    fn resolve(self) -> Result<Step, String> {
        // The tutorial never reads a tuning source: its steps are written
        // for the compiled defaults.
        let size = ArenaSize::default();
        let scene = Scene::from_table(self.scene, Time::Seconds)?;
        scene.check_limits(size, &self.physics)?;
        let index = scene
            .riders
            .iter()
            .position(|rider| rider.name == PLAYER)
            .ok_or(format!("no rider named {PLAYER:?}"))?;
        let player = &scene.riders[index];
        if player.bot.is_some() || !player.script.is_empty() {
            return Err(format!(
                "{PLAYER:?} is played by the human: no bot, no script"
            ));
        }
        let pause = self.pause.as_ref();
        if let Some(pause) = pause
            && !(pause.rubber_below > 0.0 && pause.rubber_below < 1.0)
        {
            return Err("pause.rubber_below must be between 0 and 1".into());
        }
        let hints = [&self.hint.crash, &self.hint.trail, &self.hint.timeout];
        for text in [&self.message, &self.objective]
            .into_iter()
            .chain(
                pause
                    .into_iter()
                    .flat_map(|p| [&p.message, &p.after, &p.solo]),
            )
            .chain(hints.into_iter().flatten())
        {
            check_keys(text)?;
        }
        let timeout = Time::Seconds.ticks(self.timeout)?;
        if timeout == 0 {
            return Err("timeout must be above 0".into());
        }
        let half = Vec2::new(size.width, size.height) * 0.5;
        let area = |corners: [f32; 4]| {
            let area = Area::from_corners(corners);
            let inside = area.min.cmpge(-half).all() && area.max.cmple(half).all();
            if !(area.min.cmplt(area.max).all() && inside) {
                return Err(format!("area {corners:?} is empty or leaves the arena"));
            }
            Ok(area)
        };
        let other = |name: &str| {
            if name == PLAYER || !scene.riders.iter().any(|rider| rider.name == name) {
                return Err(format!("{name:?} is not a rider other than the player"));
            }
            Ok(())
        };
        let goal = match self.goal {
            RawGoal::Reach { areas } if areas.is_empty() => {
                return Err("a reach goal needs an area".into());
            }
            RawGoal::Reach { areas } => Goal::Reach {
                areas: areas.into_iter().map(area).collect::<Result<_, _>>()?,
            },
            RawGoal::RubberSpentThenAlive {} => Goal::RubberSpentThenAlive,
            RawGoal::Kill { rider } => {
                other(&rider)?;
                if self.fail.rider_dead.contains(&rider) {
                    return Err(format!("{rider:?} is both the kill and a rider_dead fail"));
                }
                Goal::Kill { rider }
            }
        };
        for name in &self.fail.rider_dead {
            other(name)?;
        }
        let fails = Fails {
            leave: self.fail.leave.map(area).transpose()?,
            rider_dead: self.fail.rider_dead,
        };
        Ok(Step {
            message: self.message,
            objective: self.objective,
            show_keys: self.show_keys,
            timeout,
            goal,
            fails,
            hints: self.hint,
            pause: self.pause,
            solution: parse_script(PLAYER, &self.solution, Time::Seconds)?,
            must_fail: self
                .must_fail
                .iter()
                .map(|script| parse_script(PLAYER, script, Time::Seconds))
                .collect::<Result<_, _>>()?,
            scene,
            player: index,
            physics: self.physics,
        })
    }
}

/// The braces of `text` hold only [`KEY_NAMES`].
fn check_keys(text: &str) -> Result<(), String> {
    let rest = KEY_NAMES
        .iter()
        .fold(text.to_owned(), |rest, key| rest.replace(key, ""));
    if rest.contains(['{', '}']) {
        return Err(format!("unknown key name in {text:?}"));
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    const PLAYER_SCENE: &str =
        "[step.scene]\n[[step.scene.rider]]\nname = \"player\"\nat = [0, 0]\nheading = \"+x\"\n";

    fn step(goal: &str, extra: &str) -> Result<Vec<Step>, String> {
        parse(&format!(
            "[[step]]\nmessage = \"m\"\nobjective = \"o\"\ntimeout = 2\nsolution = []\ngoal = {goal}\n{extra}{PLAYER_SCENE}"
        ))
    }

    fn rider(position: Vec2) -> RiderState {
        RiderState {
            alive: true,
            position,
            colliding: false,
            rubber: shared::BASE_RUBBER,
        }
    }

    fn judge(goal: Goal, fails: Fails) -> Judge {
        Judge {
            goal,
            fails,
            timeout: 10,
            ticks: 0,
            reached: 0,
            since_contact: None,
            rubber: None,
        }
    }

    #[test]
    fn the_shipped_tutorial_loads() {
        assert!(!parse(BUILTIN).unwrap().is_empty());
    }

    #[test]
    fn files_are_checked_where_a_runner_would_fail_late() {
        let reach = "{ kind = \"reach\", areas = [[100, 100, 200, 200]] }";
        let ok = step(reach, "").unwrap();
        assert_eq!(ok[0].timeout, 240, "seconds become ticks");
        assert!(step("{ kind = \"reach\", areas = [[100, 100, 100, 200]] }", "").is_err());
        assert!(step("{ kind = \"reach\", areas = [[900, 900, 1100, 1100]] }", "").is_err());
        assert!(step("{ kind = \"reach\", areas = [] }", "").is_err());
        assert!(step("{ kind = \"kill\", rider = \"player\" }", "").is_err());
        assert!(step(reach, "fail = { rider_dead = [\"ghost\"] }\n").is_err());
        assert!(step("{ kind = \"fly\" }", "").is_err());
        assert!(step("{ kind = \"rubber_spent_then_alive\", x = 1 }", "").is_err());
        let hint = |text: &str| step(reach, &format!("hint = {{ crash = \"{text}\" }}\n"));
        assert!(hint("Turn {left}").is_ok());
        assert!(hint("Turn {lft}").is_err());
        let pause = |below: f32| {
            step(
                reach,
                &format!(
                    "[step.pause]\nrubber_below = {below:?}\nmessage = \"m\"\nafter = \"a\"\nsolo = \"s\"\n"
                ),
            )
        };
        assert!(pause(0.5).is_ok());
        assert!(pause(1.0).is_err(), "it would freeze before any contact");
        let physics = step(reach, "[step.physics]\ntrail_max_length = 30\n").unwrap();
        assert_eq!(physics[0].physics.trail_max_length, 30.0);
        assert!(step(reach, "[step.physics]\ntrail_lenght = 30\n").is_err());
        let scripted = PLAYER_SCENE.to_owned() + "script = [\"1 left\"]\n";
        let text = format!(
            "[[step]]\nmessage = \"m\"\nobjective = \"o\"\ntimeout = 2\nsolution = []\ngoal = {reach}\n{scripted}"
        );
        assert!(parse(&text).unwrap_err().contains("no bot, no script"));
    }

    #[test]
    fn death_fails_first_and_reaching_passes() {
        let area = Area::from_corners([10.0, -10.0, 20.0, 10.0]);
        let reach = || Goal::Reach { areas: vec![area] };
        let mut j = judge(reach(), Fails::default());
        assert_eq!(j.observe(&rider(Vec2::ZERO), &[]), None);
        assert_eq!(j.observe(&rider(Vec2::new(15.0, 0.0)), &[]), Some(Ok(())));
        let dead = RiderState {
            alive: false,
            ..rider(Vec2::new(15.0, 0.0))
        };
        let mut j = judge(reach(), Fails::default());
        assert_eq!(j.observe(&dead, &[]), Some(Err(Fail::Crash)));
        let on_trail = Death {
            victim: PLAYER,
            killer: Some("guide"),
        };
        let mut j = judge(reach(), Fails::default());
        assert_eq!(
            j.observe(&dead, &[on_trail]),
            Some(Err(Fail::Trail("guide".into())))
        );
    }

    #[test]
    fn areas_are_reached_in_order() {
        let first = Area::from_corners([10.0, -5.0, 20.0, 5.0]);
        let second = Area::from_corners([30.0, -5.0, 40.0, 5.0]);
        let areas = vec![first, second];
        let mut j = judge(Goal::Reach { areas }, Fails::default());
        let at = |x| rider(Vec2::new(x, 0.0));
        assert_eq!(j.observe(&at(35.0), &[]), None, "the second one first");
        assert_eq!(j.area(), Some(first));
        assert_eq!(j.observe(&at(15.0), &[]), None);
        assert_eq!(j.area(), Some(second));
        assert_eq!(j.observe(&at(35.0), &[]), Some(Ok(())));
    }

    #[test]
    fn idling_times_out_and_leaving_fails() {
        let far = Area::from_corners([500.0, 500.0, 600.0, 600.0]);
        let mut j = judge(Goal::Reach { areas: vec![far] }, Fails::default());
        let outcomes: Vec<_> = (0..10)
            .map(|_| j.observe(&rider(Vec2::ZERO), &[]))
            .collect();
        assert_eq!(outcomes[8], None);
        assert_eq!(outcomes[9], Some(Err(Fail::Timeout)));
        let fails = Fails {
            leave: Some(Area::from_corners([-5.0, -5.0, 5.0, 5.0])),
            ..Fails::default()
        };
        let mut j = judge(Goal::Reach { areas: vec![far] }, fails);
        assert_eq!(
            j.observe(&rider(Vec2::new(6.0, 0.0)), &[]),
            Some(Err(Fail::Leave))
        );
    }

    #[test]
    fn rubber_passes_only_after_surviving_the_contact() {
        let mut j = judge(Goal::RubberSpentThenAlive, Fails::default());
        j.timeout = 10 * SURVIVE_TICKS;
        let free = rider(Vec2::ZERO);
        let grazing = RiderState {
            colliding: true,
            ..free
        };
        let pressing = RiderState {
            rubber: free.rubber - 1.0,
            ..grazing
        };
        assert_eq!(j.observe(&free, &[]), None, "no contact yet");
        assert_eq!(j.observe(&grazing, &[]), None);
        for _ in 0..SURVIVE_TICKS {
            assert_eq!(j.observe(&free, &[]), None, "a contact that cost nothing");
        }
        assert_eq!(j.observe(&pressing, &[]), None);
        for _ in 0..2 * SURVIVE_TICKS {
            assert_eq!(j.observe(&grazing, &[]), None, "still in contact");
        }
        for _ in 1..SURVIVE_TICKS {
            assert_eq!(j.observe(&free, &[]), None);
        }
        assert_eq!(j.observe(&free, &[]), Some(Ok(())));
    }

    #[test]
    fn a_kill_needs_the_players_trail_and_a_guarded_rider_must_live() {
        let goal = Goal::Kill {
            rider: "bot".into(),
        };
        let riders = rider(Vec2::ZERO);
        let wall = Death {
            victim: "bot",
            killer: None,
        };
        let mine = Death {
            victim: "bot",
            killer: Some(PLAYER),
        };
        let mut j = judge(goal.clone(), Fails::default());
        assert_eq!(j.observe(&riders, &[wall]), None);
        assert_eq!(j.observe(&riders, &[mine]), Some(Ok(())));
        let fails = Fails {
            rider_dead: vec!["guide".into()],
            ..Fails::default()
        };
        let guide = Death {
            victim: "guide",
            killer: None,
        };
        let mut j = judge(goal, fails);
        assert_eq!(
            j.observe(&riders, &[guide, mine]),
            Some(Err(Fail::RiderDead("guide".into())))
        );
    }
}
