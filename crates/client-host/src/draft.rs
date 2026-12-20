//! The hosted match's draft: every value a break can
//! change, as one reflected resource the workbench's Match tab edits, plus what
//! the tab says about it (hints, status, the TOML export, the replicated view
//! when no server is hosted). Desktop only (the server is native only).
//!
//! The draft is what the player *wants*; the server decides when it lands
//! (`server::tuning`): `host` sends it with `HostHandle::propose`. Nothing here
//! checks a value; [`hints`] only says what a value will do.

use bevy::prelude::*;
use bevy::reflect::{GetPath, PartialReflect, ReflectRef};
use server::embedded::{MatchRulesDraft, MatchTuning, TuningState};
use shared::{Arena, ArenaSize, FogRules, GRIND_RANGE, MatchStatus, NetParams, SimParams};

/// The fog of the draft as plain fields (`FogRules` has an `Option`, and no
/// "off" state).
#[derive(Reflect, Clone, Copy, Debug, PartialEq)]
pub struct FogDraft {
    /// `[fog] enabled`: whether the room has fog at all.
    pub on: bool,
    pub glow: bool,
    pub sparks: bool,
    pub cone_angle: f32,
    pub cone_range: f32,
    pub proximity_radius: f32,
    /// The Glow radius follows the room's live `grind_range` (`glow_radius`
    /// absent in a config file); `glow_radius` is used when this is off.
    pub glow_live: bool,
    pub glow_radius: f32,
    pub sparks_radius: f32,
    pub sparks_secs: f32,
}

impl FogDraft {
    fn from_rules(fog: Option<FogRules>) -> Self {
        let rules = fog.unwrap_or(FogRules::DEFAULT);
        Self {
            on: fog.is_some(),
            glow: rules.glow,
            sparks: rules.sparks,
            cone_angle: rules.cone_angle,
            cone_range: rules.cone_range,
            proximity_radius: rules.proximity_radius,
            glow_live: rules.glow_radius.is_none(),
            glow_radius: rules.glow_radius.unwrap_or(GRIND_RANGE),
            sparks_radius: rules.sparks_radius,
            sparks_secs: rules.sparks_secs,
        }
    }

    fn to_rules(self) -> Option<FogRules> {
        self.on.then_some(FogRules {
            glow: self.glow,
            sparks: self.sparks,
            cone_angle: self.cone_angle,
            cone_range: self.cone_range,
            proximity_radius: self.proximity_radius,
            glow_radius: (!self.glow_live).then_some(self.glow_radius),
            sparks_radius: self.sparks_radius,
            sparks_secs: self.sparks_secs,
        })
    }
}

/// What the Match tab edits: `server::embedded::MatchTuning` as one reflected
/// resource. `Default` is the local-play config a hosted server starts with.
#[derive(Resource, Reflect, Clone, Debug, PartialEq)]
pub struct MatchDraft {
    pub physics: SimParams,
    pub arena: ArenaSize,
    pub net: NetParams,
    pub turn_interval_secs: f64,
    pub rules: MatchRulesDraft,
    pub fog: FogDraft,
}

impl MatchDraft {
    pub fn from_tuning(tuning: &MatchTuning) -> Self {
        Self {
            physics: tuning.physics,
            arena: tuning.arena,
            net: tuning.net,
            turn_interval_secs: tuning.turn_interval_secs,
            rules: tuning.rules,
            fog: FogDraft::from_rules(tuning.fog),
        }
    }

    pub fn to_tuning(&self) -> MatchTuning {
        MatchTuning {
            physics: self.physics,
            arena: self.arena,
            turn_interval_secs: self.turn_interval_secs,
            rules: self.rules,
            fog: self.fog.to_rules(),
            net: self.net,
        }
    }
}

impl Default for MatchDraft {
    fn default() -> Self {
        // The embedded local config always parses (the server tests load it);
        // the compiled defaults stand in if it ever did not.
        Self::from_tuning(&server::embedded::local_tuning(None).unwrap_or_default())
    }
}

/// One tunable key: where it is in the draft, the const it comes from (the
/// label, and the export comment) and a slider range hint.
#[derive(Clone, Copy, Debug)]
pub struct Key {
    /// Path in the draft (`physics.base_speed`).
    pub path: &'static str,
    /// The const (or config key) the value comes from.
    pub konst: &'static str,
    /// File the const lives in; empty when `konst` is a config key.
    pub file: &'static str,
    pub lo: f64,
    pub hi: f64,
}

const fn key(path: &'static str, konst: &'static str, file: &'static str, lo: f64, hi: f64) -> Key {
    Key {
        path,
        konst,
        file,
        lo,
        hi,
    }
}

const CONSTANTS: &str = "shared/src/constants.rs";
const SPAWN: &str = "shared/src/spawn.rs";
const PROTOCOL: &str = "shared/src/protocol.rs";
const VISIBILITY: &str = "shared/src/visibility.rs";
const MATCH_RULES: &str = "shared/src/match_rules.rs";

