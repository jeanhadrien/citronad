//! The listener and the rider voices.
//!
//! The listener sits on the drawn head of the rider the camera follows, turned
//! with the camera, so the left of the screen is the left ear.
//!
//! A rider's voice is looped samples in the engine pool (engine and grind; the
//! own rider also squeals), started once and then only steered: playback speed
//! (pitch), a low-pass (brightness), a volume and a place. They follow the
//! drawn state every frame; [`voice_params`] is the one mapping from a rider to
//! its sound.

use bevy::ecs::query::QueryData;
use bevy::prelude::*;
use bevy_seedling::prelude::*;
use shared::{
    Arena, Contact, Drive, Grinding, IsColliding, Life, Pose, Profile, SimParams, SpeedMult,
};

use super::bank::{Bank, Sounds, Spatial};
use super::music::Ducks;
use super::play::spatial_node;
use super::{AudioSet, EnginePool, OPEN_HZ, OTHER_VOICES, set_volume};
use client_core::platform::IS_WEB;
use client_core::play::{
    CameraAngle, CameraFocus, FogVisibility, GameView, LocalRider, Rendered, RiderPlayers,
    SpectatorView, room_physics,
};

/// The workbench's own-rider voice from sliders, for tuning the hum with no
/// rider riding (the menu). It plays beside a real own rider's voice.
#[derive(Resource, Reflect, Clone, Debug)]
pub struct VoicePreview {
    pub on: bool,
    pub speed: f32,
    pub grind_left: f32,
    pub grind_right: f32,
    pub wall: bool,
    pub threat: bool,
    pub drain: f32,
}

impl Default for VoicePreview {
    fn default() -> Self {
        Self {
            on: false,
            speed: 1.0,
            grind_left: 0.0,
            grind_right: 0.0,
            wall: false,
            threat: false,
            drain: 0.0,
        }
    }
}

impl VoicePreview {
    fn input(&self) -> VoiceInput {
        VoiceInput {
            speed: self.speed,
            grind: [self.grind_left, self.grind_right],
            wall: self.wall,
            threat: self.threat,
            drain: self.drain,
            own: true,
            color: 0,
        }
    }
}

/// The `Voice::rider` of the preview's loops: no rider has it.
const PREVIEW: Entity = Entity::PLACEHOLDER;

pub(super) fn add_voices(app: &mut App) {
    app.init_resource::<VoicePreview>()
        .add_systems(Startup, spawn_listener)
        .add_systems(
            Update,
            (follow_listener, pick_voices, drive_voices)
                .chain()
                .in_set(AudioSet::Play),
        );
}

fn spawn_listener(mut commands: Commands) {
    commands.spawn(SpatialListener2D);
}

/// The spectated rider, else the own one, else the camera focus. Not the focus
/// first: it leads and lags, which would pull the own sounds off center.
fn follow_listener(
    spectator: Res<SpectatorView>,
    angle: Res<CameraAngle>,
    riders: Query<(&Rendered, Has<LocalRider>), With<shared::Rider>>,
    camera: Res<CameraFocus>,
    mut listener: Single<&mut Transform, With<SpatialListener2D>>,
) {
    let followed = spectator
        .target
        .and_then(|target| riders.get(target).ok())
        .or_else(|| riders.iter().find(|(_, own)| *own))
        .map(|(rendered, _)| rendered)
        .filter(|rendered| rendered.is_finite());
    let at = followed.map_or(camera.0, |r| r.head);
    let goal =
        Transform::from_translation(at.extend(0.0)).with_rotation(Quat::from_rotation_z(angle.0));
    if **listener != goal {
        **listener = goal;
    }
}

/// One looped layer of a rider's voice.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Layer {
    Engine,
    Grind,
    /// The own rider only.
    Squeal,
}

impl Layer {
    fn file(self, bank: &Bank) -> &str {
        match self {
            Layer::Engine => &bank.engine.file,
            Layer::Grind => &bank.grind.file,
            Layer::Squeal => &bank.squeal.file,
        }
    }
}

/// On a voice loop: its rider and layer, and how present it is (0 to 1). It
/// fades in when picked or shown, out when dropped; hidden by the fog, it is
/// silent at once.
#[derive(Component, Debug)]
pub struct Voice {
    pub rider: Entity,
    pub layer: Layer,
    level: f32,
    dropped: bool,
}

