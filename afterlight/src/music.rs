//! The music: the composer's tracks, brought in by what's happening.
//!
//! Drop a file named for its moment into `assets/audio/music/` (.ogg or
//! .mp3) and it plays; assets/audio/music/README.md lists them. A moment with
//! no track of its own borrows the nearest one, and with none at all there is
//! silence. Every track loops, and one fades into the next.

use bevy::audio::{AudioSink, AudioSinkPlayback, Volume};
use bevy::prelude::*;

use crate::components::Ship;
use crate::events::{DamageSource, ShipDamaged, WeaponFired};
use crate::states::GameState;
use crate::ui::menu_buttons::GameSettings;

/// Music at full, under the guns.
const MUSIC_VOL: f32 = 0.45;
/// An enemy firing within this is a fight you're in.
const FIGHT_RANGE: f32 = 12_000.0;
/// How long after the last shot it's still a fight, in seconds.
const FIGHT_HOLD: f32 = 14.0;
/// How far the story has gone before quiet flying turns uneasy.
const UNEASY_FROM: f32 = 0.45;

/// What the music is for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Mood {
    Menu,
    Station,
    Calm,
    Tension,
    Combat,
    Ending,
}

impl Mood {
    const ALL: [Mood; 6] = [Mood::Menu, Mood::Station, Mood::Calm, Mood::Tension, Mood::Combat, Mood::Ending];

    fn file(self) -> &'static str {
        match self {
            Mood::Menu => "menu",
            Mood::Station => "station",
            Mood::Calm => "calm",
            Mood::Tension => "tension",
            Mood::Combat => "combat",
            Mood::Ending => "ending",
        }
    }

    /// Whose track it borrows when it has none.
    fn instead(self) -> Option<Mood> {
        match self {
            Mood::Station | Mood::Tension => Some(Mood::Calm),
            Mood::Combat | Mood::Ending => Some(Mood::Tension),
            Mood::Menu | Mood::Calm => None,
        }
    }

    /// Seconds to come in: a fight at once, everything else unnoticed.
    fn fade_in(self) -> f32 {
        if self == Mood::Combat { 1.5 } else { 5.0 }
    }
}

const FADE_OUT: f32 = 4.0;

/// The tracks there are.
#[derive(Resource, Default)]
struct Tracks(Vec<(Mood, Handle<AudioSource>)>);

/// The mood whose track plays for `mood`: its own, or the nearest it can borrow.
fn track_for(mood: Mood, has: impl Fn(Mood) -> bool) -> Option<Mood> {
    let mut at = Some(mood);
    while let Some(m) = at {
        if has(m) {
            return Some(m);
        }
        at = m.instead();
    }
    None
}

/// A track playing, and how far in it is, 0..1.
#[derive(Component)]
struct MusicTrack {
    mood: Mood,
    level: f32,
}

#[derive(Resource, Default)]
struct Fight {
    left: f32,
}

pub struct MusicPlugin;

impl Plugin for MusicPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Fight>()
            .init_resource::<Tracks>()
            .add_systems(Startup, find_tracks)
            .add_systems(Update, (watch_for_fights, play_music).chain());
    }
}

fn find_tracks(assets: Res<AssetServer>, mut tracks: ResMut<Tracks>) {
    let folder = bevy::asset::io::file::FileAssetReader::get_base_path().join("assets/audio/music");
    for mood in Mood::ALL {
        for ext in ["ogg", "mp3"] {
            let name = format!("{}.{ext}", mood.file());
            if folder.join(&name).exists() {
                info!("Music: {name}");
                tracks.0.push((mood, assets.load(format!("audio/music/{name}"))));
                break;
            }
        }
    }
}

fn watch_for_fights(
    mut fired: MessageReader<WeaponFired>,
    mut hurt: MessageReader<ShipDamaged>,
    mut fight: ResMut<Fight>,
    ship: Query<&Transform, With<Ship>>,
    time: Res<Time>,
) {
    fight.left = (fight.left - time.delta_secs()).max(0.0);
    let you = ship.single().ok().map(|t| t.translation.truncate());
    let near = fired.read().filter(|f| !f.from_player && you.is_some_and(|y| f.position.distance(y) < FIGHT_RANGE)).count() > 0;
    let hit = hurt.read().filter(|h| matches!(h.source, DamageSource::Gunfire)).count() > 0;
    if near || hit {
        fight.left = FIGHT_HOLD;
    }
}

/// What the moment calls for. None: leave what's playing (a pause).
fn mood_of(state: GameState, fighting: bool, story: f32) -> Option<Option<Mood>> {
    Some(match state {
        GameState::Paused => return None,
        GameState::MainMenu => Some(Mood::Menu),
        GameState::StationDocked | GameState::Docked => Some(Mood::Station),
        GameState::Exploring if fighting => Some(Mood::Combat),
        GameState::Exploring if story >= UNEASY_FROM => Some(Mood::Tension),
        GameState::Exploring => Some(Mood::Calm),
        GameState::Truth => Some(Mood::Ending),
        GameState::Loading | GameState::GameOver => None,
    })
}

