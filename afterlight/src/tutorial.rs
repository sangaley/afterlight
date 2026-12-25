use bevy::prelude::*;

use crate::ai_ship::components::{AiShipType, AiShipWreck};
use crate::ai_ship::spawner;
use crate::building::ModuleRegistry;
use crate::components::{Ship, Weapon};
use crate::crew::eva_salvage::EvaSalvaging;
use crate::events::{NotificationType, ShowNotification};
use crate::states::{BuildState, GameState};
use crate::ui::theme::{ThemeColors, ThemeFonts, ThemeSpacing};

// ============================================================================
// GUIDED TUTORIAL
// The shakedown: Chief Marlow, the deck chief, walks the ship's newly woken
// mind (the player: the Halyard's AI, not its captain) through the loop, and
// the ideas behind it, not just the keys. The deeper systems are left to
// first-time tips (crate::tips). It alternates two kinds of step:
//   * ACTION steps advance when the player performs the action (thrust, ping,
//     kill, salvage, dock, build, ...).
//   * INFO steps (Advance::Continue) explain a concept — what the HUD means,
//     why the ship is modular, how the salvage economy works — and advance on
//     [Space]. Nothing is on a timer, so a slow reader is never rushed.
//
// The combat lesson is a real encounter. When the player reaches the scan step
// a single weak Recursive Kingdom raider is spawned OFF-SCREEN but inside radar range,
// so the player has to ping to find its bearing and fly out to it. Its weapons
// are clamped to a short range (`tame_tutorial_enemy`) so it holds near its
// spawn instead of charging across the system. It dies into a real wreck
// (ai_ship::wreck) the player then strips with a crew. Home space (Haven) is
// otherwise safe, so this is the player's only contact during training.
//
// It only arms on a brand-new expedition (never on a loaded save) and vanishes
// the moment training is done, so it stays out of the way of returning players.
// ============================================================================

/// How the current step is completed.
///
/// `pub` so the autoplay director (`autoplay.rs`, dev tooling) can ask what
/// the current step is waiting on and press the matching key, instead of
/// guessing its way through training.
#[derive(PartialEq, Eq, Clone, Copy, Debug)]
pub enum Advance {
    Launch,    // reached open space (launched from the station)
    Continue,  // an info step — read it, press [Space]
    Thrust,    // held W / Up
    Inside,    // looked inside the hull with [.] and came back out
    Scan,      // pressed Z (also the step the training raider spawns on)
    Lock,      // locked onto the training raider (right-click, or `\` picks it)
    Kill,      // the training raider became a wreck
    Salvage,   // a salvage detail is out
    Dock,      // docked at a station again
    Build,     // opened the shipyard (build mode)
    Comm, // turned to the station's Comm directory
    Crew,      // opened the crew menu
}

/// How much tougher the training raider is than its class. It was 4 against the
/// old starting ship, which put out five times the damage: a skiff came apart
/// in one salvo and there was no fight to learn from. Against the four guns
/// you start with now, as it is built is about right (`first_fight_tests`).
const TUTORIAL_ENEMY_TOUGHNESS: f32 = 1.0;

/// How far off the player's bow the training raider spawns. Off-screen at the
/// default zoom (~±1150 x ±650 world units visible) so it can't just be seen,
/// but well inside the starter RadarArray's 2500-unit ping range so a scan
/// reveals it. Diagonal so both axes clear the screen edge.
const ENEMY_SPAWN_OFFSET: Vec2 = Vec2::new(1400.0, 1400.0);

/// Weapon range the training raider is clamped to once spawned. Its engage
/// range is weapon-range * 1.05 (see ai_ship::ai_brain), so a short value keeps
/// it patrolling its spawn until the player closes in — instead of a Rust
/// Swarm's stock 4800-range rockets dragging it across the system on contact.
const TUTORIAL_ENEMY_RANGE: f32 = 700.0;

/// Width of the station services sheet (ui::spawn_docking_menu), which the
/// card keeps clear of while it's open.
const SERVICES_SHEET: f32 = 960.0;

/// One guided step: how it's completed. What the card says for it is data,
/// in two voices: Marlow's while he lives, the ship's own once he doesn't
/// (narrative::marlow, `data/marlow.json`, in this order).
struct TutorialStep {
    advance: Advance,
}

