//! Tournaments: bot builds play many seeded matches and get a table of
//! metrics, one column each, no combined score.
//!
//! A suite file (TOML) lists the builds, the setups (rider count, match
//! rules, arena) and a seed count:
//!
//! ```toml
//! seeds = 20                  # matches per setup and lineup: seeds first..first+20
//! quick_seeds = 3             # optional: seeds with `--quick` (default: seeds / 8)
//! first_seed = 1              # optional
//! roster = "builtin"          # optional: a roster file (`lab ladder` output), or "builtin":
//!                             # the roster the server seats (bots/rosters/default.toml)
//! tier = "full"               # optional: pin the bots' level of detail
//!
//! [[build]]                   # optional extra builds, see `crate::builds`
//! name = "Tuned"
//! bot = "trapper"
//! difficulty = 2500
//! [build.knobs]
//! noise = 0.0
//! [build.weights]
//! pressure = 3.0
//!
//! [[setup]]
//! name = "ffa4"
//! riders = 4
//! arena = [2000, 2000]        # optional
//! tier = "full"               # optional, wins over the suite's
//! [setup.match]               # shared::MatchRules; time_limit is required
//! respawn = { after = 240 }
//! [setup.match.end]
//! time_limit = 3600
//! ```
//!
//! Every lineup of builds is played over every seed. When a setup seats more
//! riders than there are builds, builds repeat around the table; with fewer
//! seats, every subset of builds plays. Either way each lineup is rotated
//! through all seats, so spawn luck washes out. Matches run in parallel but
//! results are folded in a fixed order: the report does not depend on the
//! thread count (the `timing` part aside, it is wall-clock).

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use bots::config::BotBuild;
use bots::schedule::Level;
use bots::spec::BuildSpec;
use rayon::prelude::*;
use scene::{Rider, Scene};
use serde::{Deserialize, Serialize};
use shared::{MatchRules, RoundEnd, TICK_HZ};

use crate::builds;
use crate::decisions::DecisionHash;
use crate::pattern;
use crate::scenario::{Scenario, TierPin};
use crate::sim::{EventKind, Lab};

#[derive(Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Suite {
    /// Seeds per setup and lineup.
    pub seeds: u64,
    /// Seeds of the quick variant (`--quick`), the normal way to measure;
    /// `seeds` is for a rare final check. Default: an eighth of `seeds`.
    #[serde(default)]
    pub quick_seeds: Option<u64>,
    #[serde(default = "first_seed")]
    pub first_seed: u64,
    /// A roster file, relative to the suite file, or `"builtin"`.
    #[serde(default)]
    pub roster: Option<PathBuf>,
    #[serde(default)]
    pub tier: Option<TierPin>,
    #[serde(default, rename = "build")]
    pub extra_builds: Vec<BuildSpec>,
    #[serde(rename = "setup")]
    pub setups: Vec<SetupSpec>,
    /// Resolved builds, filled by `load`/`parse`.
    #[serde(skip)]
    pub builds: Vec<BotBuild>,
}

fn first_seed() -> u64 {
    1
}

#[derive(Clone, Debug, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct SetupSpec {
    pub name: String,
    pub riders: usize,
    #[serde(default)]
    pub arena: Option<[f32; 2]>,
    #[serde(default)]
    pub tier: Option<TierPin>,
    #[serde(rename = "match")]
    pub rules: MatchRules,
}

impl Suite {
    pub fn load(path: &Path) -> Result<Self, String> {
        let text = std::fs::read_to_string(path).map_err(|e| format!("{}: {e}", path.display()))?;
        let base = path.parent().unwrap_or(Path::new(""));
        Self::parse_in(&text, base).map_err(|e| format!("{}: {e}", path.display()))
    }

    /// Parse a suite whose roster file, if any, is relative to the current
    /// directory.
    pub fn parse(text: &str) -> Result<Self, String> {
        Self::parse_in(text, Path::new(""))
    }

