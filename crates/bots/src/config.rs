//! Per-bot configuration: a name, a personality and a budget.
//!
//! Difficulty is the budget ([`BotKnobs`]: how fast the bot reacts, how far it
//! looks, how many options it weighs, how wrongly it judges). Personality is
//! the direction ([`Weights`]: what the bot wants). Physics is never touched.
//! How good a build *is* is measured by the matchmaking rating, never declared
//! here. [`Difficulty`] is only a convenience for authoring a coherent budget.

use serde::{Deserialize, Serialize};

use crate::coach::Role;
use crate::objective::Weights;
use crate::tuning::{REFERENCE_HZ, Tuning};

/// Anchors of the authoring curve. `Difficulty::knobs` interpolates between them.
const DIFFICULTY_ANCHORS: [u32; 5] = [500, 1000, 1500, 2500, 4000];

/// Budget curve sampled at `DIFFICULTY_ANCHORS`; smoothstep-eased between anchors.
/// The curves are authored in ticks of the reference rate
/// (`tuning::REFERENCE_HZ`) and written as seconds.
const REACTION_TICKS: [f32; 5] = [20.0, 10.0, 7.0, 4.0, 2.0];
const HORIZON_TICKS: [f32; 5] = [14.0, 32.0, 40.0, 52.0, 64.0];
const VARIETY: [f32; 5] = [1.0, 1.6, 2.0, 2.7, 3.0];
const NOISE: [f32; 5] = [0.70, 0.40, 0.28, 0.10, 0.0];

/// Authoring shorthand (`difficulty = N` in scenario and suite files): a
/// point on the difficulty curve that expands into a coherent budget. Not
/// stored on a bot, not rated, never shown; once expanded, the knobs are the
/// bot. The bots the game seats are the roster file (`roster`), not this curve.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Difficulty(pub u32);

/// What a bot wants; picks its [`Weights`]. Spelled lowercase everywhere
/// (roster, suite and scenario files, rating ids).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Personality {
    Survivalist,
    Trapper,
    Adaptive,
    Territorialist,
    Duelist,
    /// Rides a figure (staircase, square wave) and never hunts; a
    /// build's `motif` and `stride` weights pick the drawing.
    Artist,
    /// Adaptive without any will to fight (no pressure, control or
    /// engagement): the reference opponent of the fight measurements.
    Passive,
}

/// The budget. Never physics values: bots drive ordinary inputs.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct BotKnobs {
    /// Seconds between two plannings: reaction time.
    pub reaction_secs: f64,
    /// Seconds ahead every candidate is ridden, judged and verified.
    pub horizon_secs: f64,
    /// How many kinds of maneuver are weighed: 1 turn now, 2 adds delayed
    /// turns and U-turns, 3 adds dodges and tight U-turns.
    pub variety: u32,
    /// Misjudgment of distances and room, `0` = none. A bot with noise reads a
    /// wall as farther, or a pocket as larger, than it is; it never acts at
    /// random.
    pub noise: f32,
    /// `reaction_secs` and `horizon_secs` in ticks of the session's rate
    /// (`BotKnobs::at`, at least 1); not part of the file.
    #[serde(skip)]
    pub reaction_ticks: u32,
    #[serde(skip)]
    pub horizon_ticks: u32,
}

/// Old key of a knob written in ticks, and its seconds form.
pub const RENAMED_KNOBS: [(&str, &str); 2] = [
    ("reaction_ticks", "reaction_secs"),
    ("horizon_ticks", "horizon_secs"),
];

/// Refuse a knob table that uses the tick-denominated names of the old
/// format (rosters, suites, scenarios, tune and ladder files): a rename with
/// a clear message, never a silent dual format.
pub fn reject_tick_knobs(table: &toml::Table) -> Result<(), String> {
    for (old, new) in RENAMED_KNOBS {
        if table.contains_key(old) {
            return Err(format!(
                "knob {old} is now {new}: knob durations are written in seconds"
            ));
        }
    }
    Ok(())
}

impl BotKnobs {
    /// These knobs with their durations in ticks of a session running at `hz`.
    #[must_use]
    pub fn at(mut self, hz: f64) -> Self {
        self.reaction_ticks = crate::tuning::secs_to_ticks(self.reaction_secs, hz, 1);
        self.horizon_ticks = crate::tuning::secs_to_ticks(self.horizon_secs, hz, 1);
        self
    }