/// What a voice is made from: a drawn rider (or a preview of one).
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct VoiceInput {
    /// The speed multiplier (`SpeedMult`).
    pub speed: f32,
    /// How much each side grinds, 0 to 1, (left, right). The game's grind is
    /// flat (in range or not), so a rider gives 0 or 1.
    pub grind: [f32; 2],
    /// A grinding side is on a wall, not a trail.
    pub wall: bool,
    /// It grinds the own rider's trail.
    pub threat: bool,
    /// Rubber lost per second against an obstacle, a fraction of full.
    pub drain: f32,
    /// The own rider: no color offset, the full level, a squeal.
    pub own: bool,
    /// Its `Profile` color: a small pitch offset for the others.
    pub color: u32,
}

/// One loop's playback speed, linear gain and low-pass cutoff.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct LoopParams {
    pub speed: f64,
    pub gain: f32,
    pub cutoff_hz: f32,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct VoiceParams {
    pub engine: LoopParams,
    pub grind: LoopParams,
    pub squeal: LoopParams,
    /// Where the grind sits across the rider: 1 its left, -1 its right, 0
    /// both sides (a tunnel).
    pub grind_side: f32,
}

/// The sound of `input` in a room with `room`'s speeds. Doppler, fades, fog
/// and silence come after, in [`drive_voices`].
pub fn voice_params(input: &VoiceInput, bank: &Bank, room: &SimParams) -> VoiceParams {
    let (engine, grind, squeal) = (&bank.engine, &bank.grind, &bank.squeal);
    let span = room.max_speed_mult - room.min_speed_mult;
    let t = if span > 0.0 {
        ((input.speed - room.min_speed_mult) / span).clamp(0.0, 1.0)
    } else {
        0.0
    };
    let (others_db, color) = if input.own {
        (0.0, 1.0)
    } else {
        let offset = hue_offset(input.color) * engine.color_cents;
        (engine.others_db, 2f32.powf(offset / 1200.0))
    };
    let loop_speed = if engine.loop_hz > 0.0 {
        lerp(engine.pitch_hz, t) / engine.loop_hz
    } else {
        1.0
    };
    let [left, right] = input.grind.map(|g| g.clamp(0.0, 1.0));
    let sides = left + right;
    // Two sides add their power: a tunnel is 3 dB over one side.
    let grind_gain = db(grind.gain_db + others_db) * sides.sqrt();
    let grind_loop = if input.threat {
        LoopParams {
            speed: f64::from(grind.threat_pitch),
            gain: grind_gain * db(grind.threat_gain_db),
            cutoff_hz: grind.threat_cutoff_hz,
        }
    } else {
        LoopParams {
            speed: 1.0,
            gain: grind_gain,
            cutoff_hz: if input.wall {
                grind.wall_cutoff_hz
            } else {
                grind.trail_cutoff_hz
            },
        }
    };
    let pressure = if input.own && squeal.full_drain > 0.0 {
        (input.drain / squeal.full_drain).clamp(0.0, 1.0)
    } else {
        0.0
    };
    VoiceParams {
        engine: LoopParams {
            speed: f64::from(loop_speed * color),
            gain: db(engine.gain_db + others_db),
            cutoff_hz: lerp(engine.cutoff_hz, t),
        },
        grind: grind_loop,
        squeal: LoopParams {
            speed: 1.0,
            gain: db(squeal.gain_db) * pressure,
            cutoff_hz: OPEN_HZ,
        },
        grind_side: if sides > 0.0 {
            (left - right) / sides
        } else {
            0.0
        },
    }
}

fn db(db: f32) -> f32 {
    Volume::Decibels(db).linear()
}

fn lerp([a, b]: [f32; 2], t: f32) -> f32 {
    a + (b - a) * t
}

/// -1 to 1 from the color's hue, so riders of near colors sound near.
fn hue_offset(rgb: u32) -> f32 {
    Hsla::from(Color::srgb_u32(rgb)).hue / 180.0 - 1.0
}

/// Pitch ratio of a moving source for a moving listener (world units, per
/// second): `(c - v_l.n) / (c - v_s.n)`, `n` from the source to the listener,
/// softened by `doppler_amount` and held within `doppler_max_semitones`.
pub fn doppler(
    source: Vec2,
    source_v: Vec2,
    listener: Vec2,
    listener_v: Vec2,
    spatial: &Spatial,
) -> f32 {
    let c = spatial.doppler_speed;
    let Some(n) = (listener - source).try_normalize() else {
        return 1.0;
    };
    if c <= 0.0 {
        return 1.0;
    }
    let ratio = (c - listener_v.dot(n)) / (c - source_v.dot(n));
    let limit = 2f32.powf(spatial.doppler_max_semitones / 12.0);
    ratio.powf(spatial.doppler_amount).clamp(1.0 / limit, limit)
}