    /// Parse a suite whose roster file is relative to `base`.
    pub fn parse_in(text: &str, base: &Path) -> Result<Self, String> {
        let mut suite: Self = toml::from_str(text).map_err(|e| e.to_string())?;
        suite.builds = builds::resolve(suite.roster.as_deref(), &suite.extra_builds, base)?;
        if suite.builds.is_empty() {
            return Err("no builds: set roster or add [[build]]".into());
        }
        if suite.seeds == 0 {
            return Err("give seeds >= 1".into());
        }
        check_setups(&suite.setups)?;
        Ok(suite)
    }

    /// Cut the seed count to the quick variant's.
    pub fn quick(&mut self) {
        self.seeds = self.quick_seeds.unwrap_or(self.seeds.div_ceil(8)).max(1);
    }

    /// Play every build without evaluation noise (`noise = 0`).
    pub fn without_noise(&mut self) {
        for build in &mut self.builds {
            build.knobs.noise = 0.0;
        }
    }
}

/// Check what the TOML types cannot: at least one setup, valid rules, at
/// least two riders and a time limit (tournament matches must end).
pub fn check_setups(setups: &[SetupSpec]) -> Result<(), String> {
    if setups.is_empty() {
        return Err("give at least one [[setup]]".into());
    }
    for setup in setups {
        setup.rules.validate()?;
        if setup.riders < 2 {
            return Err(format!("{}: riders must be at least 2", setup.name));
        }
        if setup.rules.end.time_limit.is_none() {
            return Err(format!(
                "{}: tournament setups need a time_limit",
                setup.name
            ));
        }
    }
    Ok(())
}

/// One match to play: a setup, a spawn seed and who sits where.
pub struct Game {
    pub setup: usize,
    pub seed: u64,
    /// Build index per seat.
    pub seats: Vec<usize>,
}

/// Which builds sit in which seats: every subset of `n` builds (or the whole
/// roster repeated around the table when `n >= m`), rotated through all seats.
fn lineups(m: usize, n: usize) -> Vec<Vec<usize>> {
    if n >= m {
        return (0..m)
            .map(|shift| (0..n).map(|seat| (seat + shift) % m).collect())
            .collect();
    }
    let mut out = Vec::new();
    let mut subset: Vec<usize> = (0..n).collect();
    loop {
        for turn in 0..n {
            out.push((0..n).map(|seat| subset[(seat + turn) % n]).collect());
        }
        // Next combination in lexicographic order.
        let Some(i) = (0..n).rev().find(|&i| subset[i] < m - n + i) else {
            return out;
        };
        subset[i] += 1;
        for j in i + 1..n {
            subset[j] = subset[j - 1] + 1;
        }
    }
}

fn games(suite: &Suite) -> Vec<Game> {
    let mut games = Vec::new();
    for (setup, spec) in suite.setups.iter().enumerate() {
        for seats in lineups(suite.builds.len(), spec.riders) {
            for seed in suite.first_seed..suite.first_seed + suite.seeds {
                games.push(Game {
                    setup,
                    seed,
                    seats: seats.clone(),
                });
            }
        }
    }
    games
}

/// What one seat did in one match.
struct SeatResult {
    build: usize,
    rounds: u32,
    wins: u32,
    kills_on: BTreeMap<usize, u32>,
    wall: u32,
    own_trail: u32,
    trail: u32,
    /// Wall and own-trail deaths an opponent forced (see `forced`).
    forced: u32,
    /// Deaths (of any cause, and the direct ones among them) from the age at
    /// which the round heat is full (`tuning.heat.span`); last-standing rounds only.
    hot: u32,
    direct_hot: u32,
    alive_ticks: u64,
    idle_ticks: u64,
    rubber_ticks: u64,
    speed_sum: f64,
    lifetimes: Vec<u32>,
    /// Length of the legs that belong to a repeated motif, and of the whole
    /// path ridden (see `pattern`).
    pattern_len: f64,
    ridden_len: f64,
    think_nanos: Vec<u32>,
    cadence_looks: u64,
    quiet_looks: u64,
}

/// One finished match: every seat's numbers and how its rounds ended.
struct GameResult {
    seats: Vec<SeatResult>,
    /// Rounds that hit the time limit with several riders alive.
    timeouts: u32,
    /// Rounds in which the last riders died on the same tick.
    draws: u32,
    /// Wall-clock nanoseconds of the bots per tick (see `Lab::tick_nanos`).
    tick_nanos: Vec<u32>,
    /// Looks per detail level.
    levels: [u64; Level::ALL.len()],
    /// Hash of every decision of the match.
    decisions: DecisionHash,
}