#[allow(clippy::too_many_arguments)]
fn play_music(
    mut commands: Commands,
    tracks: Res<Tracks>,
    state: Res<State<GameState>>,
    fight: Res<Fight>,
    story: Option<Res<crate::narrative::CascadeState>>,
    settings: Res<GameSettings>,
    global: Res<GlobalVolume>,
    // Real time: the map and the loading screen hold the game clock.
    time: Res<Time<Real>>,
    mut playing: Query<(Entity, &mut MusicTrack, Option<&mut AudioSink>)>,
    mut wanted: Local<Option<Mood>>,
) {
    if tracks.0.is_empty() {
        return;
    }
    if let Some(mood) = mood_of(*state.get(), fight.left > 0.0, story.map_or(0.0, |s| s.level)) {
        *wanted = mood.and_then(|m| track_for(m, |m| tracks.0.iter().any(|(t, _)| *t == m)));
    }
    let mut there = false;
    for (entity, mut track, sink) in &mut playing {
        let on = *wanted == Some(track.mood);
        there |= on;
        let step = if on { 1.0 / track.mood.fade_in() } else { -1.0 / FADE_OUT } * time.delta_secs();
        track.level = (track.level + step).clamp(0.0, 1.0);
        if let Some(mut sink) = sink {
            // Equal power: two tracks crossing don't dip in the middle.
            let gain = (track.level * std::f32::consts::FRAC_PI_2).sin();
            sink.set_volume(Volume::Linear(gain * MUSIC_VOL * settings.music_volume * crate::audio::master(&global)));
        }
        if !on && track.level <= 0.0 {
            commands.entity(entity).despawn();
        }
    }
    if let (Some(mood), false) = (*wanted, there) {
        if let Some((_, handle)) = tracks.0.iter().find(|(m, _)| *m == mood) {
            commands.spawn((
                AudioPlayer(handle.clone()),
                PlaybackSettings::LOOP.with_volume(Volume::Linear(0.0)),
                MusicTrack { mood, level: 0.0 },
            ));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_missing_track_borrows_the_nearest() {
        let only = |have: &'static [Mood]| move |m: Mood| have.contains(&m);
        assert_eq!(track_for(Mood::Combat, only(&[Mood::Calm])), Some(Mood::Calm));
        assert_eq!(track_for(Mood::Combat, only(&[Mood::Calm, Mood::Combat])), Some(Mood::Combat));
        assert_eq!(track_for(Mood::Menu, only(&[Mood::Calm])), None, "the menu is its own");
        assert_eq!(track_for(Mood::Ending, only(&[])), None);
    }

    #[test]
    fn the_moment_picks_the_music() {
        assert_eq!(mood_of(GameState::Exploring, false, 0.0), Some(Some(Mood::Calm)));
        assert_eq!(mood_of(GameState::Exploring, false, 0.8), Some(Some(Mood::Tension)));
        assert_eq!(mood_of(GameState::Exploring, true, 0.8), Some(Some(Mood::Combat)));
        assert_eq!(mood_of(GameState::Paused, true, 0.0), None, "a pause leaves it playing");
        assert_eq!(mood_of(GameState::GameOver, false, 0.0), Some(None));
    }

    /// One track fades out as the next comes in, and then it's gone.
    #[test]
    fn a_fight_takes_over_and_gives_back() {
        let mut app = App::new();
        app.insert_resource(Tracks(vec![(Mood::Calm, Handle::default()), (Mood::Combat, Handle::default())]))
            .init_resource::<Fight>()
            .init_resource::<GameSettings>()
            .init_resource::<GlobalVolume>()
            .insert_resource(State::new(GameState::Exploring))
            .init_resource::<Time<Real>>()
            .add_systems(Update, play_music);
        let run = |app: &mut App, secs: f32| {
            for _ in 0..(secs * 10.0) as usize {
                app.world_mut().resource_mut::<Time<Real>>().advance_by(std::time::Duration::from_millis(100));
                app.update();
            }
            let mut q = app.world_mut().query::<&MusicTrack>();
            let mut on: Vec<Mood> = q.iter(app.world()).map(|t| t.mood).collect();
            on.sort_by_key(|m| *m as u8);
            on
        };
        assert_eq!(run(&mut app, 6.0), vec![Mood::Calm]);
        app.world_mut().resource_mut::<Fight>().left = 10.0;
        assert_eq!(run(&mut app, 1.0), vec![Mood::Calm, Mood::Combat], "crossing");
        assert_eq!(run(&mut app, 6.0), vec![Mood::Combat]);
        app.world_mut().resource_mut::<Fight>().left = 0.0;
        assert_eq!(run(&mut app, 6.0), vec![Mood::Calm]);
    }
}