/// Every key of the draft the tab shows, in panel order.
pub const KEYS: &[Key] = &[
    key("physics.base_speed", "BASE_SPEED", CONSTANTS, 100.0, 1500.0),
    key(
        "physics.max_speed_mult",
        "MAX_SPEED_MULT",
        CONSTANTS,
        1.0,
        6.0,
    ),
    key(
        "physics.min_speed_mult",
        "MIN_SPEED_MULT",
        CONSTANTS,
        0.1,
        1.5,
    ),
    key(
        "physics.turn_speed_factor",
        "TURN_SPEED_FACTOR",
        CONSTANTS,
        0.5,
        1.0,
    ),
    key(
        "physics.speed_decay_per_sec",
        "SPEED_DECAY_PER_SEC",
        CONSTANTS,
        0.0,
        5.0,
    ),
    key(
        "physics.speed_recover_per_sec",
        "SPEED_RECOVER_PER_SEC",
        CONSTANTS,
        0.0,
        20.0,
    ),
    key("physics.grind_range", "GRIND_RANGE", CONSTANTS, 10.0, 300.0),
    key(
        "physics.arena_wall_grind",
        "ARENA_WALL_GRIND",
        CONSTANTS,
        0.0,
        2.0,
    ),
    key(
        "physics.grind_accel_per_sec",
        "GRIND_ACCEL_PER_SEC",
        CONSTANTS,
        0.0,
        5.0,
    ),
    key(
        "physics.own_grind_min_from_head",
        "OWN_GRIND_MIN_FROM_HEAD",
        CONSTANTS,
        0.0,
        20.0,
    ),
    key("physics.base_rubber", "BASE_RUBBER", CONSTANTS, 0.0, 400.0),
    key("physics.rubber_cost", "RUBBER_COST", CONSTANTS, 0.0, 10.0),
    key(
        "physics.rubber_regen_per_sec",
        "RUBBER_REGEN_PER_SEC",
        CONSTANTS,
        0.0,
        2.0,
    ),
    key(
        "physics.rubber_regen_floor",
        "RUBBER_REGEN_FLOOR",
        CONSTANTS,
        0.0,
        50.0,
    ),
    key(
        "physics.rubber_regen_delay_secs",
        "RUBBER_REGEN_DELAY_SECS",
        CONSTANTS,
        0.0,
        5.0,
    ),
    key(
        "physics.rubber_approach_per_sec",
        "RUBBER_APPROACH_PER_SEC",
        CONSTANTS,
        0.0,
        200.0,
    ),
    key(
        "physics.slow_down_distance",
        "SLOW_DOWN_DISTANCE",
        CONSTANTS,
        0.0,
        100.0,
    ),
    key(
        "physics.trail_max_length",
        "TRAIL_MAX_LENGTH",
        CONSTANTS,
        100.0,
        10000.0,
    ),
    key(
        "physics.brake_decel_per_sec",
        "BRAKE_DECEL_PER_SEC",
        CONSTANTS,
        0.0,
        20.0,
    ),
    key(
        "physics.brake_drain_per_sec",
        "BRAKE_DRAIN_PER_SEC",
        CONSTANTS,
        0.0,
        5.0,
    ),
    key(
        "physics.brake_refill_per_sec",
        "BRAKE_REFILL_PER_SEC",
        CONSTANTS,
        0.0,
        5.0,
    ),
    key("physics.walk_speed", "WALK_SPEED", CONSTANTS, 0.0, 300.0),
    key(
        "physics.reload_duration_secs",
        "RELOAD_DURATION_SECS",
        CONSTANTS,
        0.0,
        30.0,
    ),
    key(
        "physics.soldier_radius",
        "SOLDIER_RADIUS",
        CONSTANTS,
        0.5,
        30.0,
    ),
    key("physics.rider_radius", "RIDER_RADIUS", CONSTANTS, 0.5, 30.0),
    key("physics.trail_height", "TRAIL_HEIGHT", CONSTANTS, 0.5, 60.0),
    key("physics.rider_height", "RIDER_HEIGHT", CONSTANTS, 0.5, 60.0),
    key(
        "physics.soldier_height",
        "SOLDIER_HEIGHT",
        CONSTANTS,
        0.5,
        60.0,
    ),
    key("physics.eye_height", "EYE_HEIGHT", CONSTANTS, 0.5, 60.0),
    key(
        "physics.spawn_clearance",
        "SPAWN_CLEARANCE",
        SPAWN,
        0.0,
        300.0,
    ),
    key(
        "physics.spawn_forward_secs",
        "SPAWN_FORWARD_SECS",
        SPAWN,
        0.0,
        5.0,
    ),
    key(
        "physics.spawn_wall_margin",
        "SPAWN_WALL_MARGIN",
        SPAWN,
        0.0,
        400.0,
    ),
    key("arena.width", "ARENA_WIDTH", CONSTANTS, 100.0, 10000.0),
    key("arena.height", "ARENA_HEIGHT", CONSTANTS, 100.0, 10000.0),
    key(
        "net.late_window_ticks",
        "TURN_LATE_WINDOW_TICKS",
        PROTOCOL,
        0.0,
        60.0,
    ),
    key(
        "net.max_lead_ticks",
        "TURN_MAX_LEAD_TICKS",
        PROTOCOL,
        0.0,
        240.0,
    ),
    key("net.queue_cap", "TURN_QUEUE_CAP", PROTOCOL, 1.0, 128.0),
    key("net.batch_max", "TURN_BATCH_MAX", PROTOCOL, 1.0, 64.0),
    key(
        "net.resend_ticks",
        "TURN_RESEND_TICKS",
        PROTOCOL,
        1.0,
        240.0,
    ),
    key(
        "turn_interval_secs",
        "MIN_TURN_INTERVAL_SECS",
        CONSTANTS,
        0.005,
        0.5,
    ),
    key("rules.rounds", "[match] rounds", "", 1.0, 20.0),
    key(
        "rules.intermission_secs",
        "[round] countdown_secs",
        "",
        0.0,
        30.0,
    ),
    key(
        "rules.wind_down_secs",
        "[round] wind_down_secs",
        "",
        0.0,
        30.0,
    ),
    key(
        "rules.end_screen_secs",
        "[match] end_screen_secs",
        "",
        0.0,
        60.0,
    ),
    key("rules.round_secs", "[round] secs", "", 0.0, 600.0),
    key("rules.respawn_anytime", "[round] respawn", "", 0.0, 1.0),
    key(
        "rules.respawn_delay_secs",
        "RESPAWN_DELAY_TICKS",
        MATCH_RULES,
        0.0,
        30.0,
    ),
    key("rules.last_standing", "[round] last_standing", "", 0.0, 1.0),
    key(
        "rules.end_without_humans",
        "[round] end_without_humans",
        "",
        0.0,
        1.0,
    ),
    key(
        "rules.end_without_humans_secs",
        "[round] end_without_humans_secs",
        "",
        0.0,
        30.0,
    ),
    key("fog.on", "[fog] enabled", "", 0.0, 1.0),
    key("fog.glow", "[fog] glow", "", 0.0, 1.0),
    key("fog.sparks", "[fog] sparks", "", 0.0, 1.0),
    key("fog.cone_angle", "[fog] cone_angle", "", 1.0, 359.0),
    key("fog.cone_range", "[fog] cone_range", "", 50.0, 2000.0),
    key(
        "fog.proximity_radius",
        "FOG_PROXIMITY_RADIUS",
        VISIBILITY,
        0.0,
        400.0,
    ),
    key("fog.glow_live", "grind_range", CONSTANTS, 0.0, 1.0),
    key("fog.glow_radius", "FOG_GLOW_RADIUS", VISIBILITY, 0.0, 400.0),
    key(
        "fog.sparks_radius",
        "FOG_SPARKS_RADIUS",
        VISIBILITY,
        0.0,
        600.0,
    ),
    key("fog.sparks_secs", "FOG_SPARKS_SECS", VISIBILITY, 0.0, 10.0),
];