    /// Stable 32-bit FNV-1a hash of the personality, its weights, every knob
    /// the planner tuning and `PLANNER_VERSION`. Two builds with the same hash are the same bot,
    /// wherever they run.
    fn fingerprint(&self, personality: Personality, weights: &Weights, tuning: &Tuning) -> u32 {
        let mut tuning_bytes = Vec::new();
        if let Some(mut table) = crate::tuning::reference_table(tuning) {
            drop_legacy_keys(&mut table);
            tuning_words(&toml::Value::Table(table), &mut tuning_bytes);
        }
        // At the reference rate, so the id does not depend on the room's rate.
        let reference = self.clone().at(crate::tuning::REFERENCE_HZ);
        let knobs = [
            reference.reaction_ticks,
            reference.horizon_ticks,
            self.variety,
            self.noise.to_bits(),
        ];
        let weights = weights
            .values()
            .into_iter()
            .chain([weights.risk, weights.motif, weights.stride])
            .map(f32::to_bits)
            .collect::<Vec<u32>>();
        // The lowercase name keeps rating ids stable.
        format!("{personality:?}")
            .to_ascii_lowercase()
            .bytes()
            .chain(knobs.iter().flat_map(|word| word.to_le_bytes()))
            .chain(weights.iter().flat_map(|word| word.to_le_bytes()))
            .chain(tuning_bytes)
            .chain(crate::PLANNER_VERSION.to_le_bytes())
            .fold(0x811c_9dc5_u32, |hash, byte| {
                (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
            })
    }

    pub fn clamp(&mut self) {
        self.reaction_secs = self.reaction_secs.max(0.0);
        self.horizon_secs = self.horizon_secs.max(0.0);
        self.variety = self.variety.clamp(1, 3);
        self.noise = self.noise.clamp(0.0, 1.0);
    }
}

/// Keys added to `[tuning]` after rating ids were first issued, with the value
/// they had as constants. A build that keeps that value is the same bot it was
/// before the key existed, so the key stays out of the hash (adding a knob must
/// not rename every rated bot); any other value joins it.
const LEGACY_KEYS: [(&str, &str, i64); 3] = [
    ("search", "race_max_ticks", 2048),
    ("strategy", "max_ticks", 1024),
    ("intent", "cadence", 30),
];

fn drop_legacy_keys(table: &mut toml::Table) {
    for (name, key, legacy) in LEGACY_KEYS {
        if let Some(toml::Value::Table(section)) = table.get_mut(name)
            && section.get(key).and_then(toml::Value::as_integer) == Some(legacy)
        {
            section.remove(key);
            // A section made of such keys only did not exist either.
            if section.is_empty() {
                table.remove(name);
            }
        }
    }
}

/// The tuning as bytes to hash: every key, sorted, then its value's raw bits
/// (`f32` bits for floats, as stored), so the hash never depends on how a
/// serializer writes text.
fn tuning_words(value: &toml::Value, out: &mut Vec<u8>) {
    match value {
        toml::Value::Table(table) => {
            let mut keys: Vec<&String> = table.keys().collect();
            keys.sort();
            for key in keys {
                out.extend(key.bytes());
                tuning_words(&table[key], out);
            }
        }
        toml::Value::Array(items) => items.iter().for_each(|item| tuning_words(item, out)),
        toml::Value::Float(v) => out.extend((*v as f32).to_bits().to_le_bytes()),
        toml::Value::Integer(v) => out.extend(v.to_le_bytes()),
        other => out.extend(other.to_string().bytes()),
    }
}

/// What defines a bot: a name, a personality, its budget and the planner
/// tuning it runs with. The name is both its display name in game and its
/// label on the leaderboard. In a roster file the tuning is written once for
/// all builds (`roster`).
#[derive(Clone, Debug)]
pub struct BotBuild {
    pub name: String,
    pub personality: Personality,
    pub knobs: BotKnobs,
    /// The objective weights. Start from the personality's; a tuned build
    /// carries its own.
    pub weights: Weights,
    pub tuning: Tuning,
}

impl BotBuild {
    pub fn new(
        name: impl Into<String>,
        personality: Personality,
        knobs: BotKnobs,
        tuning: Tuning,
    ) -> Self {
        Self {
            name: name.into(),
            personality,
            knobs,
            weights: personality.weights(),
            tuning,
        }
        .at(crate::tuning::REFERENCE_HZ)
    }

