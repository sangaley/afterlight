//! The loading curtain.
//!
//! A new expedition or a loaded save used to open on a half-built world:
//! the station's arms, sections and moored ships came in one by one over ten
//! seconds or so, as their pictures were painted (world::raft_art,
//! world::raft_look) and their art loaded. Now a plain screen covers it,
//! with the game clock held, until what's in view is all there -- every
//! station picture painted, every sprite's art and every roof in -- and
//! then fades. Never shorter than MIN_S, so it doesn't flicker; never
//! longer than MAX_S, so a picture that never comes can't hold the game.
//! Keys and clicks don't reach the game while it's up.

use bevy::input::InputSystems;
use bevy::prelude::*;

use super::theme::{ThemeColors, ThemeFonts};
use crate::events::{GameLoaded, NewExpeditionRequest};

/// Shortest time the curtain stays up, in real seconds.
const MIN_S: f64 = 1.5;
/// How long everything must stay ready before it lifts: a picture asked for
/// a frame later would otherwise slip through.
const HOLD_S: f64 = 0.75;
/// Longest it stays up whatever is still coming.
const MAX_S: f64 = 30.0;
/// The fade out.
const FADE_S: f64 = 0.5;

/// Whether the curtain is up, and since when (real seconds).
#[derive(Resource, Default)]
pub struct Curtain {
    up_since: Option<f64>,
    ready_since: Option<f64>,
    lifting_since: Option<f64>,
    /// The game clock was running when it went up, and is held by it.
    held_clock: bool,
}

impl Curtain {
    /// Up and not yet lifting: the game is held.
    pub fn is_up(&self) -> bool {
        self.up_since.is_some() && self.lifting_since.is_none()
    }
}

#[derive(Component)]
struct CurtainRoot;

#[derive(Component)]
struct CurtainNote;

pub struct LoadingPlugin;

impl Plugin for LoadingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Curtain>()
            .add_systems(PreUpdate, swallow_input.after(InputSystems))
            .add_systems(Update, (raise_curtain, watch_curtain).chain());
    }
}

/// Up on a new expedition or a load that worked.
fn raise_curtain(
    mut commands: Commands,
    mut news: MessageReader<NewExpeditionRequest>,
    mut loads: MessageReader<GameLoaded>,
    mut curtain: ResMut<Curtain>,
    mut clock: ResMut<Time<Virtual>>,
    real: Res<Time<Real>>,
    roots: Query<Entity, With<CurtainRoot>>,
) {
    let new = news.read().count() > 0;
    let loaded = loads.read().any(|l| l.success);
    if !new && !loaded {
        return;
    }
    for e in &roots {
        commands.entity(e).despawn();
    }
    let now = real.elapsed_secs_f64();
    info!("Loading curtain up ({})", if new { "new expedition" } else { "save loaded" });
    // Raised again while already up (a load during loading): the clock it
    // holds is still held.
    let held = curtain.held_clock && curtain.up_since.is_some();
    *curtain = Curtain { up_since: Some(now), held_clock: held, ..default() };
    if !clock.is_paused() {
        clock.pause();
        curtain.held_clock = true;
    }
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                width: Val::Percent(100.0),
                height: Val::Percent(100.0),
                flex_direction: FlexDirection::Column,
                justify_content: JustifyContent::Center,
                align_items: AlignItems::Center,
                row_gap: Val::Px(10.0),
                ..default()
            },
            BackgroundColor(ThemeColors::HUD_BG_SOLID),
            // Over everything the game draws, under the perf readout.
            GlobalZIndex(i32::MAX - 2),
            // The topmost pickable node: clicks stop here.
            Button,
            Interaction::default(),
            CurtainRoot,
        ))
        .with_children(|root| {
            root.spawn((
                Text::new("LOADING"),
                TextFont { font_size: FontSize::Px(ThemeFonts::H2), ..default() },
                TextColor(ThemeColors::TEXT_TITLE),
            ));
            root.spawn((
                Text::new(""),
                TextFont { font_size: FontSize::Px(ThemeFonts::BODY_SMALL), ..default() },
                TextColor(ThemeColors::TEXT_MUTED),
                CurtainNote,
            ));
        });
}