/// How many steps the shakedown has.
pub fn step_count() -> usize {
    STEPS.len()
}

/// The training script, in order. Action steps teach by doing; info steps
/// (Advance::Continue) teach the concept behind what the player just did.
/// Keys are written in [BRACKETS] since the card text is a single color.
const STEPS: &[TutorialStep] = &[
    TutorialStep {
        advance: Advance::Launch,
    },
    TutorialStep {
        advance: Advance::Continue,
    },
    TutorialStep {
        advance: Advance::Thrust,
    },
    TutorialStep {
        advance: Advance::Inside,
    },
    TutorialStep {
        advance: Advance::Scan,
    },
    TutorialStep {
        advance: Advance::Lock,
    },
    TutorialStep {
        advance: Advance::Kill,
    },
    TutorialStep {
        advance: Advance::Salvage,
    },
    TutorialStep {
        advance: Advance::Continue,
    },
    TutorialStep {
        advance: Advance::Dock,
    },
    TutorialStep {
        advance: Advance::Continue,
    },
    TutorialStep {
        advance: Advance::Build,
    },
    TutorialStep {
        advance: Advance::Comm,
    },
    TutorialStep {
        advance: Advance::Crew,
    },
    TutorialStep {
        advance: Advance::Continue,
    },
];

/// Runtime state for the guided tutorial. Armed on a brand-new expedition (see
/// `crate::ui::handle_menu_input`), never on a loaded save.
#[derive(Resource, Default)]
pub struct Tutorial {
    pub active: bool,
    pub step: usize,
    /// The training raider, once spawned — tracked so we can tell exactly when
    /// *it* (not some unrelated contact) has been reduced to a wreck.
    enemy: Option<Entity>,
    /// One-shot guard so the raider is only ever spawned once per expedition.
    enemy_spawned: bool,
    /// Set once the raider's weapons have been clamped to short range.
    enemy_tamed: bool,
    /// The inside-view step: the player has looked in (and must come back out).
    looked_inside: bool,
}

impl Tutorial {
    /// Start the tutorial from the beginning. Called when a new expedition
    /// launches from the main menu.
    pub fn begin(&mut self) {
        self.active = true;
        // AFTERLIGHT_TUTORIAL_STEP=<n> (testing): start at step n, 0-based.
        self.step = std::env::var("AFTERLIGHT_TUTORIAL_STEP").ok().and_then(|v| v.parse().ok()).unwrap_or(0);
        self.enemy = None;
        self.enemy_spawned = false;
        self.enemy_tamed = false;
        self.looked_inside = false;
    }

    pub fn combat_target(&self) -> Option<Entity> {
        match self.pending() {
            Some(Advance::Lock | Advance::Kill | Advance::Salvage) => self.enemy,
            _ => None,
        }
    }

    fn current(&self) -> Option<&'static TutorialStep> {
        STEPS.get(self.step)
    }

    /// What the current step is waiting on, or None when training is over or
    /// was never armed. Read by the autoplay director (`autoplay.rs`).
    pub fn pending(&self) -> Option<Advance> {
        if !self.active {
            return None;
        }
        self.current().map(|s| s.advance)
    }
}

/// Marks the raider spawned for the combat/salvage lesson.
#[derive(Component)]
struct TutorialEnemy;

/// Wrapper node — visibility is toggled here to show/hide the whole card.
#[derive(Component)]
struct TutorialRoot;

/// The card's title strip: whose voice the shakedown is in.
#[derive(Component)]
struct TutorialTitleText;

/// The "1 / N" progress readout in the card header.
#[derive(Component)]
struct TutorialProgressText;

/// The instruction/lesson line for the current step.
#[derive(Component)]
struct TutorialBodyText;

/// The footer prompt (continue hint + dismiss hint).
#[derive(Component)]
struct TutorialFooterText;

pub struct TutorialPlugin;

impl Plugin for TutorialPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Tutorial>()
            .add_systems(Startup, spawn_tutorial_card)
            // Passing back through the main menu (or dying) clears any leftover
            // tutorial state so a subsequently *loaded* save never shows the
            // card. A new expedition re-arms it via `Tutorial::begin`.
            .add_systems(OnEnter(GameState::MainMenu), deactivate_tutorial)
            .add_systems(OnEnter(GameState::GameOver), deactivate_tutorial)
            .add_systems(
                Update,
                (spawn_tutorial_enemy, tame_tutorial_enemy)
                    .run_if(in_state(GameState::Exploring)),
            )
            .add_systems(Update, (finish_on_departure, advance_tutorial, update_tutorial_card).chain());
    }
}