/// The part of `KEYS` a table of the export prints: `(table, key in the
/// table, path in the draft)`. `[physics]`, `[arena]` and `[net]` are new
/// tables (their keys are the field names); the rest go under tables every
/// config already has.
fn physics_arena_net() -> impl Iterator<Item = (&'static str, &'static str, &'static Key)> {
    KEYS.iter().filter_map(|k| {
        let (table, name) = k.path.split_once('.')?;
        matches!(table, "physics" | "arena" | "net").then_some((table, name, k))
    })
}

/// How a value is written in a config file.
#[derive(Clone, Copy)]
enum Kind {
    Float,
    /// A whole number of seconds (the config key is an integer).
    WholeSecs,
    Int,
    Bool,
    /// `respawn = "anytime"` or `"next_round"`.
    Respawn,
}

/// A key of an existing config table: where it goes, what it is called there.
struct Placed {
    /// `match`, `round` or `fog`.
    table: &'static str,
    name: &'static str,
    path: &'static str,
    kind: Kind,
}

const fn placed(table: &'static str, name: &'static str, path: &'static str, kind: Kind) -> Placed {
    Placed {
        table,
        name,
        path,
        kind,
    }
}

const PLACED: &[Placed] = &[
    placed("match", "rounds", "rules.rounds", Kind::Int),
    placed(
        "round",
        "countdown_secs",
        "rules.intermission_secs",
        Kind::WholeSecs,
    ),
    placed(
        "round",
        "wind_down_secs",
        "rules.wind_down_secs",
        Kind::WholeSecs,
    ),
    placed(
        "match",
        "end_screen_secs",
        "rules.end_screen_secs",
        Kind::WholeSecs,
    ),
    placed("round", "secs", "rules.round_secs", Kind::WholeSecs),
    placed("round", "respawn", "rules.respawn_anytime", Kind::Respawn),
    placed(
        "round",
        "respawn_delay_secs",
        "rules.respawn_delay_secs",
        Kind::Float,
    ),
    placed("round", "last_standing", "rules.last_standing", Kind::Bool),
    placed(
        "round",
        "end_without_humans",
        "rules.end_without_humans",
        Kind::Bool,
    ),
    placed(
        "round",
        "end_without_humans_secs",
        "rules.end_without_humans_secs",
        Kind::WholeSecs,
    ),
    placed(
        "round",
        "turn_interval_secs",
        "turn_interval_secs",
        Kind::Float,
    ),
    placed("fog", "enabled", "fog.on", Kind::Bool),
    placed("fog", "glow", "fog.glow", Kind::Bool),
    placed("fog", "sparks", "fog.sparks", Kind::Bool),
    placed("fog", "cone_angle", "fog.cone_angle", Kind::Float),
    placed("fog", "cone_range", "fog.cone_range", Kind::Float),
    placed(
        "fog",
        "proximity_radius",
        "fog.proximity_radius",
        Kind::Float,
    ),
    placed("fog", "sparks_radius", "fog.sparks_radius", Kind::Float),
    placed("fog", "sparks_secs", "fog.sparks_secs", Kind::Float),
];