/// A rider that could be heard.
#[derive(Clone, Copy, Debug)]
struct Candidate {
    rider: Entity,
    distance: f32,
    threat: bool,
    seen: bool,
    kept: bool,
}

/// The `k` riders to hear: those grinding the own trail first, then the ones
/// the fog shows (a hidden one is kept silent, ready for when it shows), then
/// the nearest. A rider already heard counts `hysteresis` closer, so two at
/// about the same distance do not swap back and forth.
fn pick(mut candidates: Vec<Candidate>, k: usize, hysteresis: f32) -> Vec<Entity> {
    let rank = |c: &Candidate| c.distance * if c.kept { 1.0 - hysteresis } else { 1.0 };
    candidates.sort_by(|a, b| {
        (!a.threat, !a.seen)
            .cmp(&(!b.threat, !b.seen))
            .then(rank(a).total_cmp(&rank(b)))
            .then(a.rider.cmp(&b.rider))
    });
    candidates.into_iter().take(k).map(|c| c.rider).collect()
}

/// Who has a voice: the own rider always, the others by [`pick`], re-ranked
/// `pick_hz` times a second. A voice whose rider is gone goes the same frame,
/// and so does one whose loop the bank renamed or the disk replaced (a
/// playing sample keeps its old buffer): it comes back with the new one.
fn pick_voices(
    time: Res<Time>,
    bank: Res<Bank>,
    sounds: Res<Sounds>,
    mut reloaded: MessageReader<AssetEvent<AudioSample>>,
    fog: Option<Res<FogVisibility>>,
    preview: Res<VoicePreview>,
    listener: Single<&Transform, (With<SpatialListener2D>, Without<Voice>)>,
    riders: Query<(Entity, &Rendered, &Life, &Grinding, Has<LocalRider>), With<shared::Rider>>,
    mut voices: Query<(Entity, &mut Voice, &SamplePlayer)>,
    mut next: Local<f64>,
    mut commands: Commands,
) {
    let reloaded: Vec<_> = reloaded
        .read()
        .filter_map(|ev| match ev {
            AssetEvent::Modified { id } => Some(*id),
            _ => None,
        })
        .collect();
    for (entity, voice, player) in &voices {
        let gone = if voice.rider == PREVIEW {
            !preview.on
        } else {
            !riders.contains(voice.rider)
        };
        let sample = player.sample.id();
        let stale = reloaded.contains(&sample)
            || sounds
                .0
                .get(voice.layer.file(&bank))
                .is_none_or(|s| s.id() != sample);
        if gone || stale {
            commands.entity(entity).despawn();
        }
    }
    let own = riders
        .iter()
        .find_map(|(rider, .., own)| own.then_some(rider));
    let mut heard: Vec<(Entity, bool)> = own.map(|own| (own, true)).into_iter().collect();
    if preview.on {
        heard.push((PREVIEW, true));
    }
    let now = time.elapsed_secs_f64();
    if now >= *next {
        let spatial = &bank.spatial;
        *next = now
            + if spatial.pick_hz > 0.0 {
                1.0 / f64::from(spatial.pick_hz)
            } else {
                0.0
            };
        let at = listener.translation.truncate();
        let candidates = riders
            .iter()
            .filter(|(_, rendered, life, _, own)| !own && life.alive && rendered.is_finite())
            .map(|(rider, rendered, _, grinding, _)| Candidate {
                rider,
                distance: rendered.head.distance(at),
                threat: own.is_some_and(|own| grinding.touches(Contact::Trail(own))),
                seen: fog.as_ref().is_none_or(|fog| fog.sees(rider)),
                kept: voices
                    .iter()
                    .any(|(_, v, _)| v.rider == rider && !v.dropped),
            })
            .collect();
        let k = if IS_WEB {
            spatial.voices_web
        } else {
            spatial.voices
        };
        let picked = pick(candidates, k.min(OTHER_VOICES), spatial.hysteresis);
        for (_, mut voice, _) in &mut voices {
            let dropped = Some(voice.rider) != own
                && voice.rider != PREVIEW
                && !picked.contains(&voice.rider);
            if voice.dropped != dropped {
                voice.dropped = dropped;
            }
        }
        heard.extend(picked.into_iter().map(|rider| (rider, false)));
    }
    for (rider, own) in heard {
        let layers: &[Layer] = if own {
            &[Layer::Engine, Layer::Grind, Layer::Squeal]
        } else {
            &[Layer::Engine, Layer::Grind]
        };
        for &layer in layers {
            if !voices
                .iter()
                .any(|(_, v, _)| v.rider == rider && v.layer == layer)
            {
                spawn_voice(&mut commands, &bank, &sounds, rider, layer, own);
            }
        }
    }
}