// An interstellar jump leaves the practice encounter behind.
fn finish_on_departure(
    mut jumps: MessageReader<crate::celestial::events::WarpJumpCompleted>,
    mut tutorial: ResMut<Tutorial>,
    mut notifications: MessageWriter<ShowNotification>,
) {
    if jumps.read().count() > 0 && tutorial.active {
        tutorial.active = false;
        notifications.write(ShowNotification {
            message: "Left training space. Follow LEADS for your next destination.".into(),
            notification_type: NotificationType::Info,
            duration: 5.0,
        });
    }
}

fn deactivate_tutorial(mut tutorial: ResMut<Tutorial>) {
    tutorial.active = false;
}

/// Spawns the (initially hidden) training card, pinned top-center below the HUD
/// bar and clear of the top-right notifications and the bottom build panel.
fn spawn_tutorial_card(mut commands: Commands) {
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                top: Val::Px(crate::ui::RIGHT_COLUMN_TOP),
                left: Val::Px(0.0),
                right: Val::Px(0.0),
                justify_content: JustifyContent::Center,
                ..default()
            },
            ZIndex(50),
            Visibility::Hidden,
            TutorialRoot,
            crate::ui::BelowTopBar,
        ))
        .with_children(|wrapper| {
            wrapper
                .spawn((
                    // A sheet, like every panel since the UI rework.
                    Node {
                        flex_direction: FlexDirection::Column,
                        width: Val::Px(460.0),
                        max_width: Val::Percent(96.0),
                        border: UiRect::all(Val::Px(1.0)),
                        ..default()
                    },
                    BackgroundColor(crate::ui::theme::Sheet::BG),
                    BorderColor::all(crate::ui::theme::Sheet::EDGE),
                ))
                .with_children(|card| {
                    // Title strip: who's talking, and how far along.
                    card.spawn((
                        Node {
                            width: Val::Percent(100.0),
                            justify_content: JustifyContent::SpaceBetween,
                            align_items: AlignItems::Center,
                            padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)),
                            border: UiRect::bottom(Val::Px(1.0)),
                            ..default()
                        },
                        BorderColor::all(crate::ui::theme::Sheet::EDGE),
                    ))
                    .with_children(|header| {
                        header.spawn((
                            Text::new("SHAKEDOWN - CHIEF MARLOW"),
                            TutorialTitleText,
                            TextFont { font_size: FontSize::Px(ThemeFonts::TINY), ..default() },
                            TextColor(crate::ui::theme::Sheet::TITLE),
                        ));
                        header.spawn((
                            Text::new(format!("1 / {}", STEPS.len())),
                            TextFont { font_size: FontSize::Px(ThemeFonts::CAPTION), ..default() },
                            TextColor(ThemeColors::TEXT_MUTED),
                            TutorialProgressText,
                        ));
                    });

                    // Instruction/lesson line for the current step.
                    card.spawn((
                        Text::new(crate::narrative::marlow::tutorial_line(0, true)),
                        TextFont { font_size: FontSize::Px(13.5), ..default() },
                        TextColor(ThemeColors::TEXT_PRIMARY),
                        Node { margin: UiRect::axes(Val::Px(12.0), Val::Px(10.0)), ..default() },
                        TutorialBodyText,
                    ));

                    // Footer prompt — continue hint (info steps) + dismiss hint.
                    // Updated per step; Semicolon dismisses (not ESC, which pauses).
                    card.spawn((
                        Text::new("[;] skip the shakedown"),
                        TextFont { font_size: FontSize::Px(ThemeFonts::TINY), ..default() },
                        TextColor(crate::ui::theme::Sheet::LABEL),
                        Node { padding: UiRect::axes(Val::Px(10.0), Val::Px(5.0)), border: UiRect::top(Val::Px(1.0)), ..default() },
                        BorderColor::all(crate::ui::theme::Sheet::RULE),
                        TutorialFooterText,
                    ));
                });
        });
}