fn seat_name(seat: usize) -> String {
    format!("s{seat}")
}

fn play(suite: &Suite, game: &Game) -> GameResult {
    let setup = &suite.setups[game.setup];
    let rules = setup.rules;
    let time_limit = rules.end.time_limit.expect("checked by Suite::parse");
    let riders = game
        .seats
        .iter()
        .enumerate()
        .map(|(seat, &build)| Rider {
            name: seat_name(seat),
            at: None,
            speed: 1.0,
            rubber: shared::SimParams::DEFAULT.base_rubber,
            trail: Vec::new(),
            script: BTreeMap::new(),
            bot: Some(suite.builds[build].clone()),
        })
        .collect::<Vec<_>>();
    let scenario = Scenario {
        // One more tick per round: the match retires the riders on the tick a
        // round ends and places them on the next (no break in between).
        until: rules.rounds * (time_limit + 1),
        arena: setup.arena,
        physics: None,
        seed: game.seed,
        rules: Some(rules),
        tier: setup.tier.or(suite.tier),
        respawn_after: vec![None; riders.len()],
        scene: Scene {
            walls: Vec::new(),
            riders,
        },
    };
    let mut lab = Lab::with_seed(&scenario, game.seed);
    lab.run(scenario.until, 0);

    let names: Vec<String> = (0..game.seats.len()).map(seat_name).collect();
    let patterned = pattern::covered_by_rider(lab.events(), &names);
    let seat_of = |name: &str| name.strip_prefix('s').and_then(|n| n.parse::<usize>().ok());
    let mut seats: Vec<SeatResult> = game
        .seats
        .iter()
        .zip(
            lab.stats()
                .into_iter()
                .zip(lab.think_nanos())
                .zip(lab.news_looks()),
        )
        .enumerate()
        .map(
            |(seat, (&build, ((stats, nanos), (cadence_looks, quiet_looks))))| SeatResult {
                cadence_looks,
                quiet_looks,
                pattern_len: patterned[seat],
                ridden_len: stats.speed_sum * f64::from(lab.params().base_speed) / TICK_HZ,
                build,
                rounds: lab.rounds().len() as u32,
                wins: lab
                    .rounds()
                    .iter()
                    .filter(|r| r.winner == Some(seat))
                    .count() as u32,
                kills_on: BTreeMap::new(),
                wall: 0,
                own_trail: 0,
                trail: 0,
                forced: 0,
                hot: 0,
                direct_hot: 0,
                alive_ticks: stats.alive_ticks,
                idle_ticks: stats.idle_ticks,
                rubber_ticks: stats.rubber_ticks,
                speed_sum: stats.speed_sum,
                lifetimes: stats.lifetimes.clone(),
                think_nanos: nanos.to_vec(),
            },
        )
        .collect();
    for event in lab.events() {
        let EventKind::Death { cause, .. } = &event.kind else {
            continue;
        };
        let victim = seat_of(&event.rider).expect("seat names");
        // Hot: a last-standing round whose age reached the span that brings
        // the round heat to full (`bots::planner::heat`).
        let span = suite.builds[seats[victim].build].tuning.heat.span;
        let hot = rules.end.last_standing
            && lab
                .rounds()
                .iter()
                .find(|r| (r.start..=r.end).contains(&event.tick))
                .is_some_and(|r| (event.tick - r.start) as f32 >= span);
        if hot {
            seats[victim].hot += 1;
        }
        match cause.strip_prefix("trail:") {
            None if cause == "wall" => seats[victim].wall += 1,
            None => seats[victim].own_trail += 1,
            Some(killer) => {
                seats[victim].trail += 1;
                seats[victim].direct_hot += u32::from(hot);
                let killer = seat_of(killer).expect("seat names");
                let victim_build = seats[victim].build;
                *seats[killer].kills_on.entry(victim_build).or_default() += 1;
            }
        }
    }
    // A forced death counts for the opponent as a kill, like a direct one.
    for death in lab.forced() {
        if let Some(killer) = death.by {
            seats[death.victim].forced += 1;
            let victim_build = seats[death.victim].build;
            *seats[killer].kills_on.entry(victim_build).or_default() += 1;
        }
    }
    GameResult {
        seats,
        timeouts: lab
            .rounds()
            .iter()
            .filter(|r| r.reason == RoundEnd::TimeLimit)
            .count() as u32,
        draws: lab
            .rounds()
            .iter()
            .filter(|r| r.reason == RoundEnd::LastStanding && r.winner.is_none())
            .count() as u32,
        tick_nanos: lab.tick_nanos().to_vec(),
        levels: *lab.looks_by_level(),
        decisions: lab.decision_hash(),
    }
}

