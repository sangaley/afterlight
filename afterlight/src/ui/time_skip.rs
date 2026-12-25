//! Time, two, three or four times as fast: for the waiting there is in a
//! salvage job or a long haul, without making the crew or the ship quicker.
//!
//! `]` is faster (and from 4x round to normal again, so one key or the
//! button in the key strip does it all), `[` slower. It drops back to normal
//! by itself when somebody starts a fight with you, when a jump between stars
//! is begun, and at a berth: nobody should lose a ship to a fast clock.

use bevy::prelude::*;

use crate::components::*;
use crate::events::{DamageSource, LoadGameRequest, NotificationType, ShipDamaged, ShowNotification};
use crate::states::{BuildState, GameState};

pub const SPEEDS: [f32; 4] = [1.0, 2.0, 3.0, 4.0];

/// How fast the player has asked the clock to run; None is normal. Only what
/// was asked for here is ever undone here: test runs set the clock themselves.
#[derive(Resource, Default)]
pub struct TimeSkip(pub Option<f32>);

/// The speed after `now`, up or down. Up from the fastest is normal again.
pub fn next_speed(now: f32, up: bool) -> f32 {
    let i = SPEEDS.iter().position(|s| (*s - now).abs() < 0.01).unwrap_or(0);
    if up { SPEEDS[(i + 1) % SPEEDS.len()] } else { SPEEDS[i.saturating_sub(1)] }
}

fn time_keys(
    keyboard: Res<ButtonInput<KeyCode>>,
    build: Res<State<BuildState>>,
    camera: Res<crate::camera::CameraState>,
    jumping: Query<(), (With<Ship>, With<crate::celestial::components::WarpCharging>)>,
    mut skip: ResMut<TimeSkip>,
    mut clock: ResMut<Time<Virtual>>,
    mut notes: MessageWriter<ShowNotification>,
) {
    let up = keyboard.just_pressed(KeyCode::BracketRight);
    if !(up || keyboard.just_pressed(KeyCode::BracketLeft)) || *build.get() != BuildState::Inactive {
        return;
    }
    let mut say = |message: String, duration: f32| {
        notes.write(ShowNotification { message, notification_type: NotificationType::Info, duration });
    };
    let to = next_speed(skip.0.unwrap_or(1.0), up);
    if to > 1.0 && in_a_fight(&camera) {
        say("Time stays normal while someone is fighting you.".into(), 2.5);
        return;
    }
    if to > 1.0 && !jumping.is_empty() {
        say("Time stays normal while the jump drive charges.".into(), 2.5);
        return;
    }
    if to == skip.0.unwrap_or(1.0) {
        return;
    }
    skip.0 = (to > 1.0).then_some(to);
    clock.set_relative_speed(to);
    say(if to > 1.0 { format!("Time {to}x.  ] faster   [ slower") } else { "Time back to normal.".into() }, 2.0);
}

/// An enemy is after the player, by the same reading the camera goes by.
fn in_a_fight(camera: &crate::camera::CameraState) -> bool {
    camera.fight_zoom.is_some() || camera.fight_framing_off
}

/// Back to normal when it matters.
fn back_to_normal(
    camera: Res<crate::camera::CameraState>,
    jumping: Query<(), (With<Ship>, With<crate::celestial::components::WarpCharging>)>,
    mut hits: MessageReader<ShipDamaged>,
    mut skip: ResMut<TimeSkip>,
    mut clock: ResMut<Time<Virtual>>,
    mut notes: MessageWriter<ShowNotification>,
) {
    let hit = hits.read().filter(|h| matches!(h.source, DamageSource::Gunfire)).count() > 0;
    if skip.0.is_none() {
        return;
    }
    let why = if hit || in_a_fight(&camera) {
        "Time back to normal: you're under attack."
    } else if !jumping.is_empty() {
        "Time back to normal for the jump."
    } else {
        return;
    };
    skip.0 = None;
    clock.set_relative_speed(1.0);
    notes.write(ShowNotification { message: why.into(), notification_type: NotificationType::Warning, duration: 3.0 });
}

fn stop(mut skip: ResMut<TimeSkip>, mut clock: ResMut<Time<Virtual>>) {
    if skip.0.take().is_some() {
        clock.set_relative_speed(1.0);
    }
}

pub struct TimeSkipPlugin;

impl Plugin for TimeSkipPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<TimeSkip>().add_systems(Update, crate::debug::time_chip);
        // God mode has its own, faster, on the same keys.
        if crate::debug::god_enabled() {
            return;
        }
        app.add_systems(Update, (time_keys, back_to_normal).chain().run_if(in_state(GameState::Exploring)))
            .add_systems(Update, stop.run_if(on_message::<LoadGameRequest>));
        for state in [GameState::StationDocked, GameState::Docked, GameState::MainMenu, GameState::GameOver, GameState::Loading, GameState::Truth] {
            app.add_systems(OnEnter(state), stop);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin));
        app.insert_state(GameState::Exploring);
        app.insert_state(BuildState::Inactive);
        app.init_resource::<ButtonInput<KeyCode>>()
            .init_resource::<crate::camera::CameraState>()
            .init_resource::<TimeSkip>()
            .add_message::<ShowNotification>()
            .add_message::<ShipDamaged>();
        app.add_systems(Update, (time_keys, back_to_normal).chain().run_if(in_state(GameState::Exploring)));
        app.add_systems(OnEnter(GameState::StationDocked), stop);
        app.world_mut().spawn(Ship);
        app
    }

    fn tap(app: &mut App, key: KeyCode) -> f32 {
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
        app.update();
        let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
        keys.release(key);
        keys.clear();
        speed(app)
    }

    fn speed(app: &App) -> f32 {
        app.world().resource::<Time<Virtual>>().relative_speed()
    }

    #[test]
    fn one_key_goes_all_the_way_round() {
        let mut app = app();
        let seen: Vec<f32> = (0..5).map(|_| tap(&mut app, KeyCode::BracketRight)).collect();
        assert_eq!(seen, [2.0, 3.0, 4.0, 1.0, 2.0]);
        assert_eq!(tap(&mut app, KeyCode::BracketLeft), 1.0);
        assert_eq!(tap(&mut app, KeyCode::BracketLeft), 1.0);
    }

    /// A fight brings it back, and keeps it there.
    #[test]
    fn a_fight_brings_time_back_to_normal() {
        let mut app = app();
        assert_eq!(tap(&mut app, KeyCode::BracketRight), 2.0);
        app.world_mut().resource_mut::<crate::camera::CameraState>().fight_zoom = Some(10.0);
        app.update();
        assert_eq!(speed(&app), 1.0);
        assert_eq!(tap(&mut app, KeyCode::BracketRight), 1.0);
    }

    #[test]
    fn docking_does_too() {
        let mut app = app();
        tap(&mut app, KeyCode::BracketRight);
        app.world_mut().resource_mut::<NextState<GameState>>().set(GameState::StationDocked);
        app.update();
        assert_eq!(speed(&app), 1.0);
    }

    /// A speed something else set is left alone.
    #[test]
    fn a_test_runs_own_clock_is_not_touched() {
        let mut app = app();
        app.world_mut().resource_mut::<Time<Virtual>>().set_relative_speed(8.0);
        app.world_mut().resource_mut::<crate::camera::CameraState>().fight_zoom = Some(10.0);
        app.update();
        assert_eq!(speed(&app), 8.0);
    }
}