/// Spawns the lone training raider once the player reaches the scan step. Weak
/// faction (Recursive Kingdom), off-screen but inside radar range, so the player has
/// to ping to find it and fly out to engage.
fn spawn_tutorial_enemy(
    mut tutorial: ResMut<Tutorial>,
    mut commands: Commands,
    registry: Res<ModuleRegistry>,
    asset_server: Res<AssetServer>,
    ship_q: Query<&Transform, With<Ship>>,
    mut notifications: MessageWriter<ShowNotification>,
) {
    if !tutorial.active
        || tutorial.enemy_spawned
        || tutorial.current().map(|s| s.advance) != Some(Advance::Scan)
    {
        return;
    }
    let Ok(player_tf) = ship_q.single() else {
        return;
    };
    let spawn_pos = player_tf.translation.truncate() + ENEMY_SPAWN_OFFSET;

    let enemy = spawner::spawn_ai_ship(
        AiShipType::RecursiveKingdom,
        spawn_pos,
        &mut commands,
        &registry,
        &asset_server,
    );
    commands.entity(enemy).insert((TutorialEnemy, spawner::Hardened(TUTORIAL_ENEMY_TOUGHNESS)));
    tutorial.enemy = Some(enemy);
    tutorial.enemy_spawned = true;

    notifications.write(ShowNotification {
        message: "Sensors flag an unknown contact beyond visual range.".into(),
        notification_type: NotificationType::Warning,
        duration: 4.0,
    });
}

/// Clamps the training raider's weapon ranges to a short value so it holds
/// position near its spawn until the player flies out to it (its engage range
/// is derived from its longest weapon — see the const doc). Runs until it finds
/// the raider's weapons (spawned a frame or two after the root), then latches.
fn tame_tutorial_enemy(
    mut tutorial: ResMut<Tutorial>,
    children_q: Query<&Children>,
    mut weapon_q: Query<&mut Weapon>,
) {
    if tutorial.enemy_tamed {
        return;
    }
    let Some(enemy) = tutorial.enemy else {
        return;
    };
    // Down to the turrets: its guns stand on those, not on the hull.
    let mut tamed_any = false;
    for child in children_q.iter_descendants(enemy) {
        if let Ok(mut weapon) = weapon_q.get_mut(child) {
            weapon.range = weapon.range.min(TUTORIAL_ENEMY_RANGE);
            tamed_any = true;
        }
    }
    if tamed_any {
        tutorial.enemy_tamed = true;
    }
}