/// Everything measured for one build in one setup, before it becomes a row.
#[derive(Default)]
struct Totals {
    rounds: u32,
    wins: u32,
    kills: u32,
    wall: u32,
    own_trail: u32,
    trail: u32,
    forced: u32,
    hot: u32,
    direct_hot: u32,
    alive_ticks: u64,
    idle_ticks: u64,
    rubber_ticks: u64,
    speed_sum: f64,
    lifetimes: Vec<u32>,
    pattern_len: f64,
    ridden_len: f64,
    cadence_looks: u64,
    quiet_looks: u64,
}

/// Metrics of one build in one setup. Rates are `None` when undefined.
#[derive(Debug, Serialize)]
pub struct BuildRow {
    pub build: String,
    /// Rounds played (matches, for a one-round setup).
    pub rounds: u32,
    /// Rounds won (counted for last-rider-standing setups only).
    pub wins: u32,
    /// Share of rounds won; only for last-rider-standing setups.
    pub win_rate: Option<f64>,
    pub kills_per_min: Option<f64>,
    pub deaths_wall: u32,
    pub deaths_own_trail: u32,
    /// Deaths on an opponent's trail ("direct").
    pub deaths_trail: u32,
    /// Wall and own-trail deaths an opponent forced; they are among
    /// `deaths_wall` and `deaths_own_trail`.
    pub deaths_forced: u32,
    /// Deaths from the age at which the round heat is full, and the direct
    /// ones among them (last-standing setups; 0 elsewhere, where there is no heat).
    pub deaths_hot: u32,
    pub direct_hot: u32,
    /// Unforced wall and own-trail deaths / all deaths: the pure self-kills.
    pub self_kill_share: Option<f64>,
    pub median_life_ticks: Option<f64>,
    pub idle_share: Option<f64>,
    pub rubber_share: Option<f64>,
    pub mean_speed: Option<f64>,
    /// Share of the ridden path that is a repeated motif (see `pattern`).
    pub pattern: Option<f64>,
    /// Looks on the bot's reaction cadence, and the share of them in a world
    /// with no news (the looks replan on news may skip, see `bots::news`).
    pub cadence_looks: u64,
    pub quiet_share: Option<f64>,
}

/// Metric names `BuildRow::metric` knows, in table order.
pub const METRICS: [&str; 12] = [
    "win_rate",
    "kills_per_min",
    "self_kill_share",
    "own_deaths_per_round",
    "direct_deaths_per_round",
    "forced_deaths_per_round",
    "median_life_ticks",
    "idle_share",
    "rubber_share",
    "mean_speed",
    "pattern",
    "rounds",
];

impl BuildRow {
    /// A metric by name (see `METRICS`); `None` when undefined in the setup
    /// or unknown. `own_deaths_per_round` counts wall and own-trail deaths.
    pub fn metric(&self, name: &str) -> Option<f64> {
        match name {
            "win_rate" => self.win_rate,
            "kills_per_min" => self.kills_per_min,
            "self_kill_share" => self.self_kill_share,
            "own_deaths_per_round" => ratio(
                f64::from(self.deaths_wall + self.deaths_own_trail),
                f64::from(self.rounds),
            ),
            "direct_deaths_per_round" => {
                ratio(f64::from(self.deaths_trail), f64::from(self.rounds))
            }
            "forced_deaths_per_round" => {
                ratio(f64::from(self.deaths_forced), f64::from(self.rounds))
            }
            "median_life_ticks" => self.median_life_ticks,
            "idle_share" => self.idle_share,
            "rubber_share" => self.rubber_share,
            "mean_speed" => self.mean_speed,
            "pattern" => self.pattern,
            "rounds" => Some(f64::from(self.rounds)),
            _ => None,
        }
    }
}