    /// This build with its durations in ticks of a session running at `hz`
    /// (the file holds seconds): what a brain plays with.
    #[must_use]
    pub fn at(mut self, hz: f64) -> Self {
        self.knobs = self.knobs.at(hz);
        self.tuning = self.tuning.at(hz);
        self
    }

    /// A build whose budget comes from a point on the authoring curve.
    pub fn from_difficulty(
        name: impl Into<String>,
        personality: Personality,
        difficulty: Difficulty,
        tuning: Tuning,
    ) -> Self {
        Self::new(name, personality, difficulty.knobs(), tuning)
    }

    /// Stable identity of this build in the rating pool:
    /// `bot:<name>:<fingerprint of personality, weights, knobs and tuning>`.
    /// Every instance of the build shares one rating, which starts like any
    /// newcomer's and is measured. Renaming or retuning a build, or changing
    /// the planner tuning, makes it a new rated bot.
    pub fn rating_id(&self) -> String {
        format!(
            "bot:{}:{:08x}",
            self.name.replace(':', "-"),
            self.knobs
                .fingerprint(self.personality, &self.weights, &self.tuning)
        )
    }
}

impl Personality {
    /// The team role this personality likes (`crate::coach`).
    pub fn role(self) -> Role {
        match self {
            Personality::Survivalist | Personality::Territorialist | Personality::Artist => {
                Role::Hold
            }
            Personality::Trapper | Personality::Passive => Role::Guard,
            Personality::Duelist | Personality::Adaptive => Role::Breach,
        }
    }