/// A silent loop of `layer` for `rider`; [`drive_voices`] brings it in.
fn spawn_voice(
    commands: &mut Commands,
    bank: &Bank,
    sounds: &Sounds,
    rider: Entity,
    layer: Layer,
    own: bool,
) {
    let Some(sample) = sounds.0.get(layer.file(bank)) else {
        return;
    };
    // shortcut: a silent layer (no grind, no squeal) keeps playing at gain 0;
    // pause it while silent if the browser build runs short of audio time.
    let mut voice = commands.spawn((
        Voice {
            rider,
            layer,
            level: 0.0,
            dropped: false,
        },
        EnginePool,
        SamplePlayer::new(sample.clone()).looping(),
        sample_effects![
            VolumeNode {
                volume: Volume::SILENT,
                ..default()
            },
            spatial_node(&bank.spatial),
            FastLowpassNode::<2>::default(),
        ],
    ));
    // The own engine and squeal stay centered; the rest is placed every frame.
    if !own || layer == Layer::Grind {
        voice.insert(Transform::default());
    }
}

/// What a voice hears of its rider.
#[derive(QueryData)]
struct Heard {
    entity: Entity,
    rendered: &'static Rendered,
    pose: &'static Pose,
    life: &'static Life,
    speed: &'static SpeedMult,
    grinding: &'static Grinding,
    colliding: &'static IsColliding,
    /// Only the own rider's is real; a remote rider's is the default.
    drive: &'static Drive,
    own: Has<LocalRider>,
}

/// The own rider's rubber drain, followed smoothly: frames and ticks do not
/// line up, so the loss of one frame alone jumps between nothing and double.
#[derive(Default)]
struct Drain {
    last: Option<(Entity, f32)>,
    rate: f32,
}