#[derive(Debug, Serialize)]
pub struct SetupReport {
    pub name: String,
    pub riders: usize,
    pub matches: u32,
    /// Rounds played over all matches, and how many ended on the time limit
    /// (several riders alive) or as a draw (last riders died together).
    pub rounds_played: u32,
    pub timeouts: u32,
    pub draws: u32,
    pub last_standing: bool,
    pub rows: Vec<BuildRow>,
    /// Build names, the order of `kills` rows and columns.
    pub builds: Vec<String>,
    /// `kills[a][b]`: kills of build `a` on build `b`.
    pub kills: Vec<Vec<u32>>,
    /// Hash of every bot decision of the setup's matches, folded in game order
    /// (hex, see `decisions`): equal runs of one planner give equal hashes.
    pub decision_hash: String,
}

/// Wall-clock cost of `Brain::think` per build. Not deterministic.
#[derive(Debug, Serialize)]
pub struct Timing {
    pub threads: usize,
    pub builds: Vec<BuildTiming>,
    /// The same per setup, with the cost of whole ticks.
    pub setups: Vec<SetupTiming>,
}

/// Wall-clock cost of the bots in one setup: per look and per tick (the sum of
/// the looks of a tick, 0 for a tick nobody looked in). Not deterministic.
#[derive(Debug, Serialize)]
pub struct SetupTiming {
    pub setup: String,
    pub looks: usize,
    pub look_mean_us: f64,
    pub look_p99_us: f64,
    pub ticks: usize,
    pub tick_mean_us: f64,
    pub tick_p99_us: f64,
    pub tick_p999_us: f64,
    pub tick_worst_us: f64,
    /// Where the worst tick was: its tick in the match and the match's seed.
    pub tick_worst_at: (u32, u64),
    /// Looks per detail level, in `Level::ALL` order (deterministic).
    pub levels: Vec<(String, u64)>,
}

#[derive(Debug, Serialize)]
pub struct BuildTiming {
    pub build: String,
    pub decisions: usize,
    pub mean_us: f64,
    pub p99_us: f64,
}

#[derive(Debug, Serialize)]
pub struct Report {
    pub seeds: u64,
    pub setups: Vec<SetupReport>,
    pub timing: Timing,
}

fn ratio(num: f64, den: f64) -> Option<f64> {
    (den > 0.0).then(|| num / den)
}

fn median(values: &[u32]) -> Option<f64> {
    let mut sorted = values.to_vec();
    sorted.sort_unstable();
    let mid = sorted.len() / 2;
    match sorted.len() {
        0 => None,
        n if n % 2 == 1 => Some(f64::from(sorted[mid])),
        _ => Some(f64::from(sorted[mid - 1] + sorted[mid]) / 2.0),
    }
}

/// Value at quantile `q` of an ascending-sorted slice (nearest rank).
fn quantile(sorted: &[u32], q: f64) -> f64 {
    let rank = ((sorted.len() as f64 * q).ceil() as usize).clamp(1, sorted.len());
    f64::from(sorted[rank - 1])
}

/// Mean, p99, p99.9 and worst of `nanos`, in microseconds (all 0 when empty); sorts it.
fn cost(nanos: &mut [u32]) -> (f64, f64, f64, f64) {
    if nanos.is_empty() {
        return (0.0, 0.0, 0.0, 0.0);
    }
    nanos.sort_unstable();
    let sum: f64 = nanos.iter().map(|&n| f64::from(n)).sum();
    (
        sum / nanos.len() as f64 / 1000.0,
        quantile(nanos, 0.99) / 1000.0,
        quantile(nanos, 0.999) / 1000.0,
        f64::from(nanos[nanos.len() - 1]) / 1000.0,
    )
}

/// A pool of `threads` threads (`None`: half the cores, so a lab run leaves
/// the machine usable).
pub fn thread_pool(threads: Option<usize>) -> Result<rayon::ThreadPool, String> {
    let half = std::thread::available_parallelism().map_or(1, |n| (n.get() / 2).max(1));
    rayon::ThreadPoolBuilder::new()
        .num_threads(threads.unwrap_or(half))
        .build()
        .map_err(|e| e.to_string())
}