    /// The objective of this personality. Every one but `Passive` wants to
    /// fight; they differ in how much room and margin they want, how freely
    /// they turn, and how they fight: the survivalist keeps its distance, the
    /// territorialist grabs the arena, the duelist hunts and takes risks, the
    /// trapper shuts opponents in.
    pub fn weights(self) -> Weights {
        let base = Weights::BASE;
        match self {
            Personality::Survivalist => Weights {
                space: 1.3,
                clear: 1.1,
                turn: 0.2,
                pressure: 0.5,
                control: 0.2,
                waypoint: 0.3,
                engage: 0.25,
                grind: 2.0,
                rubber: 0.9,
                risk: 0.08,
                ..base
            },
            Personality::Territorialist => Weights {
                space: 1.2,
                fill: 0.7,
                pressure: 1.0,
                control: 0.8,
                domain: 0.6,
                engage: 0.5,
                grind: 3.0,
                rubber: 0.6,
                risk: 0.2,
                ..base
            },
            Personality::Duelist => Weights {
                clear: 0.6,
                turn: 0.1,
                pressure: 2.5,
                control: 0.3,
                waypoint: 1.2,
                domain: 0.2,
                engage: 0.8,
                grind: 6.0,
                rubber: 0.15,
                risk: 0.4,
                ..base
            },
            Personality::Trapper => Weights {
                turn: 0.12,
                commit: 0.3,
                pressure: 2.0,
                control: 0.5,
                waypoint: 1.2,
                engage: 0.4,
                grind: 4.5,
                rubber: 0.4,
                risk: 0.25,
                ..base
            },
            Personality::Artist => Weights {
                space: 1.3,
                clear: 1.1,
                turn: 0.0,
                pressure: 0.0,
                control: 0.0,
                engage: 0.0,
                grind: 0.0,
                waypoint: 0.0,
                domain: 0.0,
                rubber: 0.9,
                style: 2.0,
                risk: 0.08,
                ..base
            },
            Personality::Adaptive => base,
            Personality::Passive => base.passive(),
        }
    }
}

impl Difficulty {
    /// Interpolate the budget curve at this point. Static per bot: no
    /// adaptive difficulty drift.
    pub fn knobs(self) -> BotKnobs {
        let level = self.0;
        let ticks = |curve: &[f32; 5]| f64::from(interp(curve, level).round()) / REFERENCE_HZ;
        let mut knobs = BotKnobs {
            reaction_secs: ticks(&REACTION_TICKS),
            horizon_secs: ticks(&HORIZON_TICKS),
            variety: interp(&VARIETY, level).round() as u32,
            noise: interp(&NOISE, level),
            reaction_ticks: 0,
            horizon_ticks: 0,
        };
        knobs.clamp();
        knobs.at(REFERENCE_HZ)
    }
}

/// Smoothstep easing keeps the curve "logistic-ish" without a table of match
/// arms. Clamps to the end anchors outside the sampled range.
fn interp(values: &[f32; 5], level: u32) -> f32 {
    if level <= DIFFICULTY_ANCHORS[0] {
        return values[0];
    }
    if level >= DIFFICULTY_ANCHORS[4] {
        return values[4];
    }
    for i in 0..4 {
        let low = DIFFICULTY_ANCHORS[i];
        let high = DIFFICULTY_ANCHORS[i + 1];
        if level <= high {
            let t = (level - low) as f32 / (high - low) as f32;
            let eased = t * t * (3.0 - 2.0 * t);
            return values[i] + (values[i + 1] - values[i]) * eased;
        }
    }
    values[4]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn rating_id_follows_name_personality_knobs_and_tuning() {
        let tuning = crate::roster::builtin_tuning().unwrap();
        let probe = |p| BotBuild::from_difficulty("Probe", p, Difficulty(2500), tuning);
        let build = probe(Personality::Trapper);
        assert_eq!(build.rating_id(), probe(Personality::Trapper).rating_id());
        assert!(build.rating_id().starts_with("bot:Probe:"));
        assert_ne!(build.rating_id(), probe(Personality::Duelist).rating_id());

        let mut tweaked = build.clone();
        tweaked.knobs.reaction_secs += 1.0 / REFERENCE_HZ;
        assert_ne!(build.rating_id(), tweaked.rating_id());

        let mut retuned = build.clone();
        retuned.tuning.engage.range += 1.0;
        assert_ne!(build.rating_id(), retuned.rating_id());
    }

    /// A key added to `[tuning]` at its old constant value stays out of the
    /// hash, so adding it renames no rated bot; another value joins it.
    #[test]
    fn keys_added_at_their_legacy_values_keep_the_rating_ids() {
        for (section, key, legacy) in LEGACY_KEYS {
            let with = |value: Option<i64>| {
                let mut inner = toml::Table::new();
                inner.insert("other".into(), toml::Value::Integer(1));
                if let Some(value) = value {
                    inner.insert(key.into(), toml::Value::Integer(value));
                }
                let mut table = toml::Table::new();
                table.insert(section.into(), toml::Value::Table(inner));
                drop_legacy_keys(&mut table);
                table
            };
            assert_eq!(with(Some(legacy)), with(None), "{section}.{key}");
            assert_ne!(with(Some(legacy + 1)), with(None), "{section}.{key}");
        }
        let builds = crate::roster::builtin().unwrap();
        // A changed horizon is a different bot.
        let mut wider = builds[0].clone();
        wider.tuning.search.race_max_secs *= 2.0;
        assert_ne!(wider.rating_id(), builds[0].rating_id());
        wider = builds[0].clone();
        wider.tuning.strategy.max_secs += 1.0 / REFERENCE_HZ;
        assert_ne!(wider.rating_id(), builds[0].rating_id());
    }
    #[test]
    fn roster_builds_have_distinct_names_and_identities() {
        let builds = crate::roster::builtin().unwrap();
        let ids: std::collections::HashSet<_> = builds.iter().map(BotBuild::rating_id).collect();
        let names: std::collections::HashSet<_> = builds.iter().map(|b| &b.name).collect();
        assert_eq!(ids.len(), builds.len());
        assert_eq!(names.len(), builds.len());
    }

    /// Every budget knob improves (never worsens) with difficulty, so a
    /// higher difficulty is never a worse bot by construction.
    #[test]
    fn the_budget_curve_is_monotonic() {
        let levels: Vec<BotKnobs> = (500..=4000)
            .step_by(100)
            .map(|level| Difficulty(level).knobs())
            .collect();
        for pair in levels.windows(2) {
            assert!(pair[1].reaction_secs <= pair[0].reaction_secs);
            assert!(pair[1].horizon_secs >= pair[0].horizon_secs);
            assert!(pair[1].variety >= pair[0].variety);
            assert!(pair[1].noise <= pair[0].noise);
        }
    }
}
