//! The tables a mode describes its setup and its zones with.

use bevy_math::Vec2;
use game::api::{MAX_ZONES, MatchSetup, ZoneRole, ZoneSpec};
use mlua::{Lua, LuaSerdeExt, Table, Value};
use scene::room::mode::{ATTACK_RATE, DEFEND_RATE, IDLE_REGEN_RATE, TEAM_SPREAD};
use serde::Deserialize;
use serde::de::DeserializeOwned;
use shared::spawn::{Formation, Region, SpawnLayout};
use shared::{TeamId, TeamInfo, Teams, Zone, ZoneBehavior, ZoneOwner, ZoneShape, ZoneStyle};

use crate::bindings::{bounded, cap_list};

/// Most teams of a mode.
const MAX_TEAMS: usize = 16;

/// Deserialize a table a script gave, clipped and bounded first.
pub(super) fn read<T: DeserializeOwned>(lua: &Lua, table: Table) -> mlua::Result<T> {
    lua.from_value(bounded(lua, Value::Table(table), 0)?)
}

/// What `match.configure` takes.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct MatchTable {
    rounds: Option<u32>,
    round_secs: Option<f64>,
    respawn: Option<RespawnName>,
    respawn_delay_secs: Option<f64>,
    last_standing: Option<bool>,
    end_without_humans: Option<bool>,
    end_without_humans_secs: Option<f64>,
    intermission_secs: Option<f64>,
    countdown_secs: Option<f64>,
    wind_down_secs: Option<f64>,
    end_screen_secs: Option<f64>,
    awards_points: Option<bool>,
    round_win_points: Option<i32>,
    score_target: Option<i32>,
    needs_human: Option<bool>,
}

#[derive(Deserialize)]
#[serde(rename_all = "snake_case")]
enum RespawnName {
    Anytime,
    NextRound,
}

