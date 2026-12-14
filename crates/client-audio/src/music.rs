//! The music director. Four stems start together on the audio clock and loop
//! forever; a music state is a mix of them (`[music.state.*]` in the bank)
//! picked from the match as the client sees it ([`music_state`]). A change
//! lands on the next beat or bar of the stems' grid, or at once (GO, your
//! death), then fades. The music filter (menu, glass, rubber tension) and the
//! ducks follow too.
//!
//! The fades are evaluated here every frame on the audio clock and written to
//! the stems' volumes, not scheduled with seedling's `fade_at`: a scheduled
//! fade cannot be taken back (the pool's nodes copy the timeline), so a death
//! after a change waiting for its bar would be undone at the bar.

use bevy::prelude::*;
use bevy_seedling::node::DiffTimestamp;
use bevy_seedling::pool::Sampler;
use bevy_seedling::prelude::*;
use shared::{Arena, Drive, Life, MatchPhase, MatchStatus, Player, SimParams};
use tracing::info;

use super::bank::{Bank, Change, Duck, Layers, Music, Sounds, States};
use super::cue::Sfx;
use super::play::Playing;
use super::stream::{BedVolume, stream_bed};
use super::voice::ramp;
use super::{AudioSet, Bus, MusicFilter, OPEN_HZ, set_volume};
use client_core::play::{
    GameView, LocalRider, MenuState, PlayThresholds, SpectatorView, TutorialView, room_physics,
    rubber_fraction,
};

/// How far ahead of now the stems are started, so all four get a voice first.
const STEM_LEAD_SECS: f64 = 0.2;

pub(super) fn add_music(app: &mut App) {
    app.init_resource::<MusicClock>()
        .init_resource::<MusicDirector>()
        .init_resource::<Ducks>()
        .add_systems(
            Update,
            (
                duck_levels.in_set(AudioSet::Cues),
                (start_stems, direct_music, stream_bed)
                    .chain()
                    .in_set(AudioSet::Play),
            ),
        );
}

/// What the music plays, one per `[music.state.*]` table.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum MusicState {
    #[default]
    Menu,
    Tutorial,
    Spectator,
    Duel,
    Heat,
    Round,
    Countdown,
    Intermission,
    Over,
    Waiting,
}

impl MusicState {
    pub const ALL: [Self; 10] = [
        Self::Menu,
        Self::Tutorial,
        Self::Spectator,
        Self::Duel,
        Self::Heat,
        Self::Round,
        Self::Countdown,
        Self::Intermission,
        Self::Over,
        Self::Waiting,
    ];

    pub fn layers(self, states: &States) -> &Layers {
        match self {
            Self::Menu => &states.menu,
            Self::Tutorial => &states.tutorial,
            Self::Spectator => &states.spectator,
            Self::Duel => &states.duel,
            Self::Heat => &states.heat,
            Self::Round => &states.round,
            Self::Countdown => &states.countdown,
            Self::Intermission => &states.intermission,
            Self::Over => &states.over,
            Self::Waiting => &states.waiting,
        }
    }
}

/// What the music state is picked from, all of it client-side observables
/// that a local game and an online one both have.
#[derive(Clone, Copy, Debug, Default)]
pub struct MusicInputs {
    /// A game is on screen (`GameView::live`).
    pub live: bool,
    pub tutorial: bool,
    pub phase: Option<MatchPhase>,
    pub secs_left: Option<u16>,
    /// The last round of a match of several.
    pub final_round: bool,
    /// The own rider is out and watching (`Spectator::active`).
    pub spectating: bool,
    /// The round came down to two riders (latched by the match cues).
    pub duel: bool,
}

/// The state table: the first row that holds.
pub fn music_state(i: &MusicInputs, music: &Music) -> MusicState {
    use MatchPhase::*;
    let within = |secs: f32| secs > 0.0 && i.secs_left.is_some_and(|left| f32::from(left) <= secs);
    match i.phase {
        _ if !i.live => MusicState::Menu,
        _ if i.tutorial => MusicState::Tutorial,
        // Between rounds every rider is out: the break is not spectating.
        None | Some(Free | Playing) if i.spectating => MusicState::Spectator,
        Some(Playing) if i.duel => MusicState::Duel,
        Some(Playing) if i.final_round || within(music.heat_secs) => MusicState::Heat,
        Some(Playing) => MusicState::Round,
        Some(Countdown) => MusicState::Countdown,
        Some(MatchOver) if within(music.riser_secs.ceil()) => MusicState::Countdown,
        Some(Break | WindDown) => MusicState::Intermission,
        Some(MatchOver) => MusicState::Over,
        None | Some(Free) => MusicState::Waiting,
    }
}