/// A scalar of the draft as text, `None` for any other type.
fn scalar_text(value: &dyn PartialReflect) -> Option<String> {
    if let Some(v) = value.try_downcast_ref::<f32>() {
        Some(format!("{v:?}"))
    } else if let Some(v) = value.try_downcast_ref::<f64>() {
        Some(format!("{v:?}"))
    } else if let Some(v) = value.try_downcast_ref::<u32>() {
        Some(v.to_string())
    } else if let Some(v) = value.try_downcast_ref::<i32>() {
        Some(v.to_string())
    } else {
        value.try_downcast_ref::<bool>().map(ToString::to_string)
    }
}

fn scalar_f64(value: &dyn PartialReflect) -> Option<f64> {
    if let Some(v) = value.try_downcast_ref::<f32>() {
        Some(f64::from(*v))
    } else {
        value.try_downcast_ref::<f64>().copied()
    }
}

/// A draft value as TOML: `NaN` and `inf` are spelled `nan` and `inf`.
fn toml_text(text: &str) -> String {
    match text {
        "NaN" => "nan".to_owned(),
        other => other.to_owned(),
    }
}

fn differs(now: &MatchDraft, base: &MatchDraft, path: &str) -> bool {
    let a = now.reflect_path(path).ok().and_then(scalar_text);
    let b = base.reflect_path(path).ok().and_then(scalar_text);
    a != b
}

fn comment(key: Option<&Key>) -> String {
    match key {
        Some(k) if !k.file.is_empty() => format!(" # {} in {}", k.konst, k.file),
        _ => String::new(),
    }
}

fn key_of(path: &str) -> Option<&'static Key> {
    KEYS.iter().find(|k| k.path == path)
}

/// The changed keys of `now` against `base` as TOML for a server config:
/// `[physics]`, `[arena]` and `[net]` tables (new tables, safe to paste) with a
/// `# CONST in file` comment per key, and the keys of `[match]`, `[round]` and
/// `[fog]` bare under a `# add under [table]:` comment, since every config
/// already has those headers. Empty when nothing differs.
pub fn export_toml(now: &MatchDraft, base: &MatchDraft) -> String {
    let mut blocks: Vec<String> = Vec::new();
    for table in ["physics", "arena", "net"] {
        let lines: Vec<String> = physics_arena_net()
            .filter(|(t, _, k)| *t == table && differs(now, base, k.path))
            .filter_map(|(_, name, k)| {
                let text = scalar_text(now.reflect_path(k.path).ok()?)?;
                Some(format!("{name} = {}{}", toml_text(&text), comment(Some(k))))
            })
            .collect();
        if !lines.is_empty() {
            blocks.push(format!("[{table}]\n{}", lines.join("\n")));
        }
    }
    for table in ["match", "round", "fog"] {
        let mut lines: Vec<String> = PLACED
            .iter()
            .filter(|p| p.table == table && differs(now, base, p.path))
            .filter_map(|p| placed_line(now, p))
            .collect();
        if table == "fog" {
            lines.extend(glow_radius_line(now, base));
        }
        if !lines.is_empty() {
            blocks.push(format!("# add under [{table}]:\n{}", lines.join("\n")));
        }
    }
    blocks.join("\n\n")
}

/// A placed key's value as config text; `Err` with the plain text when a
/// config cannot hold it (a whole-seconds key given a fraction).
fn placed_value(now: &MatchDraft, p: &Placed) -> Option<Result<String, String>> {
    let value = now.reflect_path(p.path).ok()?;
    let text = scalar_text(value)?;
    Some(match p.kind {
        Kind::Float | Kind::Int | Kind::Bool => Ok(toml_text(&text)),
        Kind::WholeSecs => match scalar_f64(value) {
            Some(secs) if secs.fract() == 0.0 && secs >= 0.0 && secs < f64::from(u32::MAX) => {
                Ok((secs as u32).to_string())
            }
            _ => Err(toml_text(&text)),
        },
        Kind::Respawn => Ok(if text == "true" {
            "\"anytime\"".to_owned()
        } else {
            "\"next_round\"".to_owned()
        }),
    })
}