/// Advances the tutorial when the player performs the current step's action (or
/// presses [Space] on an info step).
fn advance_tutorial(
    mut tutorial: ResMut<Tutorial>,
    state: Res<State<GameState>>,
    build_state: Res<State<BuildState>>,
    station_tabs: Query<&crate::components::DockTabState>,
    contacts: Option<Res<crate::diplomacy::contacts::Contacts>>,
    keyboard: Res<ButtonInput<KeyCode>>,
    enemies: Query<(), With<TutorialEnemy>>,
    wreck_q: Query<(), With<AiShipWreck>>,
    eva_q: Query<(), With<EvaSalvaging>>,
    see_inside: Res<crate::vfx::ship_roof::SeeInside>,
    aim_lock: Res<crate::combat::targeting::AimLock>,
    selection: Res<crate::combat::targeting::TargetSelection>,
    mut notifications: MessageWriter<ShowNotification>,
) {
    if !tutorial.active {
        return;
    }

    // If streaming or cleanup removed the lesson target, do not ask the
    // player to lock or salvage an entity that no longer exists.
    if tutorial.combat_target().is_some_and(|id| !enemies.contains(id)) {
        tutorial.step = STEPS.iter().position(|s| s.advance == Advance::Dock).unwrap();
        notifications.write(ShowNotification {
            message: "Contact lost. Dock at a station to continue training.".into(),
            notification_type: NotificationType::Info, duration: 4.0,
        });
    }

    // Docking early is a valid way out of a missed combat encounter.
    if *state.get() == GameState::StationDocked
        && matches!(tutorial.pending(), Some(Advance::Scan | Advance::Lock | Advance::Kill | Advance::Salvage))
    {
        tutorial.step = STEPS.iter().position(|s| s.advance == Advance::Dock).unwrap();
    }

    // Semicolon dismisses training at any point (avoids ESC, which pauses).
    // Any raider already spawned is left in place as a normal contact.
    if keyboard.just_pressed(KeyCode::Semicolon) {
        tutorial.active = false;
        notifications.write(ShowNotification {
            message: "Shakedown skipped.".into(),
            notification_type: NotificationType::Info,
            duration: 2.5,
        });
        return;
    }

    let Some(step) = tutorial.current() else {
        return;
    };
    let in_space = *state.get() == GameState::Exploring;
    if step.advance == Advance::Lock && tutorial.enemy.is_some_and(|e| wreck_q.contains(e)) {
        tutorial.step += 2;
        return;
    }
    let completed = match step.advance {
        Advance::Launch => in_space, // launched from the station into open space
        Advance::Continue => keyboard.just_pressed(KeyCode::Space),
        Advance::Thrust => {
            in_space && (keyboard.pressed(KeyCode::KeyW) || keyboard.pressed(KeyCode::ArrowUp))
        }
        Advance::Inside => {
            if see_inside.on {
                tutorial.looked_inside = true;
            }
            in_space && tutorial.looked_inside && !see_inside.on
        }
        Advance::Scan => in_space && keyboard.just_pressed(KeyCode::KeyZ),
        // Right-click locks the raider; `\` picking it as the target counts too.
        Advance::Lock => tutorial.enemy.is_some_and(|e| aim_lock.ship == Some(e) || selection.target == Some(e)),
        // The raider has been reduced to a wreck (Wreck/AiShipWreck attached in
        // place by ai_ship::wreck::ai_ship_death_system).
        Advance::Kill => tutorial.enemy.is_some_and(|e| wreck_q.get(e).is_ok()),
        // A salvage detail is out (F dispatched idle crew — see eva_salvage).
        Advance::Salvage => !eva_q.is_empty(),
        // A station berth, not a settlement: the steps after this one open
        // the shipyard, the bounty board and the crew roster, and only a
        // station has those. Settling for an outpost colony left training on
        // a lesson about a shipyard the player had no way to open.
        Advance::Dock => *state.get() == GameState::StationDocked,
        // Station-side lessons: opened the shipyard / bounty board / crew menu.
        Advance::Build => *build_state.get() != BuildState::Inactive,
        // The services window is up and turned to the Comm directory: where
        // the story's work is taken (diplomacy::dock_tabs).
        Advance::Comm => station_tabs.iter().any(|t| t.tab == crate::components::DockTab::Comm),
        Advance::Crew => {
            *state.get() == GameState::StationDocked && keyboard.just_pressed(KeyCode::KeyC)
        }
    };

    if !completed {
        return;
    }

    let marlow = contacts.is_some_and(|c| crate::narrative::marlow::aboard(&c));
    tutorial.step += 1;
    if tutorial.step >= STEPS.len() {
        tutorial.active = false;
        notifications.write(ShowNotification {
            message: if marlow { "Shakedown done. Marlow is back on deck." } else { "Shakedown done." }.into(),
            notification_type: NotificationType::Success,
            duration: 6.0,
        });
    }
}