/// The beat grid of the playing stems, in audio-clock seconds.
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct MusicClock {
    /// When the stems started; `None` until they do.
    pub start: Option<f64>,
    pub beat: f64,
    pub bar: f64,
}

impl MusicClock {
    pub fn new(start: f64, music: &Music) -> Self {
        let beat = if music.bpm > 0.0 {
            60.0 / f64::from(music.bpm)
        } else {
            0.0
        };
        Self {
            start: Some(start),
            beat,
            bar: beat * f64::from(music.beats_per_bar.max(1)),
        }
    }

    /// When a change made at `now` lands: at once, or on the next beat or bar
    /// line (`now` itself on a line). At once without a grid.
    pub fn next(&self, now: f64, change: Change) -> f64 {
        let unit = match change {
            Change::Now => 0.0,
            Change::Beat => self.beat,
            Change::Bar => self.bar,
        };
        match self.start {
            Some(start) if unit > 0.0 => start + ((now - start) / unit).ceil() * unit,
            _ => now,
        }
    }
}

/// What the music sounds like: the gain of each stem (bed, pulse, drums,
/// peak) and the music filter's cutoff.
#[derive(Clone, Copy, Debug, PartialEq)]
struct Level {
    gains: [f32; 4],
    cutoff_hz: f32,
}

impl Level {
    const SILENT: Self = Self {
        gains: [0.0; 4],
        cutoff_hz: OPEN_HZ,
    };

    fn of(layers: &Layers) -> Self {
        let trim = Volume::Decibels(layers.gain_db).linear();
        let stems = [layers.bed, layers.pulse, layers.drums, layers.peak];
        Self {
            gains: stems.map(|gain| gain.max(0.0) * trim),
            // 0 (a state without the key) is open, not a closed filter.
            cutoff_hz: if layers.cutoff_hz > 0.0 {
                layers.cutoff_hz.min(OPEN_HZ)
            } else {
                OPEN_HZ
            },
        }
    }

    /// The cutoff moves in pitch, so a sweep sounds even.
    fn lerp(self, to: Self, t: f32) -> Self {
        Self {
            gains: std::array::from_fn(|i| self.gains[i] + (to.gains[i] - self.gains[i]) * t),
            cutoff_hz: self.cutoff_hz * (to.cutoff_hz / self.cutoff_hz).powf(t),
        }
    }
}

/// From one level to another, starting `at` (audio clock) for `secs`.
#[derive(Clone, Copy, Debug)]
struct Fade {
    from: Level,
    to: Level,
    at: f64,
    secs: f64,
}

impl Fade {
    fn level(&self, now: f64) -> Level {
        if now < self.at {
            self.from
        } else if now >= self.at + self.secs {
            self.to
        } else {
            self.from
                .lerp(self.to, ((now - self.at) / self.secs) as f32)
        }
    }
}

/// The music state and the fade into it.
#[derive(Resource, Default, Debug)]
pub struct MusicDirector {
    /// The state playing, or waiting for its beat.
    pub state: MusicState,
    /// The workbench's choice over the table.
    pub forced: Option<MusicState>,
    /// The round came down to two riders; set by the match cues.
    pub duel: bool,
    fade: Option<Fade>,
    phase: Option<MatchPhase>,
    /// The sampled stems (re)started silent since the last step.
    stems_started: bool,
}