/// Every voice follows its rider as drawn this frame. Silent while the rider
/// is dead, the game is not on screen or a local game is paused. The other
/// riders duck under the own death and rubber tension (not the engines bus,
/// which would duck the own engine too).
fn drive_voices(
    time: Res<Time>,
    bank: Res<Bank>,
    ducks: Res<Ducks>,
    preview: Res<VoicePreview>,
    view: GameView,
    spectator: Res<SpectatorView>,
    fog: Option<Res<FogVisibility>>,
    arena: Query<&SimParams, With<Arena>>,
    riders: Query<Heard, With<shared::Rider>>,
    players: RiderPlayers,
    listener: Single<&Transform, (With<SpatialListener2D>, Without<Voice>)>,
    mut voices: Query<(
        Entity,
        &mut Voice,
        &mut PlaybackSettings,
        &SampleEffects,
        Option<&mut Transform>,
    )>,
    mut volumes: Query<&mut VolumeNode, With<EffectOf>>,
    mut filters: Query<&mut FastLowpassNode, With<EffectOf>>,
    mut drain: Local<Drain>,
    mut commands: Commands,
) {
    let dt = time.delta_secs();
    let room = room_physics(&arena);
    let spatial = &bank.spatial;
    let playing = view.live() && !view.paused();
    let own = riders.iter().find(|r| r.own);

    let mut lost = 0.0;
    if let Some(r) = &own {
        if let Some((rider, before)) = drain.last
            && rider == r.entity
            && r.colliding.0
        {
            lost = (before - r.drive.rubber).max(0.0);
        }
        drain.last = Some((r.entity, r.drive.rubber));
    } else {
        drain.last = None;
    }
    if dt > 0.0 && room.base_rubber > 0.0 {
        let raw = lost / dt / room.base_rubber;
        drain.rate += (raw - drain.rate) * follow(dt, bank.squeal.smooth_ms);
    }

    let velocity = |r: &HeardItem| {
        if r.life.alive {
            r.rendered.heading(r.pose.heading) * r.speed.0 * room.base_speed
        } else {
            Vec2::ZERO
        }
    };
    let listening = spectator.target.or(own.as_ref().map(|r| r.entity));
    let ear = listener.translation.truncate();
    let ear_v = listening
        .and_then(|rider| riders.get(rider).ok())
        .map_or(Vec2::ZERO, |r| velocity(&r));
    let own = own.map(|r| r.entity);
    let others = db(ducks.others_db(&bank.mix.duck));

    for (entity, mut voice, mut playback, effects, transform) in &mut voices {
        let r = riders.get(voice.rider).ok();
        if r.is_none() && voice.rider != PREVIEW {
            continue;
        }
        let seen = r
            .as_ref()
            .is_none_or(|r| r.own || fog.as_ref().is_none_or(|fog| fog.sees(r.entity)));
        // Hidden is silent at once: a fade out would let the ear follow the
        // rider the picture lost. The volume node's own smoothing declicks it.
        voice.level = match (seen, voice.dropped) {
            (false, _) => 0.0,
            (true, true) => ramp(voice.level, 0.0, dt, spatial.fade_ms),
            (true, false) => ramp(voice.level, 1.0, dt, spatial.fog_fade_ms),
        };
        if voice.dropped && voice.level <= 0.0 {
            commands.entity(entity).despawn();
            continue;
        }

        let side = |contact: Option<Contact<Entity>>| if contact.is_some() { 1.0 } else { 0.0 };
        let input = r.as_ref().map_or_else(
            || preview.input(),
            |r| {
                let grinding = r.grinding;
                VoiceInput {
                    speed: r.speed.0,
                    grind: [side(grinding.left), side(grinding.right)],
                    wall: grinding.touches(Contact::Wall),
                    threat: !r.own && own.is_some_and(|own| grinding.touches(Contact::Trail(own))),
                    drain: drain.rate,
                    own: r.own,
                    color: players
                        .profile(r.entity)
                        .map_or_else(|| Profile::default().color.0, |p| p.color.0),
                }
            },
        );
        let params = voice_params(&input, &bank, &room);
        // The preview sits on the listener, facing up the screen.
        let (head, heading) = r.as_ref().map_or((ear, Vec2::Y), |r| {
            (r.rendered.head, r.rendered.heading(r.pose.heading))
        });
        let (mut target, at) = match voice.layer {
            Layer::Engine => (params.engine, head),
            Layer::Grind => (
                params.grind,
                head + heading.perp() * bank.grind.side * params.grind_side,
            ),
            Layer::Squeal => (params.squeal, head),
        };
        if voice.layer == Layer::Engine
            && let Some(r) = &r
            && !r.own
            && listening != Some(r.entity)
        {
            target.speed *= f64::from(doppler(head, velocity(r), ear, ear_v, spatial));
        }

        let heard = seen
            && r.as_ref()
                .is_none_or(|r| playing && r.life.alive && r.rendered.is_finite());
        if !input.own {
            target.gain *= others;
        }
        let speed = glide(playback.speed, target.speed, dt, bank.engine.glide_ms);
        if playback.speed != speed {
            playback.speed = speed;
        }
        // Not `get_effect_mut`: in bevy_seedling 0.9.0 it counts unmatched
        // effects too, so a sample with several effects always errors.
        if let Some(mut node) = volumes.iter_effects_mut(effects).matched().next() {
            set_volume(
                &mut node,
                if heard {
                    target.gain * voice.level
                } else {
                    0.0
                },
            );
        }
        if let Some(mut node) = filters.iter_effects_mut(effects).matched().next()
            && node.cutoff_hz != target.cutoff_hz
        {
            node.cutoff_hz = target.cutoff_hz;
        }
        if let Some(mut transform) = transform
            && heard
            && transform.translation.truncate() != at
        {
            transform.translation = at.extend(0.0);
        }
    }
}

/// `level` moved toward `goal`, all the way in `ms`.
pub(super) fn ramp(level: f32, goal: f32, dt: f32, ms: u32) -> f32 {
    let step = if ms == 0 {
        1.0
    } else {
        dt * 1000.0 / ms as f32
    };
    if goal > level {
        (level + step).min(goal)
    } else {
        (level - step).max(goal)
    }
}

/// The share of the way a value with time constant `ms` follows in `dt`.
fn follow(dt: f32, ms: u32) -> f32 {
    if ms == 0 {
        1.0
    } else {
        1.0 - (-dt * 1000.0 / ms as f32).exp()
    }
}