fn placed_line(now: &MatchDraft, p: &Placed) -> Option<String> {
    let (value, note) = match placed_value(now, p)? {
        Ok(value) => (value, ""),
        Err(value) => (value, "  # this key takes whole seconds in a config file"),
    };
    let konst = match p.path {
        "rules.respawn_delay_secs"
        | "turn_interval_secs"
        | "fog.proximity_radius"
        | "fog.sparks_radius"
        | "fog.sparks_secs" => comment(key_of(p.path)),
        _ => String::new(),
    };
    Some(format!("{} = {value}{konst}{note}", p.name))
}

/// `glow_radius` is a key of the config only while it is set; following the
/// live grind range is the key being absent.
fn glow_radius_line(now: &MatchDraft, base: &MatchDraft) -> Option<String> {
    if now.fog.glow_live {
        return (!base.fog.glow_live)
            .then(|| "# remove glow_radius: the glow follows the room's grind range".to_owned());
    }
    let moved = base.fog.glow_live || differs(now, base, "fog.glow_radius");
    moved.then(|| {
        format!(
            "glow_radius = {}{}",
            toml_text(&format!("{:?}", now.fog.glow_radius)),
            comment(key_of("fog.glow_radius"))
        )
    })
}

/// What a Save writes for the draft `now` against `base`.
#[derive(Debug, Default, PartialEq)]
pub struct SaveEdits {
    /// `(file under crates/, CONST, literal)`: the physics, arena and net
    /// keys, whose const is the value of every room (no config sets them).
    pub consts: Vec<(&'static str, &'static str, String)>,
    /// `(table, key, TOML value)` of the local config, `None` to remove the
    /// key: the match, round and fog keys, which every config sets.
    pub keys: Vec<(&'static str, &'static str, Option<String>)>,
    /// What cannot be written, and why.
    pub skipped: Vec<String>,
}

pub fn save_edits(now: &MatchDraft, base: &MatchDraft) -> SaveEdits {
    let mut edits = SaveEdits::default();
    for (_, _, k) in physics_arena_net().filter(|(.., k)| differs(now, base, k.path)) {
        let Ok(value) = now.reflect_path(k.path) else {
            continue;
        };
        match scalar_text(value) {
            Some(text) if scalar_f64(value).is_none_or(f64::is_finite) => {
                edits.consts.push((k.file, k.konst, text));
            }
            _ => edits
                .skipped
                .push(format!("{}: not a finite number", k.path)),
        }
    }
    for p in PLACED.iter().filter(|p| differs(now, base, p.path)) {
        match placed_value(now, p) {
            Some(Ok(value)) => edits.keys.push((p.table, p.name, Some(value))),
            Some(Err(value)) => edits.skipped.push(format!(
                "[{}] {} = {value}: this key takes whole seconds",
                p.table, p.name
            )),
            None => {}
        }
    }
    if now.fog.glow_live {
        if !base.fog.glow_live {
            edits.keys.push(("fog", "glow_radius", None));
        }
    } else if base.fog.glow_live || differs(now, base, "fog.glow_radius") {
        let text = toml_text(&format!("{:?}", now.fog.glow_radius));
        edits.keys.push(("fog", "glow_radius", Some(text)));
    }
    edits
}

/// Ticks of a break the server needs to apply a change (`TUNING_HOLD_TICKS`),
/// in seconds.
const HOLD_SECS: f64 = 0.5;
/// Arena side from which the bots' grids are heavy (the server warns too).
const BIG_ARENA_SIDE: f32 = 10_000.0;
/// Lightyear 0.28's `MAX_INPUT_LOOKAHEAD_TICKS` (private, in
/// `lightyear_inputs::server`): its server drops an input message whose end
/// tick is more than this far ahead. `TURN_MAX_LEAD_TICKS` mirrors it.
const LIGHTYEAR_INPUT_LOOKAHEAD_TICKS: i32 = 64;
/// The bots' fine grid cell, world units.
const BOT_CELL: f64 = 20.0;
/// Bytes a room of about 8 bots holds per fine cell in one thread (measured in
/// the lab, `bots::space::BYTES_PER_CELL`).
const BOT_BYTES_PER_CELL: f64 = 45.0;

/// Call `f(path, value)` for every non-struct field under `value`.
fn walk(
    value: &dyn PartialReflect,
    path: &mut String,
    f: &mut impl FnMut(&str, &dyn PartialReflect),
) {
    if let ReflectRef::Struct(s) = value.reflect_ref() {
        for i in 0..s.field_len() {
            let (Some(name), Some(field)) = (s.name_at(i), s.field_at(i)) else {
                continue;
            };
            let len = path.len();
            if !path.is_empty() {
                path.push('.');
            }
            path.push_str(name);
            walk(field, path, f);
            path.truncate(len);
        }
    } else {
        f(path, value);
    }
}