impl MusicDirector {
    /// The level at `now` with `wanted` playing or on its way. A new state
    /// fades from what is heard now (a change still waiting for its line is
    /// dropped) and lands on its line of the grid; a round start (GO) and a
    /// retuned bank land at once. Sampled stems that just started fade in from
    /// silence; the bed, which plays on its own, keeps its level.
    fn step(
        &mut self,
        wanted: MusicState,
        phase: Option<MatchPhase>,
        retuned: bool,
        states: &States,
        clock: &MusicClock,
        now: f64,
    ) -> Level {
        let go = phase == Some(MatchPhase::Playing) && self.phase != phase;
        self.phase = phase;
        let fade = match self.fade {
            Some(fade) if wanted == self.state && !retuned && !self.stems_started => fade,
            _ => {
                let layers = wanted.layers(states);
                let change = if go || retuned {
                    Change::Now
                } else {
                    layers.change
                };
                self.state = wanted;
                let mut from = self.fade.map_or(Level::SILENT, |fade| fade.level(now));
                if self.stems_started {
                    from.gains[BED + 1..].fill(0.0);
                }
                Fade {
                    from,
                    to: Level::of(layers),
                    at: clock.next(now, change),
                    secs: f64::from(layers.fade_ms) / 1000.0,
                }
            }
        };
        self.fade = Some(fade);
        self.stems_started = false;
        fade.level(now)
    }
}

/// A music stem: its index in [`Level::gains`].
#[derive(Component, Debug)]
struct Stem(usize);

/// The bed's index in [`Level::gains`]. It is streamed (`stream.rs`), not a
/// sampled stem: it starts on its own once its first chunk is in.
const BED: usize = 0;

/// Once every sampled stem the bank names is loaded, start them all at one
/// instant (one loaded late would play out of step), silent; the director
/// fades in. Other stems named, a stem file replaced on disk (a playing sample
/// keeps its old buffer) or another beat grid: the set stops and starts again.
fn start_stems(
    time: Res<Time<Audio>>,
    bank: Res<Bank>,
    sounds: Res<Sounds>,
    samples: Res<Assets<AudioSample>>,
    mut reloaded: MessageReader<AssetEvent<AudioSample>>,
    stems: Query<(Entity, &Stem, &SamplePlayer)>,
    mut clock: ResMut<MusicClock>,
    mut director: ResMut<MusicDirector>,
    mut commands: Commands,
) {
    let named = &bank.music.stems;
    let none = String::new();
    let files = [&none, &named.pulse, &named.drums, &named.peak];
    if !stems.is_empty() {
        let mut playing = [None; 4];
        for (_, stem, player) in &stems {
            playing[stem.0] = Some(player.sample.id());
        }
        let wanted = files.map(|f| sounds.0.get(f).map(Handle::id));
        let replaced = reloaded.read().any(|ev| match ev {
            AssetEvent::Modified { id } => playing.contains(&Some(*id)),
            _ => false,
        });
        let regrid = clock
            .start
            .is_some_and(|start| *clock != MusicClock::new(start, &bank.music));
        if playing != wanted || replaced || regrid {
            for (stem, ..) in &stems {
                commands.entity(stem).despawn();
            }
            info!("Music stems or bpm changed: the set restarts");
        }
        return;
    }
    reloaded.clear();
    let mut loaded = Vec::new();
    for (i, file) in files.into_iter().enumerate() {
        if file.is_empty() {
            continue;
        }
        let Some(sample) = sounds.0.get(file).filter(|s| samples.contains(*s)) else {
            return;
        };
        loaded.push((i, sample.clone()));
    }
    if loaded.is_empty() {
        return;
    }
    let start = time.now() + DurationSeconds(STEM_LEAD_SECS);
    for (i, sample) in loaded {
        let settings = PlaybackSettings::default().with_playback(false);
        let mut events = AudioEvents::new(&time);
        settings.play_at(None, start, &mut events);
        commands.spawn((
            Stem(i),
            MusicPool,
            SamplePlayer::new(sample).looping(),
            settings,
            events,
            // Seedling's own example: its automatic events share the instant.
            DiffTimestamp::new(&time),
            sample_effects![VolumeNode {
                volume: Volume::SILENT,
                ..default()
            }],
        ));
    }
    *clock = MusicClock::new(start.0, &bank.music);
    director.stems_started = true;
    info!(bpm = bank.music.bpm, "Music started");
}