/// A playback speed glided toward `target` in pitch (ratios), so neither a
/// frame's step nor a turn's jump zips.
fn glide(speed: f64, target: f64, dt: f32, ms: u32) -> f64 {
    if speed <= 0.0 || target <= 0.0 {
        return target;
    }
    let next = speed * (target / speed).powf(f64::from(follow(dt, ms)));
    // Close enough: stop writing (each change is an event to the audio thread).
    if (next / target - 1.0).abs() < 1e-4 {
        target
    } else {
        next
    }
}

#[cfg(test)]
mod tests {
    use std::time::Duration;

    use super::*;
    use bevy::ecs::system::RunSystemOnce;
    use client_core::play::{PlayMode, SessionSnapshot};

    const FRAME: Duration = Duration::from_millis(16);

    #[test]
    fn with_the_view_rolled_the_right_of_the_screen_is_the_right_ear() {
        let mut world = World::new();
        world.init_resource::<SpectatorView>();
        world.init_resource::<CameraFocus>();
        world.insert_resource(CameraAngle(std::f32::consts::FRAC_PI_2));
        let head = Vec2::new(100.0, -50.0);
        world.spawn((
            shared::Rider,
            LocalRider,
            Rendered {
                head,
                trail: vec![head],
            },
        ));
        let listener = world.spawn(SpatialListener2D).id();
        world.run_system_once(follow_listener).unwrap();

        let ear = *world.get::<Transform>(listener).unwrap();
        assert_eq!(ear.translation.truncate(), head);
        // The camera's rotation takes the screen's axes into the world.
        let camera = Quat::from_rotation_z(world.resource::<CameraAngle>().0);
        let screen = |x: f32, y: f32| head.extend(0.0) + camera * Vec3::new(x, y, 0.0);
        // seedling's 2D offset: the world offset in the listener's frame (`spatial.rs`).
        let offset = |source: Vec3| ear.rotation.inverse() * (source - ear.translation);
        assert!(offset(screen(300.0, 0.0)).x > 0.0);
        assert!(offset(screen(-300.0, 0.0)).x < 0.0);
        assert!(
            offset(screen(0.0, 300.0)).x.abs() < 1e-3,
            "up the screen is centered"
        );
    }

    fn shipped() -> Bank {
        toml::from_str(crate::bank::SHIPPED_BANK_TOML).unwrap()
    }

    fn params(input: VoiceInput) -> VoiceParams {
        voice_params(&input, &shipped(), &SimParams::DEFAULT)
    }

    #[test]
    fn faster_is_higher_and_brighter_and_more_grind_is_louder() {
        let room = SimParams::DEFAULT;
        let at = |speed| {
            params(VoiceInput {
                speed,
                own: true,
                ..default()
            })
        };
        let (slow, base, fast) = (at(room.min_speed_mult), at(1.0), at(room.max_speed_mult));
        assert!(slow.engine.speed < base.engine.speed && base.engine.speed < fast.engine.speed);
        assert!(slow.engine.cutoff_hz < fast.engine.cutoff_hz);

        let grind = |grind, threat| {
            params(VoiceInput {
                grind,
                threat,
                ..default()
            })
            .grind
        };
        assert_eq!(grind([0.0, 0.0], false).gain, 0.0);
        assert!(grind([1.0, 0.0], false).gain > grind([0.5, 0.0], false).gain);
        assert!(grind([1.0, 1.0], false).gain > grind([1.0, 0.0], false).gain);
        let bank = shipped();
        let threat = grind([1.0, 0.0], true);
        assert!(threat.gain > grind([1.0, 0.0], false).gain);
        assert_eq!(threat.speed, f64::from(bank.grind.threat_pitch));

        let side = |grind| params(VoiceInput { grind, ..default() }).grind_side;
        assert_eq!(side([1.0, 0.0]), 1.0, "left");
        assert_eq!(side([0.0, 1.0]), -1.0, "right");
        assert_eq!(side([1.0, 1.0]), 0.0, "a tunnel: both ears");

        let squeal = |drain, own| {
            params(VoiceInput {
                drain,
                own,
                ..default()
            })
            .squeal
            .gain
        };
        let full = bank.squeal.full_drain;
        assert_eq!(squeal(0.0, true), 0.0);
        assert!(squeal(full / 2.0, true) < squeal(full, true));
        assert_eq!(squeal(full * 2.0, true), db(bank.squeal.gain_db));
        assert_eq!(squeal(full, false), 0.0, "only the own rider squeals");

        let own = at(1.0).engine.gain;
        let other = params(VoiceInput {
            speed: 1.0,
            ..default()
        })
        .engine
        .gain;
        assert!((other - own * db(bank.engine.others_db)).abs() < 1e-6);
    }