/// Keeps the card's text and visibility in sync with the tutorial state. Only
/// shown while docked at the home station or out exploring — never over menus,
/// the pause screen, or the game-over screen.
fn update_tutorial_card(
    tutorial: Res<Tutorial>,
    state: Res<State<GameState>>,
    docking: Option<Res<crate::world::docking::Docking>>,
    board: Query<(), With<crate::contracts::ui::MissionBoardPanel>>,
    mut root_q: Query<(&mut Visibility, &mut Node), With<TutorialRoot>>,
    services: Query<(), With<crate::components::DockingOverlay>>,
    contacts: Option<Res<crate::diplomacy::contacts::Contacts>>,
    mut title_q: Query<&mut Text, (With<TutorialTitleText>, Without<TutorialBodyText>, Without<TutorialProgressText>, Without<TutorialFooterText>)>,
    mut body_q: Query<&mut Text, (With<TutorialBodyText>, Without<TutorialProgressText>, Without<TutorialFooterText>)>,
    mut prog_q: Query<&mut Text, (With<TutorialProgressText>, Without<TutorialBodyText>, Without<TutorialFooterText>)>,
    mut foot_q: Query<&mut Text, (With<TutorialFooterText>, Without<TutorialBodyText>, Without<TutorialProgressText>)>,
) {
    let showing = tutorial.active && board.is_empty()
        && !docking.is_some_and(|d| d.busy())
        && matches!(*state.get(), GameState::StationDocked | GameState::Exploring)
        && tutorial.current().is_some();

    if let Ok((mut vis, mut node)) = root_q.single_mut() {
        *vis = if showing { Visibility::Inherited } else { Visibility::Hidden };
        // The station's services sheet takes the right of the screen, and the
        // lesson that opens it (the Comm directory) still has to be read with
        // it up: the card moves into what's left.
        let right = if services.is_empty() { Val::Px(0.0) } else { Val::Px(SERVICES_SHEET) };
        if node.right != right {
            node.right = right;
        }
    }
    let Some(step) = tutorial.current().filter(|_| showing) else {
        return;
    };

    // Marlow's voice while he's aboard; the ship's own if he has died on
    // the way. In the first frames of a run, before the crew are in their
    // bunks, it is his: he is about to be.
    let marlow = contacts.map_or(true, |c| c.story.marlow != crate::narrative::story::MarlowFate::Dead);
    let words = crate::narrative::marlow::tutorial_line(tutorial.step, marlow);
    if let Ok(mut body) = body_q.single_mut() {
        if body.0.as_str() != words {
            body.0 = words.to_string();
        }
    }
    if let Ok(mut title) = title_q.single_mut() {
        let want = format!("SHAKEDOWN - {}", crate::narrative::marlow::kicker(marlow));
        if title.0 != want {
            title.0 = want;
        }
    }
    if let Ok(mut prog) = prog_q.single_mut() {
        let text = format!("{} / {}", tutorial.step + 1, STEPS.len());
        if prog.0.as_str() != text {
            prog.0 = text;
        }
    }
    if let Ok(mut foot) = foot_q.single_mut() {
        let text = if step.advance == Advance::Continue {
            "[Space] continue      [;] skip the shakedown"
        } else {
            "[;] skip the shakedown"
        };
        if foot.0.as_str() != text {
            foot.0 = text.to_string();
        }
    }
}

#[cfg(test)]
mod dock_step_tests {
    use super::*;
    use bevy::state::app::StatesPlugin;

    fn dock_step() -> usize {
        STEPS.iter().position(|s| s.advance == Advance::Dock).unwrap()
    }

    fn app_berthed_in(state: GameState) -> App {
        let mut app = App::new();
        app.add_plugins(StatesPlugin);
        app.insert_state(state);
        app.init_state::<BuildState>();
        app.init_resource::<ButtonInput<KeyCode>>();
        app.init_resource::<crate::vfx::ship_roof::SeeInside>();
        app.init_resource::<crate::combat::targeting::AimLock>();
        app.init_resource::<crate::combat::targeting::TargetSelection>();
        app.add_message::<ShowNotification>();
        app.insert_resource(Tutorial { active: true, step: dock_step(), ..default() });
        app.add_systems(Update, advance_tutorial);
        app
    }

    #[test]
    fn missing_practice_target_offers_docking_instead_of_an_impossible_lock() {
        let mut app = app_berthed_in(GameState::Exploring);
        let id = app.world_mut().spawn(TutorialEnemy).id();
        {
            let mut lesson = app.world_mut().resource_mut::<Tutorial>();
            lesson.step = STEPS.iter().position(|s| s.advance == Advance::Lock).unwrap();
            lesson.enemy = Some(id);
        }
        app.update();
        assert_eq!(app.world().resource::<Tutorial>().pending(), Some(Advance::Lock));
        app.world_mut().despawn(id);
        app.update();
        assert_eq!(app.world().resource::<Tutorial>().pending(), Some(Advance::Dock));
    }

    #[test]
    fn jumping_away_releases_the_training_objective() {
        use crate::celestial::events::WarpJumpCompleted;
        let mut app = app_berthed_in(GameState::Exploring);
        app.add_message::<WarpJumpCompleted>();
        app.add_systems(Update, finish_on_departure);
        app.world_mut().write_message(WarpJumpCompleted { system_id: Some(1) });
        app.update();
        assert_eq!(app.world().resource::<Tutorial>().pending(), None);
    }

    /// "Fly back to your home station" is answered by a station berth.
    #[test]
    fn docking_at_a_station_completes_the_step() {
        let mut app = app_berthed_in(GameState::StationDocked);
        app.update();
        assert_eq!(app.world().resource::<Tutorial>().step, dock_step() + 1);
    }