/// The state from the table (or the workbench), its fade at the audio
/// clock's now, onto the stems and the music filter; rubber tension closes
/// the filter further.
fn direct_music(
    time: Res<Time<Audio>>,
    bank: Res<Bank>,
    clock: Res<MusicClock>,
    ducks: Res<Ducks>,
    view: GameView,
    tutorial: TutorialView,
    spectator: Res<SpectatorView>,
    status: Query<&MatchStatus>,
    mut director: ResMut<MusicDirector>,
    stems: Query<(&Stem, &SampleEffects)>,
    mut volumes: Query<&mut VolumeNode, With<EffectOf>>,
    mut bed: Query<&mut VolumeNode, (With<BedVolume>, Without<EffectOf>)>,
    mut filter: Single<&mut FastLowpassNode, With<MusicFilter>>,
) {
    let status = status.single().ok();
    let inputs = MusicInputs {
        live: view.live(),
        tutorial: tutorial.active(),
        phase: status.map(|s| s.phase),
        secs_left: status.and_then(|s| s.secs_left),
        final_round: status.is_some_and(|s| s.rounds > 1 && s.round == s.rounds),
        spectating: spectator.active,
        duel: director.duel,
    };
    let wanted = director
        .forced
        .unwrap_or_else(|| music_state(&inputs, &bank.music));
    let level = director.step(
        wanted,
        inputs.phase,
        bank.is_changed(),
        &bank.music.state,
        &clock,
        time.now().0,
    );
    let duck = Volume::Decibels(ducks.stems_db(&bank.mix.duck)).linear();
    for (stem, effects) in &stems {
        // Not `get_effect_mut`: in bevy_seedling 0.9.0 it counts unmatched
        // effects too, so a sample with several effects always errors.
        if let Some(mut node) = volumes.iter_effects_mut(effects).matched().next() {
            set_volume(&mut node, level.gains[stem.0] * duck);
        }
    }
    for mut node in &mut bed {
        set_volume(&mut node, level.gains[BED] * duck);
    }
    let tense = bank.mix.duck.tension_cutoff_hz;
    let cutoff = if tense > 0.0 && tense < level.cutoff_hz {
        level.cutoff_hz * (tense / level.cutoff_hz).powf(ducks.tension)
    } else {
        level.cutoff_hz
    };
    if filter.cutoff_hz != cutoff {
        filter.cutoff_hz = cutoff;
    }
}

/// How deep each duck is now, 0 (off) to 1 (its full dB in `[mix.duck]`).
#[derive(Resource, Clone, Copy, Debug, Default, PartialEq)]
pub struct Ducks {
    /// A stinger plays.
    pub stinger: f32,
    /// A kill chime plays.
    pub kill: f32,
    /// The menu is open during online play.
    pub menu: f32,
    /// The own rider is dead.
    pub death: f32,
    /// The own rubber under the amber band: 0 at the band, 1 empty.
    pub tension: f32,
}

impl Ducks {
    /// The duck of `bus`, in dB.
    pub fn bus_db(&self, bus: Bus, d: &Duck) -> f32 {
        match bus {
            Bus::Music => d.menu_db * self.menu + d.tension_music_db * self.tension,
            Bus::Engines => d.stinger_engines_db * self.stinger + d.menu_db * self.menu,
            Bus::Effects => d.menu_db * self.menu,
            Bus::Interface => 0.0,
        }
    }

    /// The duck of the stems under a stinger or a kill chime, in dB, on top
    /// of the music bus (which the stingers share).
    pub fn stems_db(&self, d: &Duck) -> f32 {
        d.stinger_music_db * self.stinger + d.kill_music_db * self.kill
    }

    /// The duck of the other riders' voices, in dB, on top of their bus.
    pub fn others_db(&self, d: &Duck) -> f32 {
        d.death_others_db * self.death + d.rubber_others_db * self.tension
    }
}

/// A duck's depth one frame on: toward full in `attack_ms` while `on`, back
/// to none in `release_ms`.
fn envelope(depth: f32, on: bool, dt: f32, duck: &Duck) -> f32 {
    if on {
        ramp(depth, 1.0, dt, duck.attack_ms)
    } else {
        ramp(depth, 0.0, dt, duck.release_ms)
    }
}