impl MatchTable {
    /// Set what the table gives, and nothing else.
    pub fn apply(self, to: &mut MatchSetup) {
        macro_rules! set {
            ($($field:ident),+) => {
                $(if let Some(value) = self.$field {
                    to.$field = value;
                })+
            };
        }
        set!(
            rounds,
            round_secs,
            respawn_delay_secs,
            last_standing,
            end_without_humans,
            end_without_humans_secs,
            intermission_secs,
            wind_down_secs,
            end_screen_secs,
            awards_points,
            round_win_points,
            needs_human
        );
        if let Some(respawn) = self.respawn {
            to.respawn_anytime = matches!(respawn, RespawnName::Anytime);
        }
        to.countdown_secs = self.countdown_secs.or(to.countdown_secs);
        to.score_target = self.score_target.or(to.score_target);
    }
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct TeamTable {
    name: String,
    hue: f32,
    spread: Option<f32>,
}

/// The list `match.set_teams` takes.
pub(super) fn teams(lua: &Lua, list: Table) -> mlua::Result<Teams> {
    cap_list(&Value::Table(list.clone()), "teams", MAX_TEAMS)?;
    let mut teams: Vec<TeamInfo> = Vec::new();
    for (id, entry) in (0..=u8::MAX).zip(list.sequence_values::<Table>()) {
        let team: TeamTable = read(lua, entry?)?;
        if teams.iter().any(|other| other.name == team.name) {
            return Err(mlua::Error::runtime(format!(
                "two teams are named {:?}",
                team.name
            )));
        }
        teams.push(TeamInfo {
            id: TeamId(id),
            name: team.name,
            hue: team.hue,
            spread: team.spread.unwrap_or(TEAM_SPREAD),
            ..TeamInfo::default()
        });
    }
    Ok(Teams(teams))
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct SideTable {
    region: [f32; 4],
    heading: Option<HeadingName>,
    #[serde(default)]
    slots: Vec<[f32; 2]>,
}

#[derive(Clone, Copy, Deserialize)]
#[serde(rename_all = "snake_case")]
enum HeadingName {
    Right,
    Left,
    Up,
    Down,
}

impl SideTable {
    fn region(&self) -> Region {
        let [x1, y1, x2, y2] = self.region;
        let (a, b) = (Vec2::new(x1, y1), Vec2::new(x2, y2));
        Region {
            min: a.min(b),
            max: a.max(b),
        }
    }

    fn formation(self) -> Formation {
        Formation {
            region: self.region(),
            heading: match self.heading {
                None | Some(HeadingName::Right) => Vec2::X,
                Some(HeadingName::Left) => Vec2::NEG_X,
                Some(HeadingName::Up) => Vec2::Y,
                Some(HeadingName::Down) => Vec2::NEG_Y,
            },
            slots: self.slots.into_iter().map(Vec2::from).collect(),
        }
    }
}

/// The table `match.set_spawns` takes.
pub(super) fn spawns(lua: &Lua, table: Table) -> mlua::Result<SpawnLayout> {
    for pair in table.pairs::<Value, Value>() {
        let (key, _) = pair?;
        let known = matches!(&key, Value::String(key) if *key == "layout" || *key == "teams");
        if !known {
            return Err(mlua::Error::runtime("match.set_spawns takes layout, teams"));
        }
    }
    let list: Option<Table> = table.get("teams")?;
    let mut sides = Vec::new();
    if let Some(list) = list {
        cap_list(&Value::Table(list.clone()), "teams", MAX_TEAMS)?;
        // One at a time: the slots sit a level deeper than `bounded` allows
        // from the whole table.
        for side in list.sequence_values::<Table>() {
            sides.push(read::<SideTable>(lua, side?)?);
        }
    }
    let layout: String = table.get("layout")?;
    match layout.as_str() {
        "random" if sides.is_empty() => Ok(SpawnLayout::RandomSafe),
        "random" => Err(mlua::Error::runtime("the random layout takes no teams")),
        "regions" => Ok(SpawnLayout::TeamRegions(
            sides.iter().map(SideTable::region).collect(),
        )),
        "formation" => Ok(SpawnLayout::Formation(
            sides.into_iter().map(SideTable::formation).collect(),
        )),
        _ => Err(mlua::Error::runtime(
            "layout is \"random\", \"regions\" or \"formation\"",
        )),
    }
}

/// What `zones.add` takes, but its `owner`.
#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ZoneTable {
    circle: Option<CircleTable>,
    rect: Option<RectTable>,
    conquest: Option<ConquestTable>,
    shrink: Option<ShrinkTable>,
    #[serde(default)]
    lethal_edge: bool,
    #[serde(default)]
    destination: bool,
    #[serde(default)]
    style: StyleTable,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct CircleTable {
    center: [f32; 2],
    radius: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct RectTable {
    #[serde(alias = "a")]
    min: [f32; 2],
    #[serde(alias = "b")]
    max: [f32; 2],
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ConquestTable {
    attack_rate: Option<f32>,
    defend_rate: Option<f32>,
    idle_regen_rate: Option<f32>,
    max_rate: Option<f32>,
    #[serde(default)]
    shrink_with_progress: bool,
    #[serde(default)]
    min_radius: f32,
}

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct ShrinkTable {
    rate: f32,
    #[serde(default)]
    min_radius: f32,
}

#[derive(Default, Deserialize)]
#[serde(deny_unknown_fields)]
struct StyleTable {
    segments: Option<u8>,
    spin: Option<f32>,
    full_spin: Option<f32>,
}

/// The zone of a `zones.add` table, `names` the mode's teams in order.
pub(super) fn zone(lua: &Lua, spec: Table, names: &[String]) -> mlua::Result<ZoneSpec> {
    let Value::Table(copy) = bounded(lua, Value::Table(spec), 0)? else {
        return Err(mlua::Error::runtime("zones.add takes a table"));
    };
    let owner = owner(copy.get("owner")?, names)?;
    copy.raw_set("owner", Value::Nil)?;
    let table: ZoneTable = lua.from_value(Value::Table(copy))?;

    let shape = match (table.circle, table.rect) {
        (Some(circle), None) => ZoneShape::Circle {
            center: Vec2::from(circle.center),
            radius: circle.radius,
        },
        (None, Some(rect)) => ZoneShape::Rect {
            a: Vec2::from(rect.min),
            b: Vec2::from(rect.max),
        },
        _ => return Err(mlua::Error::runtime("a zone takes one of circle or rect")),
    };
    let behavior = match (table.conquest, table.shrink) {
        (Some(c), None) => ZoneBehavior::Conquest {
            attack_rate: c.attack_rate.unwrap_or(ATTACK_RATE),
            defend_rate: c.defend_rate.unwrap_or(DEFEND_RATE),
            idle_regen_rate: c.idle_regen_rate.unwrap_or(IDLE_REGEN_RATE),
            max_rate: c.max_rate,
            shrink_with_progress: c.shrink_with_progress,
            min_radius: c.min_radius,
        },
        (None, Some(s)) => ZoneBehavior::Shrink {
            rate: s.rate,
            min_radius: s.min_radius,
        },
        (None, None) => ZoneBehavior::Trigger,
        _ => {
            return Err(mlua::Error::runtime(
                "a zone takes at most one of conquest or shrink",
            ));
        }
    };
    let style = ZoneStyle::default();
    Ok(ZoneSpec {
        zone: Zone { shape, owner },
        behavior,
        style: ZoneStyle {
            segments: table.style.segments.unwrap_or(style.segments),
            spin: table.style.spin.unwrap_or(style.spin),
            full_spin: table.style.full_spin.unwrap_or(style.full_spin),
        },
        role: ZoneRole {
            lethal_edge: table.lethal_edge,
            destination: table.destination,
            ..ZoneRole::default()
        },
    })
}

/// Nobody, a team by name, or a team by its place in the list (from 0).
fn owner(value: Value, names: &[String]) -> mlua::Result<ZoneOwner> {
    let index = match value {
        Value::Nil => return Ok(ZoneOwner::Neutral),
        Value::String(name) if name == "neutral" => return Ok(ZoneOwner::Neutral),
        Value::String(name) => {
            let found = names.iter().position(|team| name == team.as_str());
            found.and_then(|index| u8::try_from(index).ok())
        }
        Value::Integer(index) => u8::try_from(index).ok(),
        // Range and fraction checked: the cast is exact.
        Value::Number(index) if index.fract() == 0.0 && (0.0..=255.0).contains(&index) => {
            Some(index as u8)
        }
        _ => None,
    };
    index
        .map(|index| ZoneOwner::Team(TeamId(index)))
        .ok_or_else(|| mlua::Error::runtime("zone owner: not a team of this mode"))
}

/// Refuse a zone over [`MAX_ZONES`].
pub(super) fn room_for_zone(zones: &[ZoneSpec]) -> mlua::Result<()> {
    if zones.len() < MAX_ZONES {
        Ok(())
    } else {
        Err(mlua::Error::runtime(format!("more than {MAX_ZONES} zones")))
    }
}