/// The bots' grid memory for `arena` (a room of about 8 bots, one thread), as text; `None` for a
/// size that is not a positive finite one.
pub fn bot_memory_estimate(arena: &ArenaSize) -> Option<String> {
    let (w, h) = (f64::from(arena.width), f64::from(arena.height));
    if !(w.is_finite() && h.is_finite() && w > 0.0 && h > 0.0) {
        return None;
    }
    let cells = (w / BOT_CELL).ceil() * (h / BOT_CELL).ceil();
    let mb = cells * BOT_BYTES_PER_CELL / 1.0e6;
    Some(format!(
        "the bots' grids for {w} x {h}: about {mb:.1} MB for a room of 8 bots ({cells:.0} cells)"
    ))
}

/// What the drafted values will do, as lines for the panel. Nothing is
/// refused: these are notes, in the order they matter.
pub fn hints(draft: &MatchDraft) -> Vec<String> {
    let mut out = Vec::new();
    walk(
        draft.as_partial_reflect(),
        &mut String::new(),
        &mut |path, value| {
            if scalar_f64(value).is_some_and(|v| !v.is_finite()) {
                out.push(format!(
                    "{path} is not a finite number: riders may turn NaN"
                ));
            }
        },
    );
    let physics = &draft.physics;
    if physics.spawn_clearance.is_nan() || physics.spawn_clearance <= 0.0 {
        out.push(
            "spawn_clearance is not above 0: the spawn search falls back to a coarse grid".into(),
        );
    }
    let ArenaSize { width, height } = draft.arena;
    let positive = |side: f32| side.is_finite() && side > 0.0;
    if !(positive(width) && positive(height)) {
        out.push(format!(
            "arena {width} x {height} is not a positive size: riders cannot be placed"
        ));
    } else {
        if width.max(height) > BIG_ARENA_SIDE {
            out.push("an arena this big slows the bots: their grids grow with the area".into());
        }
    }
    if physics != &SimParams::DEFAULT {
        out.push(
            "bot tuning was fitted to the default physics: bots may play worse on these values"
                .into(),
        );
    }
    let net = &draft.net;
    if net.resend_ticks <= net.late_window_ticks {
        out.push(format!(
            "resend_ticks {} is not above late_window_ticks {}: a command stops being repeated              before the server would stop accepting it",
            net.resend_ticks, net.late_window_ticks
        ));
    }
    if net.max_lead_ticks > LIGHTYEAR_INPUT_LOOKAHEAD_TICKS {
        out.push(format!(
            "max_lead_ticks {} is above Lightyear's input lookahead of              {LIGHTYEAR_INPUT_LOOKAHEAD_TICKS} ticks: its server drops the rider's input stream              that far ahead",
            net.max_lead_ticks
        ));
    }
    let breaks = [draft.rules.intermission_secs, draft.rules.end_screen_secs];
    if breaks.iter().any(|b| b.is_nan() || *b < HOLD_SECS) {
        out.push(format!(
            "a break shorter than {HOLD_SECS} s: nothing can apply in it (the draft would wait)"
        ));
    }
    out
}

/// Where the draft stands against the hosted server.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum DraftStatus {
    /// The server plays the draft.
    Applied,
    /// The draft differs and was not sent yet.
    NotSent,
    /// Sent; waits for a break.
    Pending,
    /// Sent; the physics landed, the match rules wait for the next match.
    PendingRules,
}

impl DraftStatus {
    pub fn text(self) -> &'static str {
        match self {
            Self::Applied => "applied: the server plays these values",
            Self::NotSent => "draft not sent yet: press Apply at next break",
            Self::Pending => "pending, next round: it lands in the next break",
            Self::PendingRules => "pending: match rules land at the next match",
        }
    }
}

fn same_tuning(a: &MatchTuning, b: &MatchTuning) -> bool {
    // Debug text so NaN equals NaN.
    format!("{a:?}") == format!("{b:?}")
}

/// The draft's standing against the server's state.
pub fn status(draft: &MatchDraft, state: &TuningState) -> DraftStatus {
    let want = draft.to_tuning();
    match &state.pending {
        Some(pending) if same_tuning(pending, &want) => {
            let rules_only = same_tuning(
                &MatchTuning {
                    rules: state.applied.rules,
                    ..pending.clone()
                },
                &state.applied,
            );
            if rules_only {
                DraftStatus::PendingRules
            } else {
                DraftStatus::Pending
            }
        }
        _ if same_tuning(&state.applied, &want) => DraftStatus::Applied,
        _ => DraftStatus::NotSent,
    }
}

/// What the room replicates, as `(path, value)` lines for a read-only view.
/// Filled from the Arena and the match status entity.
#[derive(Resource, Default)]
pub struct RoomView {
    seen: Option<(SimParams, ArenaSize, NetParams, Option<FogRules>)>,
    /// Empty before a room is joined.
    pub lines: Vec<(String, String)>,
}