    #[test]
    fn doppler_rises_on_approach_falls_away_and_stays_within_its_limit() {
        let spatial = shipped().spatial;
        let toward = Vec2::X * 500.0;
        let at_rest = doppler(
            Vec2::ZERO,
            Vec2::ZERO,
            Vec2::X * 300.0,
            Vec2::ZERO,
            &spatial,
        );
        assert_eq!(at_rest, 1.0);
        assert!(doppler(Vec2::ZERO, toward, Vec2::X * 300.0, Vec2::ZERO, &spatial) > 1.0);
        assert!(doppler(Vec2::ZERO, -toward, Vec2::X * 300.0, Vec2::ZERO, &spatial) < 1.0);
        let limit = 2f32.powf(spatial.doppler_max_semitones / 12.0);
        let wild = doppler(
            Vec2::ZERO,
            Vec2::X * spatial.doppler_speed * 0.99,
            Vec2::X * 300.0,
            Vec2::ZERO,
            &spatial,
        );
        assert!((wild - limit).abs() < 1e-5, "{wild}");
    }

    fn candidate(rider: u32, distance: f32) -> Candidate {
        Candidate {
            rider: Entity::from_raw_u32(rider).unwrap(),
            distance,
            threat: false,
            seen: true,
            kept: false,
        }
    }

    #[test]
    fn a_heard_rider_keeps_its_voice_until_another_is_closer_by_the_margin() {
        let h = 0.15;
        let kept = Candidate {
            kept: true,
            ..candidate(1, 100.0)
        };
        let near = |d| candidate(2, d);
        let first = |picked: Vec<Entity>| picked[0].index_u32();
        assert_eq!(
            first(pick(vec![kept, near(100.0 * (1.0 - h / 2.0))], 1, h)),
            1
        );
        assert_eq!(
            first(pick(vec![kept, near(100.0 * (1.0 - h * 2.0))], 1, h)),
            2
        );
    }

    #[test]
    fn a_rider_on_your_trail_comes_first_then_the_ones_the_fog_shows() {
        let threat = Candidate {
            threat: true,
            ..candidate(1, 1000.0)
        };
        let hidden = Candidate {
            seen: false,
            ..candidate(2, 10.0)
        };
        let shown = candidate(3, 500.0);
        let picked: Vec<u32> = pick(vec![hidden, shown, threat], 3, 0.15)
            .iter()
            .map(|e| e.index_u32())
            .collect();
        assert_eq!(picked, [1, 3, 2]);
    }

    /// A playing local game with the shipped bank and its voice files.
    fn voice_app() -> App {
        let mut app = App::new();
        let bank = shipped();
        let sounds = [&bank.engine.file, &bank.grind.file, &bank.squeal.file]
            .map(|f| (f.clone(), Handle::<AudioSample>::default()));
        app.insert_resource(Sounds(sounds.into_iter().collect()))
            .insert_resource(bank)
            .init_resource::<Time>()
            .init_resource::<Ducks>()
            .init_resource::<VoicePreview>()
            .init_resource::<SessionSnapshot>()
            .insert_resource(State::new(PlayMode::Local))
            .init_resource::<SpectatorView>()
            .add_message::<AssetEvent<AudioSample>>()
            .add_systems(Update, (pick_voices, drive_voices).chain());
        app.world_mut()
            .spawn((SpatialListener2D, Transform::default()));
        app
    }

    fn rider(app: &mut App, head: Vec2, alive: bool) -> Entity {
        let rendered = Rendered {
            head,
            trail: vec![head - Vec2::Y * 100.0, head],
        };
        let rider = (
            shared::Rider,
            rendered,
            Life {
                alive,
                generation: None,
            },
            SpeedMult(1.0),
        );
        app.world_mut().spawn(rider).id()
    }

    fn frames(app: &mut App, n: usize) {
        for _ in 0..n {
            app.world_mut().resource_mut::<Time>().advance_by(FRAME);
            app.update();
        }
    }