    /// The lesson on taking work is the Comm directory, where the story's
    /// work is, and it is learned by turning to that tab.
    #[test]
    fn the_comm_lesson_is_learned_on_the_comm_tab() {
        use crate::components::{DockTab, DockTabState};
        let comm = STEPS.iter().position(|s| s.advance == Advance::Comm).expect("training never teaches the Comm");
        for marlow in [true, false] {
            let words = crate::narrative::marlow::tutorial_line(comm, marlow);
            assert!(words.contains("[U]") && words.contains("Comm"), "{words}");
            assert!((0..STEPS.len()).all(|i| !crate::narrative::marlow::tutorial_line(i, marlow).contains("[J]")), "training still sends you to the old job board");
        }
        let mut app = app_berthed_in(GameState::StationDocked);
        app.world_mut().resource_mut::<Tutorial>().step = comm;
        let window = app.world_mut().spawn(DockTabState { tab: DockTab::Market, tabs: true, contact: 0, item: 0 }).id();
        app.update();
        assert_eq!(app.world().resource::<Tutorial>().step, comm, "the market isn't the Comm");
        app.world_mut().get_mut::<DockTabState>(window).unwrap().tab = DockTab::Comm;
        app.update();
        assert_eq!(app.world().resource::<Tutorial>().step, comm + 1);
    }

    /// An outpost colony is not a station: the next lessons open its
    /// shipyard, bounty board and crew roster, and a settlement has none.
    #[test]
    fn a_settlement_berth_does_not() {
        let mut app = app_berthed_in(GameState::Docked);
        app.update();
        assert_eq!(app.world().resource::<Tutorial>().step, dock_step());
    }
}

#[cfg(test)]
mod first_fight_tests {
    use super::*;
    use crate::combat::gun_design::{GunDesign, GunDesignPart};

    /// How many built guns a ship has, and what they do a second with every
    /// round on target.
    fn guns(path: &str) -> (usize, f32) {
        let design = crate::building::blueprint::load_design_file(path).unwrap();
        let mut turrets: std::collections::HashMap<IVec2, Vec<GunDesignPart>> = Default::default();
        for m in &design.modules {
            if let Some(ring) = m.extras.as_ref().and_then(|e| e.turret) {
                turrets.entry(ring).or_default().push(GunDesignPart { module_type: m.module_type, offset: m.grid_pos, rotation: m.rotation, turret: false });
            }
        }
        let each: Vec<f32> = turrets
            .into_values()
            .filter_map(|parts| GunDesign { name: String::new(), description: String::new(), parts, shell: None, faction: None, point_defence: false }.assembled())
            .map(|g| g.stats.damage * crate::combat::gun_assembly::built_damage_scale() * g.stats.rpm / 60.0)
            .collect();
        (each.len(), each.iter().sum())
    }

    /// The first fight, in the ship you start with: long enough to be one,
    /// short enough to win. The raider and the starting ship are both data;
    /// change either and this says what it did to the lesson.
    #[test]
    fn the_training_raider_is_a_fight_for_the_starting_ship() {
        let raider = "designs/factions/recursive_kingdom.json";
        let design = crate::building::blueprint::load_design_file(raider).unwrap();
        let registry = crate::building::registry::build_registry();
        let blocks = design.hull_cells.iter().map(|c| c.material.health_multiplier() * 100.0).sum::<f32>()
            + design.modules.iter().map(|m| registry.get(m.module_type).health).sum::<f32>();
        let (count, yours) = guns("designs/starter.json");
        let (theirs, hits) = guns(raider);
        // A ship is done well before its last block: call it a third of them.
        let seconds = blocks * TUTORIAL_ENEMY_TOUGHNESS / 3.0 / yours;
        eprintln!("you: {count} guns, {yours:.0}/s; raider: {blocks:.0} health, {theirs} guns, {hits:.0}/s; {seconds:.0} s on target");
        if let Ok(other) = std::env::var("AFTERLIGHT_COMPARE_SHIP") {
            eprintln!("{other}: {:?}", guns(&other));
        }
        assert_eq!(count, 4);
        assert!((8.0..45.0).contains(&seconds), "{seconds:.0} s of steady hits to beat it");
    }
}