/// Play the whole suite on `threads` threads (`None`: half the cores).
pub fn run(suite: &Suite, threads: Option<usize>) -> Result<Report, String> {
    let pool = thread_pool(threads)?;
    pool.install(|| run_games(suite, &games(suite)))
}

/// Play `games` on the current rayon pool (the caller `install`s one) and
/// report them like a suite run. `games` index into `suite.builds` and
/// `suite.setups`.
pub fn run_games(suite: &Suite, games: &[Game]) -> Result<Report, String> {
    // Indexed collect keeps game order, so folding below is thread-independent.
    let results: Vec<GameResult> = games.par_iter().map(|game| play(suite, game)).collect();

    let m = suite.builds.len();
    let mut totals: Vec<Vec<Totals>> = (0..suite.setups.len())
        .map(|_| (0..m).map(|_| Totals::default()).collect())
        .collect();
    let mut kills = vec![vec![vec![0u32; m]; m]; suite.setups.len()];
    let mut matches = vec![0u32; suite.setups.len()];
    let mut nanos: Vec<Vec<u32>> = vec![Vec::new(); m];
    let n_setups = suite.setups.len();
    let mut look_nanos: Vec<Vec<u32>> = vec![Vec::new(); n_setups];
    let mut tick_nanos: Vec<Vec<u32>> = vec![Vec::new(); n_setups];
    let mut levels = vec![[0u64; Level::ALL.len()]; n_setups];
    let mut hashes = vec![DecisionHash::default(); n_setups];
    let mut worst_at = vec![(0u32, 0u64, 0u32); n_setups];
    let mut timeouts = vec![0u32; suite.setups.len()];
    let mut draws = vec![0u32; suite.setups.len()];
    let mut rounds_played = vec![0u32; suite.setups.len()];
    for (game, result) in games.iter().zip(results) {
        timeouts[game.setup] += result.timeouts;
        rounds_played[game.setup] += result.seats[0].rounds;
        draws[game.setup] += result.draws;
        if let Some((tick, &worst)) = result
            .tick_nanos
            .iter()
            .enumerate()
            .max_by_key(|(_, n)| **n)
            && worst > worst_at[game.setup].2
        {
            worst_at[game.setup] = (tick as u32, game.seed, worst);
        }
        tick_nanos[game.setup].extend(&result.tick_nanos);
        hashes[game.setup].fold(result.decisions);
        for (sum, n) in levels[game.setup].iter_mut().zip(result.levels) {
            *sum += n;
        }
        matches[game.setup] += 1;
        for seat in result.seats {
            let t = &mut totals[game.setup][seat.build];
            t.rounds += seat.rounds;
            t.wins += seat.wins;
            t.wall += seat.wall;
            t.own_trail += seat.own_trail;
            t.trail += seat.trail;
            t.forced += seat.forced;
            t.hot += seat.hot;
            t.direct_hot += seat.direct_hot;
            t.alive_ticks += seat.alive_ticks;
            t.idle_ticks += seat.idle_ticks;
            t.rubber_ticks += seat.rubber_ticks;
            t.speed_sum += seat.speed_sum;
            t.lifetimes.extend(seat.lifetimes);
            t.pattern_len += seat.pattern_len;
            t.ridden_len += seat.ridden_len;
            t.cadence_looks += seat.cadence_looks;
            t.quiet_looks += seat.quiet_looks;
            for (victim, n) in seat.kills_on {
                kills[game.setup][seat.build][victim] += n;
                t.kills += n;
            }
            look_nanos[game.setup].extend(&seat.think_nanos);
            nanos[seat.build].extend(seat.think_nanos);
        }
    }

    let setups = suite
        .setups
        .iter()
        .enumerate()
        .map(|(i, spec)| {
            let last_standing = spec.rules.end.last_standing;
            let rows = suite
                .builds
                .iter()
                .zip(&totals[i])
                .filter(|(_, t)| t.rounds > 0)
                .map(|(build, t)| {
                    let deaths = f64::from(t.wall + t.own_trail + t.trail);
                    let alive = t.alive_ticks as f64;
                    BuildRow {
                        build: build.name.clone(),
                        rounds: t.rounds,
                        wins: if last_standing { t.wins } else { 0 },
                        win_rate: last_standing
                            .then(|| ratio(f64::from(t.wins), f64::from(t.rounds)))
                            .flatten(),
                        kills_per_min: ratio(f64::from(t.kills), alive / TICK_HZ / 60.0),
                        deaths_wall: t.wall,
                        deaths_own_trail: t.own_trail,
                        deaths_trail: t.trail,
                        deaths_forced: t.forced,
                        deaths_hot: t.hot,
                        direct_hot: t.direct_hot,
                        self_kill_share: ratio(f64::from(t.wall + t.own_trail - t.forced), deaths),
                        median_life_ticks: median(&t.lifetimes),
                        idle_share: ratio(t.idle_ticks as f64, alive),
                        rubber_share: ratio(t.rubber_ticks as f64, alive),
                        mean_speed: ratio(t.speed_sum, alive),
                        pattern: ratio(t.pattern_len, t.ridden_len),
                        cadence_looks: t.cadence_looks,
                        quiet_share: ratio(t.quiet_looks as f64, t.cadence_looks as f64),
                    }
                })
                .collect();
            SetupReport {
                name: spec.name.clone(),
                riders: spec.riders,
                matches: matches[i],
                rounds_played: rounds_played[i],
                timeouts: timeouts[i],
                draws: draws[i],
                last_standing,
                rows,
                builds: suite.builds.iter().map(|b| b.name.clone()).collect(),
                kills: kills[i].clone(),
                decision_hash: format!("{:016x}", hashes[i].value()),
            }
        })
        .collect();

    let timing = Timing {
        threads: rayon::current_num_threads(),
        builds: suite
            .builds
            .iter()
            .zip(&mut nanos)
            .map(|(build, ns)| {
                ns.sort_unstable();
                let sum: f64 = ns.iter().map(|&n| f64::from(n)).sum();
                BuildTiming {
                    build: build.name.clone(),
                    decisions: ns.len(),
                    mean_us: ratio(sum, ns.len() as f64).unwrap_or(0.0) / 1000.0,
                    p99_us: if ns.is_empty() {
                        0.0
                    } else {
                        quantile(ns, 0.99) / 1000.0
                    },
                }
            })
            .collect(),
        setups: suite
            .setups
            .iter()
            .enumerate()
            .map(|(i, spec)| {
                let (look_mean_us, look_p99_us, _, _) = cost(&mut look_nanos[i]);
                let (tick_mean_us, tick_p99_us, tick_p999_us, tick_worst_us) =
                    cost(&mut tick_nanos[i]);
                SetupTiming {
                    setup: spec.name.clone(),
                    looks: look_nanos[i].len(),
                    look_mean_us,
                    look_p99_us,
                    ticks: tick_nanos[i].len(),
                    tick_mean_us,
                    tick_p99_us,
                    tick_p999_us,
                    tick_worst_us,
                    tick_worst_at: (worst_at[i].0, worst_at[i].1),
                    levels: Level::ALL
                        .iter()
                        .map(|level| (level.name().to_string(), levels[i][level.index()]))
                        .collect(),
                }
            })
            .collect(),
    };
    Ok(Report {
        seeds: suite.seeds,
        setups,
        timing,
    })
}