/// The ducks from what plays and the own rider. Real time: a paused local
/// game keeps its music and menu going.
fn duck_levels(
    time: Res<Time<Real>>,
    bank: Res<Bank>,
    thresholds: Res<PlayThresholds>,
    menu: Res<MenuState>,
    view: GameView,
    arena: Query<&SimParams, With<Arena>>,
    own: Query<(&Life, &Drive), (With<Player>, With<LocalRider>)>,
    playing: Query<(&Playing, &Sampler)>,
    mut ducks: ResMut<Ducks>,
) {
    let (dt, duck) = (time.delta_secs(), &bank.mix.duck);
    let heard = |sfx: &dyn Fn(Sfx) -> bool| {
        playing
            .iter()
            .any(|(p, sampler)| sfx(p.0) && sampler.is_playing())
    };
    let stinger = heard(&|sfx| sfx.bus() == Bus::Music && sfx != Sfx::Kill);
    let kill = heard(&|sfx| sfx == Sfx::Kill);
    let live = view.live();
    let own = own.single().ok();
    let dead = live && own.is_some_and(|(life, _)| !life.alive);
    let tension = match own {
        Some((life, drive)) if live && life.alive && !view.paused() => {
            let fraction = rubber_fraction(drive.rubber, room_physics(&arena).base_rubber);
            let amber = thresholds.rubber_amber_max;
            if amber > 0.0 {
                (1.0 - fraction / amber).clamp(0.0, 1.0)
            } else {
                0.0
            }
        }
        _ => 0.0,
    };
    let next = Ducks {
        stinger: envelope(ducks.stinger, stinger, dt, duck),
        kill: envelope(ducks.kill, kill, dt, duck),
        menu: envelope(ducks.menu, menu.open && live && !view.local(), dt, duck),
        death: envelope(ducks.death, dead, dt, duck),
        tension,
    };
    if *ducks != next {
        *ducks = next;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn shipped() -> Bank {
        toml::from_str(crate::bank::SHIPPED_BANK_TOML).unwrap()
    }

    fn playing(secs_left: Option<u16>) -> MusicInputs {
        MusicInputs {
            live: true,
            phase: Some(MatchPhase::Playing),
            secs_left,
            ..default()
        }
    }

    #[test]
    fn each_row_of_the_table_and_the_first_that_holds_wins() {
        use MatchPhase::*;
        let music = shipped().music;
        let state = |i: MusicInputs| music_state(&i, &music);
        let heat = music.heat_secs as u16;
        let riser = music.riser_secs.ceil() as u16;
        let phase = |phase, secs_left| MusicInputs {
            phase: Some(phase),
            secs_left,
            ..playing(None)
        };

        assert_eq!(state(MusicInputs::default()), MusicState::Menu);
        let tutorial = MusicInputs {
            tutorial: true,
            ..playing(None)
        };
        assert_eq!(state(tutorial), MusicState::Tutorial);
        let out = MusicInputs {
            spectating: true,
            duel: true,
            ..playing(Some(5))
        };
        assert_eq!(state(out), MusicState::Spectator, "out beats duel");
        let duel = MusicInputs {
            duel: true,
            ..playing(Some(5))
        };
        assert_eq!(state(duel), MusicState::Duel, "duel beats heat");
        assert_eq!(state(playing(Some(heat))), MusicState::Heat);
        let final_round = MusicInputs {
            final_round: true,
            ..playing(Some(90))
        };
        assert_eq!(state(final_round), MusicState::Heat);
        assert_eq!(state(playing(Some(heat + 1))), MusicState::Round);
        assert_eq!(state(playing(None)), MusicState::Round, "no clock, no heat");
        assert_eq!(state(phase(Countdown, Some(9))), MusicState::Countdown);
        assert_eq!(state(phase(WindDown, Some(1))), MusicState::Intermission);
        assert_eq!(state(phase(Break, None)), MusicState::Intermission);
        assert_eq!(state(phase(MatchOver, Some(riser + 1))), MusicState::Over);
        assert_eq!(state(phase(MatchOver, Some(riser))), MusicState::Countdown);
        assert_eq!(state(phase(Free, None)), MusicState::Waiting);
        let break_out = MusicInputs {
            spectating: true,
            ..phase(WindDown, Some(riser + 1))
        };
        assert_eq!(
            state(break_out),
            MusicState::Intermission,
            "every rider is out between rounds"
        );
    }

    /// A table whose changes wait for their bar, but the countdown and the
    /// spectator land at once.
    fn states() -> States {
        let state = |bed, change| Layers {
            bed,
            change,
            fade_ms: 500,
            ..default()
        };
        States {
            round: state(0.5, Change::Bar),
            heat: state(0.8, Change::Bar),
            countdown: state(0.3, Change::Now),
            spectator: state(0.2, Change::Now),
            ..default()
        }
    }

    fn clock() -> MusicClock {
        let music = Music {
            bpm: 120.0,
            beats_per_bar: 4,
            ..default()
        };
        MusicClock::new(10.0, &music)
    }

    #[test]
    fn a_change_lands_on_the_next_line_of_the_grid() {
        let clock = clock();
        let bar = clock.bar;
        assert_eq!(clock.next(10.0 + bar, Change::Bar), 10.0 + bar, "on a line");
        assert_eq!(clock.next(10.0 + bar + 0.01, Change::Bar), 10.0 + 2.0 * bar);
        assert_eq!(
            clock.next(10.0 + bar + 0.01, Change::Beat),
            10.0 + bar + clock.beat
        );
        assert_eq!(clock.next(11.3, Change::Now), 11.3);
        let unstarted = MusicClock::default();
        assert_eq!(unstarted.next(11.3, Change::Bar), 11.3);
        let no_tempo = MusicClock::new(10.0, &Music::default());
        assert_eq!(no_tempo.next(11.3, Change::Bar), 11.3, "bpm 0: at once");
    }

    #[test]
    fn a_change_waits_for_the_next_bar_and_go_does_not() {
        let states = states();
        let clock = clock();
        let mut director = MusicDirector::default();
        let now = 10.0 + clock.bar * 3.0 + 0.1;
        let starting = Some(MatchPhase::Countdown);
        director.step(MusicState::Countdown, starting, false, &states, &clock, now);
        assert_eq!(director.fade.unwrap().at, now, "countdown lands at once");

        // Final round: heat waits for a bar, but not when the round starts.
        let playing = Some(MatchPhase::Playing);
        director.step(MusicState::Heat, playing, false, &states, &clock, now + 1.0);
        assert_eq!(director.fade.unwrap().at, now + 1.0);

        // Heat after the round started waits for the next bar line.
        let mut director = MusicDirector::default();
        director.step(MusicState::Round, playing, false, &states, &clock, now);
        let round = director.step(
            MusicState::Round,
            playing,
            false,
            &states,
            &clock,
            now + 5.0,
        );
        let waiting = director.step(MusicState::Heat, playing, false, &states, &clock, now + 5.1);
        let line = clock.next(now + 5.1, Change::Bar);
        assert!(line > now + 5.1);
        assert_eq!(director.fade.unwrap().at, line);
        assert_eq!(waiting, round, "nothing moves before the bar");
        let heat = Level::of(&states.heat);
        let fade = f64::from(states.heat.fade_ms) / 1000.0;
        let landed = director.step(
            MusicState::Heat,
            playing,
            false,
            &states,
            &clock,
            line + fade,
        );
        assert_eq!(landed, heat);
    }

    #[test]
    fn a_change_waiting_for_its_bar_is_dropped_by_a_later_one() {
        let states = states();
        let clock = clock();
        let playing = Some(MatchPhase::Playing);
        let mut director = MusicDirector::default();
        let now = 10.5;
        director.step(MusicState::Round, playing, false, &states, &clock, now);
        let round = director.step(
            MusicState::Round,
            playing,
            false,
            &states,
            &clock,
            now + 5.0,
        );
        director.step(MusicState::Heat, playing, false, &states, &clock, now + 5.1);
        // Out before the bar: glass at once, and the bar brings no heat.
        director.step(
            MusicState::Spectator,
            playing,
            false,
            &states,
            &clock,
            now + 5.2,
        );
        assert_eq!(director.fade.unwrap().from, round);
        let late = director.step(
            MusicState::Spectator,
            playing,
            false,
            &states,
            &clock,
            now + 30.0,
        );
        assert_eq!(late, Level::of(&states.spectator));
    }

    #[test]
    fn restarted_stems_fade_in_from_silence_and_the_bed_keeps_its_level() {
        let states = States {
            menu: Layers {
                bed: 1.0,
                pulse: 1.0,
                change: Change::Bar,
                fade_ms: 500,
                ..default()
            },
            ..default()
        };
        let clock = clock();
        let mut director = MusicDirector::default();
        let menu = |d: &mut MusicDirector, now| {
            d.step(MusicState::Menu, None, false, &states, &clock, now)
        };
        menu(&mut director, 10.0);
        let heard = menu(&mut director, 20.0);
        assert_eq!(heard, Level::of(&states.menu));

        director.stems_started = true;
        let restarted = menu(&mut director, 20.1);
        assert_eq!(restarted.gains[BED], heard.gains[BED], "the bed plays on");
        assert_eq!(restarted.gains[1], 0.0, "the stems start silent");
        let fade = f64::from(states.menu.fade_ms) / 1000.0;
        let line = clock.next(20.1, Change::Bar);
        assert_eq!(menu(&mut director, line + fade), heard, "and fade in");
    }

    #[test]
    fn a_state_without_a_cutoff_is_open() {
        assert_eq!(Level::of(&Layers::default()).cutoff_hz, OPEN_HZ);
    }

    #[test]
    fn a_duck_comes_in_on_its_attack_and_leaves_on_its_release() {
        let duck = Duck {
            attack_ms: 50,
            release_ms: 400,
            ..default()
        };
        let frame = 0.016;
        let mut depth = 0.0;
        let mut frames_in = 0;
        while depth < 1.0 {
            depth = envelope(depth, true, frame, &duck);
            frames_in += 1;
        }
        let mut frames_out = 0;
        while depth > 0.0 {
            let next = envelope(depth, false, frame, &duck);
            assert!(next < depth, "falls every frame");
            depth = next;
            frames_out += 1;
        }
        assert!(frames_in < frames_out, "{frames_in} in, {frames_out} out");
    }

    #[test]
    fn a_stinger_ducks_the_stems_and_not_the_bus_it_plays_on() {
        let duck = Duck {
            stinger_music_db: -4.0,
            kill_music_db: -3.0,
            ..default()
        };
        let ducks = Ducks {
            stinger: 1.0,
            kill: 1.0,
            ..default()
        };
        assert_eq!(ducks.bus_db(Bus::Music, &duck), 0.0);
        assert_eq!(
            ducks.stems_db(&duck),
            duck.stinger_music_db + duck.kill_music_db
        );
    }

    #[test]
    fn the_stems_restart_on_another_file_a_replaced_file_or_another_bpm() {
        use bevy::ecs::system::RunSystemOnce;
        use std::num::NonZeroU32;

        let mut world = World::new();
        world.init_resource::<Time<Audio>>();
        world.init_resource::<MusicClock>();
        world.init_resource::<MusicDirector>();
        world.init_resource::<Messages<AssetEvent<AudioSample>>>();
        let mut samples = Assets::<AudioSample>::default();
        let rate = NonZeroU32::new(48_000).unwrap();
        let mut sounds = Sounds::default();
        for file in ["drums.ogg", "pulse.ogg", "drums2.ogg"] {
            let sample = samples.add(AudioSample::new(vec![vec![0.0; 4]], rate));
            sounds.0.insert(file.into(), sample);
        }
        let pulse = sounds.0["pulse.ogg"].id();
        world.insert_resource(samples);
        world.insert_resource(sounds);
        let mut bank = shipped();
        bank.music.stems = crate::bank::Stems {
            // Streamed, never a sampled stem.
            bed: "bed.ogg".into(),
            pulse: "pulse.ogg".into(),
            drums: "drums.ogg".into(),
            ..default()
        };
        world.insert_resource(bank);

        fn stems(world: &mut World) -> usize {
            world.run_system_once(start_stems).unwrap();
            world.query::<&Stem>().iter(world).count()
        }
        fn plays_on(world: &mut World) {
            let mut ids = world.query_filtered::<Entity, With<Stem>>();
            let before: Vec<Entity> = ids.iter(world).collect();
            assert_eq!(stems(world), 2);
            assert_eq!(ids.iter(world).collect::<Vec<_>>(), before, "no restart");
        }
        fn restarts(world: &mut World) {
            assert_eq!(stems(world), 0, "the set stops");
            assert_eq!(stems(world), 2, "and starts again");
        }
        assert_eq!(stems(&mut world), 2, "the named stems start");
        plays_on(&mut world);

        world.resource_mut::<Bank>().music.stems.drums = "drums2.ogg".into();
        restarts(&mut world);
        plays_on(&mut world);
        world.write_message(AssetEvent::<AudioSample>::Modified { id: pulse });
        restarts(&mut world);
        world
            .resource_mut::<Messages<AssetEvent<AudioSample>>>()
            .clear();
        plays_on(&mut world);
        world.resource_mut::<Bank>().music.bpm *= 2.0;
        restarts(&mut world);
        plays_on(&mut world);
    }
}