/// Keep [`RoomView`] on what the joined room replicates.
pub fn read_room(
    arena: Query<(&SimParams, &ArenaSize, &NetParams), With<Arena>>,
    status: Query<Option<&FogRules>, With<MatchStatus>>,
    mut view: ResMut<RoomView>,
) {
    let Ok((sim, size, net)) = arena.single() else {
        if view.seen.take().is_some() {
            view.lines.clear();
        }
        return;
    };
    let fog = status.single().ok().flatten().copied();
    let now = (*sim, *size, *net, fog);
    if view.seen == Some(now) {
        return;
    }
    let mut lines = Vec::new();
    let mut add = |name: &str, value: &dyn PartialReflect| {
        walk(value, &mut name.to_owned(), &mut |path, leaf| {
            lines.push((path.to_owned(), format!("{leaf:?}")));
        });
    };
    add("physics", sim.as_partial_reflect());
    add("arena", size.as_partial_reflect());
    add("net", net.as_partial_reflect());
    match &fog {
        Some(rules) => add("fog", rules.as_partial_reflect()),
        None => lines.push(("fog".to_owned(), "off".to_owned())),
    }
    view.seen = Some(now);
    view.lines = lines;
}

#[cfg(test)]
mod tests {
    use super::*;
    use server::embedded::MatchRulesDraft;

    fn base() -> MatchDraft {
        MatchDraft::default()
    }

    #[test]
    fn the_default_draft_is_the_local_rooms() {
        let draft = base();
        assert_eq!(draft.physics, SimParams::DEFAULT);
        assert!(!draft.fog.on, "local.toml has fog off");
        assert_eq!(export_toml(&draft, &base()), "");
        assert!(hints(&draft).is_empty(), "{:?}", hints(&draft));
    }

    #[test]
    fn a_draft_round_trips_through_the_tuning() {
        let mut tuning = server::embedded::local_tuning(None).unwrap();
        tuning.physics.base_speed = 500.0;
        tuning.fog = Some(FogRules {
            glow_radius: Some(33.0),
            sparks_secs: 4.0,
            ..FogRules::DEFAULT
        });
        assert_eq!(MatchDraft::from_tuning(&tuning).to_tuning(), tuning);
        tuning.fog = None;
        assert_eq!(MatchDraft::from_tuning(&tuning).to_tuning(), tuning);
    }

    #[test]
    fn every_key_is_a_scalar_of_the_draft() {
        let draft = base();
        for key in KEYS {
            let value = draft
                .reflect_path(key.path)
                .unwrap_or_else(|e| panic!("{}: {e}", key.path));
            assert!(scalar_text(value).is_some(), "{}", key.path);
        }
    }

    #[test]
    fn a_changed_physics_key_prints_in_a_new_table_with_its_const() {
        let mut draft = base();
        draft.physics.base_speed = 400.0;
        draft.physics.trail_max_length = 3000.0;
        draft.arena.width = 3000.0;
        draft.net.late_window_ticks = 6;
        assert_eq!(
            export_toml(&draft, &base()),
            "[physics]\n\
             base_speed = 400.0 # BASE_SPEED in shared/src/constants.rs\n\
             trail_max_length = 3000.0 # TRAIL_MAX_LENGTH in shared/src/constants.rs\n\
             \n\
             [arena]\n\
             width = 3000.0 # ARENA_WIDTH in shared/src/constants.rs\n\
             \n\
             [net]\n\
             late_window_ticks = 6 # TURN_LATE_WINDOW_TICKS in shared/src/protocol.rs"
        );
    }

    #[test]
    fn round_keys_print_bare_under_a_comment_never_a_second_header() {
        let mut draft = base();
        draft.turn_interval_secs = 0.07;
        draft.rules = MatchRulesDraft {
            rounds: 3,
            respawn_anytime: true,
            respawn_delay_secs: 3.5,
            round_secs: 60.0,
            intermission_secs: 2.5,
            ..draft.rules
        };
        let text = export_toml(&draft, &base());
        assert_eq!(
            text,
            "# add under [match]:\n\
             rounds = 3\n\
             \n\
             # add under [round]:\n\
             countdown_secs = 2.5  # this key takes whole seconds in a config file\n\
             secs = 60\n\
             respawn = \"anytime\"\n\
             respawn_delay_secs = 3.5 # RESPAWN_DELAY_TICKS in shared/src/match_rules.rs\n\
             turn_interval_secs = 0.07 # MIN_TURN_INTERVAL_SECS in shared/src/constants.rs"
        );
        assert!(!text.contains("[round]\n") && !text.contains("[match]\n"));
    }