/// What's still coming, worst first, and how many of it.
fn still_coming(
    bakes: Option<&crate::world::raft_art::RaftBakes>,
    looks: Option<&crate::world::raft_look::ShipLooks>,
    art_left: usize,
    roofs_left: usize,
) -> Option<String> {
    if let Some(bakes) = bakes {
        if !bakes.settled() {
            return Some("Laying out the station".into());
        }
        if crate::world::raft_look::ship_look() && looks.is_some_and(|l| !l.settled(bakes)) {
            return Some("Painting the station".into());
        }
    }
    if art_left > 0 {
        return Some(format!("Loading art · {art_left} left"));
    }
    if roofs_left > 0 {
        return Some(format!("Fitting hulls · {roofs_left} left"));
    }
    None
}

/// Lift it once everything has been ready for a moment (or it's been up too
/// long), and fade it.
#[allow(clippy::too_many_arguments)]
fn watch_curtain(
    mut commands: Commands,
    mut curtain: ResMut<Curtain>,
    mut clock: ResMut<Time<Virtual>>,
    real: Res<Time<Real>>,
    assets: Res<AssetServer>,
    images: Res<Assets<Image>>,
    bakes: Option<Res<crate::world::raft_art::RaftBakes>>,
    looks: Option<Res<crate::world::raft_look::ShipLooks>>,
    sprites: Query<&Sprite>,
    bare_roofs: Query<(), (With<crate::vfx::ship_roof::RoofFrame>, Without<crate::vfx::roof_mesh::RoofMeshes>)>,
    roots: Query<Entity, With<CurtainRoot>>,
    mut paint: Query<(&mut BackgroundColor, Option<&Children>), With<CurtainRoot>>,
    mut texts: Query<&mut TextColor>,
    mut note: Query<&mut Text, With<CurtainNote>>,
) {
    let Some(up) = curtain.up_since else { return };
    let now = real.elapsed_secs_f64();

    if let Some(lifting) = curtain.lifting_since {
        let left = (1.0 - (now - lifting) / FADE_S).clamp(0.0, 1.0) as f32;
        for (mut bg, kids) in &mut paint {
            bg.0.set_alpha(left);
            for k in kids.into_iter().flatten() {
                if let Ok(mut c) = texts.get_mut(*k) {
                    c.0.set_alpha(left);
                }
            }
        }
        if left <= 0.0 {
            for e in &roots {
                commands.entity(e).despawn();
            }
            *curtain = Curtain::default();
        }
        return;
    }

    let default_art = Handle::<Image>::default().id();
    let art_left = sprites
        .iter()
        .filter(|s| {
            let id = s.image.id();
            id != default_art && !images.contains(id) && !assets.load_state(id).is_failed()
        })
        .count();
    let waiting = still_coming(bakes.as_deref(), looks.as_deref(), art_left, bare_roofs.iter().count());
    if let Ok(mut text) = note.single_mut() {
        let line = waiting.clone().unwrap_or_else(|| "Ready".into());
        if text.0 != line {
            text.0 = line;
        }
    }
    let ready_for = match waiting {
        None => now - *curtain.ready_since.get_or_insert(now),
        Some(_) => {
            curtain.ready_since = None;
            0.0
        }
    };
    let up_for = now - up;
    if (up_for >= MIN_S && ready_for >= HOLD_S) || up_for >= MAX_S {
        if up_for >= MAX_S {
            warn!("Loading curtain lifted after {MAX_S}s with things still coming");
        } else {
            info!("Loading curtain lifted after {up_for:.1}s");
        }
        curtain.lifting_since = Some(now);
        if curtain.held_clock {
            clock.unpause();
            curtain.held_clock = false;
        }
    }
}

/// While it's up, the game hears no keys or buttons.
fn swallow_input(curtain: Res<Curtain>, mut keys: ResMut<ButtonInput<KeyCode>>, mut mouse: ResMut<ButtonInput<MouseButton>>) {
    if curtain.is_up() {
        keys.reset_all();
        mouse.reset_all();
    }
}