    /// Each voice's rider and layer.
    fn voices(app: &mut App) -> Vec<(Entity, Layer)> {
        let world = app.world_mut();
        let mut voices = world.query::<&Voice>();
        voices.iter(world).map(|v| (v.rider, v.layer)).collect()
    }

    /// The linear gain of `rider`'s engine.
    fn engine_gain(app: &mut App, rider: Entity) -> f32 {
        let world = app.world_mut();
        let mut voices = world.query::<(&Voice, &SampleEffects)>();
        let (_, effects) = voices
            .iter(world)
            .find(|(v, _)| v.rider == rider && v.layer == Layer::Engine)
            .expect("an engine voice");
        effects
            .iter()
            .find_map(|e| world.get::<VolumeNode>(e))
            .unwrap()
            .volume
            .linear()
    }

    #[test]
    fn the_own_rider_and_the_nearest_others_have_a_voice() {
        let mut app = voice_app();
        app.world_mut().resource_mut::<Bank>().spatial.voices = 2;
        let own = rider(&mut app, Vec2::ZERO, true);
        app.world_mut().entity_mut(own).insert(LocalRider);
        let d = |x: f32| Vec2::X * x;
        let near = rider(&mut app, d(100.0), true);
        let next = rider(&mut app, d(-200.0), true);
        rider(&mut app, d(300.0), true);
        rider(&mut app, d(900.0), true);
        rider(&mut app, d(50.0), false);
        frames(&mut app, 1);

        let mut heard: Vec<Entity> = voices(&mut app).into_iter().map(|(r, _)| r).collect();
        heard.sort();
        heard.dedup();
        let mut expected = vec![own, near, next];
        expected.sort();
        assert_eq!(heard, expected);
        let squeals = voices(&mut app)
            .into_iter()
            .filter(|(_, layer)| *layer == Layer::Squeal)
            .map(|(r, _)| r)
            .collect::<Vec<_>>();
        assert_eq!(squeals, [own], "only the own rider squeals");
    }

    #[test]
    fn a_rider_the_fog_hides_is_silent_at_once_and_fades_back_in() {
        let mut app = voice_app();
        let own = rider(&mut app, Vec2::ZERO, true);
        app.world_mut().entity_mut(own).insert(LocalRider);
        let other = rider(&mut app, Vec2::X * 200.0, true);
        let fade = app.world().resource::<Bank>().spatial.fog_fade_ms;
        let fade_frames = (Duration::from_millis(u64::from(fade)).as_secs_f32()
            / FRAME.as_secs_f32())
        .ceil() as usize
            + 1;
        app.insert_resource(FogVisibility::seeing([other]));
        frames(&mut app, fade_frames);
        assert!(engine_gain(&mut app, other) > 0.0);

        app.insert_resource(FogVisibility::seeing([]));
        frames(&mut app, 1);
        assert_eq!(engine_gain(&mut app, other), 0.0);
        assert!(
            engine_gain(&mut app, own) > 0.0,
            "the own rider is always heard"
        );

        app.insert_resource(FogVisibility::seeing([other]));
        frames(&mut app, fade_frames);
        assert!(engine_gain(&mut app, other) > 0.0);
    }

    #[test]
    fn voices_go_with_their_riders() {
        let mut app = voice_app();
        let own = rider(&mut app, Vec2::ZERO, true);
        app.world_mut().entity_mut(own).insert(LocalRider);
        let other = rider(&mut app, Vec2::X * 200.0, true);
        frames(&mut app, 1);
        assert_eq!(voices(&mut app).len(), 5);

        // What `local::stop` and a disconnect do to the riders.
        app.world_mut().despawn(own);
        app.world_mut().despawn(other);
        frames(&mut app, 1);
        assert!(voices(&mut app).is_empty());
        let world = app.world_mut();
        let effects = world.query::<&EffectOf>().iter(world).count();
        assert_eq!(effects, 0, "their effect nodes go with them");
    }

    #[test]
    fn the_preview_hums_with_no_rider_and_stops_when_off() {
        let mut app = voice_app();
        frames(&mut app, 1);
        assert!(voices(&mut app).is_empty());

        app.world_mut().resource_mut::<VoicePreview>().on = true;
        frames(&mut app, 1);
        assert_eq!(voices(&mut app).len(), 3, "an own rider's three layers");
        assert!(engine_gain(&mut app, PREVIEW) > 0.0);

        app.world_mut().resource_mut::<VoicePreview>().on = false;
        frames(&mut app, 1);
        assert!(voices(&mut app).is_empty());
    }
}
