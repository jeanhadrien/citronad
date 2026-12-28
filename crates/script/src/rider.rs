//! `RiderHandle` as scripts hold it. One userdata per handle while the script
//! keeps it, so handles work as table keys and getters allocate nothing.

use game::api::{RiderHandle, RiderView};
use mlua::{AnyUserData, Lua, MetaMethod, Table, UserData, UserDataMethods, UserDataRef};

use crate::bindings::with_api;

const CACHE: &str = "riders";

pub(crate) struct Rider(pub RiderHandle);

pub(crate) fn register_cache(lua: &Lua) -> mlua::Result<()> {
    let cache = lua.create_table()?;
    let weak = lua.create_table()?;
    weak.set("__mode", "v")?;
    cache.set_metatable(Some(weak))?;
    lua.set_named_registry_value(CACHE, cache)
}

pub(crate) fn handle_value(lua: &Lua, handle: RiderHandle) -> mlua::Result<AnyUserData> {
    let cache: Table = lua.named_registry_value(CACHE)?;
    if let Some(rider) = cache.raw_get::<Option<AnyUserData>>(handle.0)? {
        return Ok(rider);
    }
    let rider = lua.create_userdata(Rider(handle))?;
    cache.raw_set(handle.0, &rider)?;
    Ok(rider)
}

pub(crate) fn handle_values(
    lua: &Lua,
    handles: Vec<RiderHandle>,
) -> mlua::Result<Vec<AnyUserData>> {
    handles
        .into_iter()
        .map(|handle| handle_value(lua, handle))
        .collect()
}

impl Rider {
    /// What the tick's view says of the rider; nothing for one spawned this
    /// tick or gone.
    fn read<R>(&self, lua: &Lua, f: impl FnOnce(&RiderView) -> R) -> mlua::Result<Option<R>> {
        with_api(lua, |api| api.view().rider(self.0).map(f))
    }
}

impl UserData for Rider {
    fn add_methods<M: UserDataMethods<Self>>(methods: &mut M) {
        methods.add_meta_method(MetaMethod::Eq, |_, this, other: UserDataRef<Rider>| {
            Ok(this.0 == other.0)
        });
        methods.add_meta_method(MetaMethod::ToString, |_, this, ()| {
            Ok(format!("RiderHandle({})", this.0.0))
        });
        methods.add_method("id", |_, this, ()| Ok(this.0.0));
        methods.add_method("name", |lua, this, ()| this.read(lua, |r| r.name.clone()));
        methods.add_method("is_human", |lua, this, ()| {
            Ok(this.read(lua, |r| r.is_human)?.unwrap_or(false))
        });
        methods.add_method("alive", |lua, this, ()| {
            Ok(this.read(lua, |r| r.alive)?.unwrap_or(false))
        });
        methods.add_method("pos", |lua, this, ()| {
            let pos = this.read(lua, |r| r.position)?;
            Ok((pos.map(|p| p.x), pos.map(|p| p.y)))
        });
        methods.add_method("heading", |lua, this, ()| {
            let heading = this.read(lua, |r| r.heading)?;
            Ok((heading.map(|h| h.x), heading.map(|h| h.y)))
        });
        methods.add_method("speed", |lua, this, ()| this.read(lua, |r| r.speed));
        methods.add_method("speed_mult", |lua, this, ()| {
            this.read(lua, |r| r.speed_mult)
        });
        methods.add_method("rubber", |lua, this, ()| this.read(lua, |r| r.rubber));
        methods.add_method("rubber_ratio", |lua, this, ()| {
            this.read(lua, |r| r.rubber_ratio)
        });
        methods.add_method("colliding", |lua, this, ()| this.read(lua, |r| r.colliding));
        methods.add_method("braking", |lua, this, ()| this.read(lua, |r| r.braking));
        methods.add_method("may_turn", |lua, this, ()| this.read(lua, |r| r.may_turn));
        methods.add_method("team", |lua, this, ()| {
            Ok(this.read(lua, |r| r.team)?.flatten())
        });
        methods.add_method("score", |lua, this, ()| this.read(lua, |r| r.score));
        methods.add_method("kills", |lua, this, ()| this.read(lua, |r| r.kills));
        methods.add_method("deaths", |lua, this, ()| this.read(lua, |r| r.deaths));
        methods.add_method("set_speed_mult", |lua, this, mult: f32| {
            with_api(lua, |api| api.set_speed_mult(this.0, mult))
        });
        methods.add_method("set_rubber", |lua, this, rubber: f32| {
            with_api(lua, |api| api.set_rubber(this.0, rubber))
        });
        methods.add_method("add_score", |lua, this, delta: i32| {
            with_api(lua, |api| api.add_score(this.0, delta))
        });
        methods.add_method("retire", |lua, this, ()| {
            with_api(lua, |api| api.retire_rider(this.0))
        });
    }
}