    #[test]
    fn fog_keys_and_nan_print_as_toml() {
        let mut draft = base();
        draft.fog.sparks_radius = 200.0;
        draft.fog.glow_live = false;
        draft.fog.glow_radius = 50.0;
        draft.physics.grind_range = f32::NAN;
        let text = export_toml(&draft, &base());
        assert!(text.contains("grind_range = nan "), "{text}");
        assert!(
            text.contains("# add under [fog]:\nsparks_radius = 200.0 # FOG_SPARKS_RADIUS"),
            "{text}"
        );
        assert!(
            text.contains("glow_radius = 50.0 # FOG_GLOW_RADIUS"),
            "{text}"
        );
        // Back to following the grind range: the key goes away.
        let mut back = base();
        back.fog.glow_live = true;
        assert!(export_toml(&back, &draft).contains("remove glow_radius"));
    }

    #[test]
    fn a_save_writes_physics_into_consts_and_rules_into_the_config() {
        let mut draft = base();
        assert_eq!(save_edits(&draft, &base()), SaveEdits::default());
        draft.physics.base_speed = 400.0;
        draft.net.late_window_ticks = 6;
        draft.physics.grind_range = f32::NAN;
        draft.rules.rounds = 3;
        draft.rules.intermission_secs = 2.5;
        draft.fog.glow_live = false;
        let edits = save_edits(&draft, &base());
        assert_eq!(
            edits.consts,
            [
                (CONSTANTS, "BASE_SPEED", "400.0".to_owned()),
                (PROTOCOL, "TURN_LATE_WINDOW_TICKS", "6".to_owned()),
            ]
        );
        assert_eq!(
            edits.keys,
            [
                ("match", "rounds", Some("3".to_owned())),
                (
                    "fog",
                    "glow_radius",
                    Some(format!("{:?}", draft.fog.glow_radius))
                ),
            ]
        );
        assert_eq!(edits.skipped.len(), 2, "{:?}", edits.skipped);
        // Back to following the grind range removes the key.
        let mut back = base();
        back.fog.glow_live = true;
        assert!(
            save_edits(&back, &draft)
                .keys
                .contains(&("fog", "glow_radius", None))
        );
    }

    #[test]
    fn hints_name_what_a_value_will_do() {
        let mut draft = base();
        draft.physics.spawn_clearance = 0.0;
        draft.physics.max_speed_mult = f32::INFINITY;
        draft.arena = ArenaSize {
            width: 12_000.0,
            height: 10.0,
        };
        draft.rules.intermission_secs = 0.0;
        let text = hints(&draft).join("\n");
        for needle in [
            "max_speed_mult is not a finite number",
            "spawn_clearance is not above 0",
            "slows the bots",
            "fitted to the default physics",
            "shorter than 0.5 s",
        ] {
            assert!(text.contains(needle), "{needle} missing from {text}");
        }
        let mut empty = base();
        empty.arena.width = 0.0;
        assert!(hints(&empty)[0].contains("not a positive size"));
    }

    #[test]
    fn the_memory_estimate_follows_the_measured_bytes_per_cell() {
        let side = |s| ArenaSize {
            width: s,
            height: s,
        };
        assert!(
            bot_memory_estimate(&side(2000.0))
                .unwrap()
                .contains("about 0.5 MB")
        );
        assert!(
            bot_memory_estimate(&side(12_000.0))
                .unwrap()
                .contains("about 16.2 MB")
        );
        assert!(bot_memory_estimate(&side(0.0)).is_none());
        assert!(bot_memory_estimate(&side(f32::NAN)).is_none());
    }

    #[test]
    fn the_status_tells_applied_from_pending_from_unsent() {
        let applied = server::embedded::local_tuning(None).unwrap();
        let mut state = TuningState::new(applied.clone());
        let mut draft = MatchDraft::from_tuning(&applied);
        assert_eq!(status(&draft, &state), DraftStatus::Applied);
        draft.physics.base_speed = 500.0;
        assert_eq!(status(&draft, &state), DraftStatus::NotSent);
        state.propose(draft.to_tuning());
        assert_eq!(status(&draft, &state), DraftStatus::Pending);
        // The values landed; only new rules are left to wait for a match.
        state.pending = None;
        state.applied = draft.to_tuning();
        assert_eq!(status(&draft, &state), DraftStatus::Applied);
        draft.rules.rounds += 1;
        state.propose(draft.to_tuning());
        assert_eq!(status(&draft, &state), DraftStatus::PendingRules);
    }

    #[test]
    fn the_replicated_room_is_listed_for_reading() {
        let mut app = App::new();
        app.init_resource::<RoomView>();
        app.add_systems(Update, read_room);
        app.update();
        assert!(app.world().resource::<RoomView>().lines.is_empty());
        app.world_mut().spawn((
            Arena,
            SimParams {
                base_speed: 700.0,
                ..SimParams::DEFAULT
            },
            ArenaSize::default(),
            NetParams::DEFAULT,
        ));
        app.world_mut()
            .spawn((MatchStatus::default(), FogRules::DEFAULT));
        app.update();
        let lines = &app.world().resource::<RoomView>().lines;
        assert!(lines.contains(&("physics.base_speed".to_owned(), "700.0".to_owned())));
        assert!(lines.iter().any(|(k, _)| k == "arena.width"));
        assert!(lines.iter().any(|(k, _)| k == "fog.sparks_secs"));
    }
}