fn pct(value: Option<f64>) -> String {
    value.map_or("-".into(), |v| format!("{:.1}%", v * 100.0))
}

fn num(value: Option<f64>, decimals: usize) -> String {
    value.map_or("-".into(), |v| format!("{v:.decimals$}"))
}

impl Report {
    /// The report as markdown tables, one section per setup, then the cost
    /// of decisions in a section of its own.
    pub fn markdown(&self) -> String {
        let mut out = String::new();
        for setup in &self.setups {
            let rounds = if setup.last_standing {
                "rounds"
            } else {
                "matches"
            };
            out += &format!(
                "## {} ({} riders, {} matches, {} seeds)\n\n",
                setup.name, setup.riders, setup.matches, self.seeds
            );
            if setup.last_standing {
                out += &format!(
                    "{} rounds: {} ended on the time limit, {} as draws.\n\n",
                    setup.rounds_played, setup.timeouts, setup.draws
                );
            }
            out += &format!(
                "| build | {rounds} | win | kills/min | wall | own trail | direct | forced | self-kill | median life | idle | rubber | speed | pattern |\n"
            );
            out += "|---|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|---:|\n";
            for r in &setup.rows {
                out += &format!(
                    "| {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} | {} |\n",
                    r.build,
                    r.rounds,
                    pct(r.win_rate),
                    num(r.kills_per_min, 2),
                    r.deaths_wall,
                    r.deaths_own_trail,
                    r.deaths_trail,
                    r.deaths_forced,
                    pct(r.self_kill_share),
                    num(r.median_life_ticks, 0),
                    pct(r.idle_share),
                    pct(r.rubber_share),
                    num(r.mean_speed, 3),
                    pct(r.pattern),
                );
            }
            if setup.last_standing {
                out += "\nDeaths once the round heat is full (round age >= heat span) against all deaths:\n\n| build | deaths | hot | direct | direct hot |\n|---|---:|---:|---:|---:|\n";
                for r in &setup.rows {
                    out += &format!(
                        "| {} | {} | {} | {} | {} |\n",
                        r.build,
                        r.deaths_wall + r.deaths_own_trail + r.deaths_trail,
                        r.deaths_hot,
                        r.deaths_trail,
                        r.direct_hot
                    );
                }
            }
            out += "\nCadence looks in a world with no news:\n\n| build | cadence looks | quiet |\n|---|---:|---:|\n";
            for r in &setup.rows {
                out += &format!(
                    "| {} | {} | {} |\n",
                    r.build,
                    r.cadence_looks,
                    pct(r.quiet_share)
                );
            }
            out += "\nKills, direct and forced (row killed column):\n\n| |";
            for name in &setup.builds {
                out += &format!(" {name} |");
            }
            out += "\n|---|";
            out += &"---:|".repeat(setup.builds.len());
            out += "\n";
            for (name, row) in setup.builds.iter().zip(&setup.kills) {
                out += &format!("| {name} |");
                for n in row {
                    out += &format!(" {n} |");
                }
                out += "\n";
            }
            out += "\n";
        }
        out += &format!(
            "## Decision cost (wall clock, NOT deterministic, {} threads)\n\n",
            self.timing.threads
        );
        out += "| build | decisions | mean us | p99 us |\n|---|---:|---:|---:|\n";
        for t in &self.timing.builds {
            out += &format!(
                "| {} | {} | {:.1} | {:.1} |\n",
                t.build, t.decisions, t.mean_us, t.p99_us
            );
        }
        out += "\nPer setup, per look and per tick (the sum of the looks of a tick; ticks nobody looked in count 0):\n\n";
        out += "| setup | looks | look mean us | look p99 us | ticks | tick mean us | tick p99 us | tick p99.9 us | tick worst us |\n|---|---:|---:|---:|---:|---:|---:|---:|---:|\n";
        for t in &self.timing.setups {
            out += &format!(
                "| {} | {} | {:.1} | {:.1} | {} | {:.1} | {:.1} | {:.1} | {:.1} (tick {} of seed {}) |\n",
                t.setup,
                t.looks,
                t.look_mean_us,
                t.look_p99_us,
                t.ticks,
                t.tick_mean_us,
                t.tick_p99_us,
                t.tick_p999_us,
                t.tick_worst_us,
                t.tick_worst_at.0,
                t.tick_worst_at.1
            );
        }
        out += "\nLooks per detail level (deterministic):\n\n| setup | level | looks |\n|---|---|---:|\n";
        for t in &self.timing.setups {
            for (level, looks) in &t.levels {
                out += &format!("| {} | {level} | {looks} |\n", t.setup);
            }
        }
        out += "\nDecision hash per setup (deterministic; see `lab::decisions`):\n\n";
        for setup in &self.setups {
            out += &format!("- {}: `{}`\n", setup.name, setup.decision_hash);
        }
        out
    }

    /// JSON of the deterministic part only, for comparing runs.
    pub fn deterministic_json(&self) -> String {
        serde_json::to_string(&self.setups).expect("report serializes")
    }
}
