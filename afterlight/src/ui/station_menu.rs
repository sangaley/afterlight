//! What you can do at a berth, as a list you can click.
//!
//! Docking used to leave you looking at your ship with six key letters in a
//! corner, and everything they opened answered only to more keys. This is
//! the way in for someone who knows none of them: the station's menu, one
//! line for each thing with a word about what it's for, the key that does
//! the same beside it. And the windows behind it -- services, jobs, hiring --
//! take the mouse as well: a row is picked by clicking it, and what the keys
//! do stands along the bottom as buttons.
//!
//! The buttons press their key (ui::hud_action_button_press), so there is one
//! way each thing happens, whichever hand did it.

use bevy::prelude::*;
use bevy::ui::UiSystems;

use super::theme::{sheet_node, spawn_sheet_title, Sheet, ThemeColors, ThemeFonts};
use super::{DockingMenuSelection, HudActionButton, StationServicesRequested};
use crate::components::*;
use crate::states::{BuildState, GameState};

/// A line of the berth's menu.
pub(crate) struct Choice {
    name: &'static str,
    what: &'static str,
    key_disp: &'static str,
    does: Does,
}

#[derive(Clone, Copy)]
enum Does {
    Key(KeyCode),
    /// Open the services window on this tab.
    Tab(DockTab),
}

pub(crate) const CHOICES: [Choice; 7] = [
    Choice { name: "Services", what: "fuel, repairs, ammo, sell cargo", key_disp: "U", does: Does::Key(KeyCode::KeyU) },
    Choice { name: "Bar and comms", what: "news, rumours, calls", key_disp: "U, E", does: Does::Tab(DockTab::Bar) },
    Choice { name: "Jobs", what: "paid work from this station", key_disp: "J", does: Does::Key(KeyCode::KeyJ) },
    Choice { name: "Build", what: "add to your ship, or change it", key_disp: "B", does: Does::Key(KeyCode::KeyB) },
    Choice { name: "Hire crew", what: "new hands for empty bunks", key_disp: "H", does: Does::Key(KeyCode::KeyH) },
    Choice { name: "Your crew", what: "who is aboard, and their posts", key_disp: "C", does: Does::Key(KeyCode::KeyC) },
    Choice { name: "Launch", what: "leave the station", key_disp: "Enter", does: Does::Key(KeyCode::Enter) },
];

/// The menu, and the station it was put up for.
#[derive(Component)]
pub(crate) struct StationMenu(Option<String>);

/// A menu line that opens the services window on a tab.
#[derive(Component, Clone, Copy)]
struct OpensTab(DockTab);

/// The tab the services window should come up on, once it's there.
#[derive(Resource, Default)]
struct OpenOnTab(Option<DockTab>);

/// A row of a list that is picked by clicking it, and which one it is.
#[derive(Component, Clone, Copy, Debug, PartialEq)]
pub enum PickRow {
    /// The job board's.
    Job(usize),
    /// The hiring board's.
    Hand(usize),
    /// The comm directory's.
    Contact(usize),
    /// The military market's.
    Signature(usize),
}

/// The services window's buttons, which change with the tab.
#[derive(Component)]
pub struct DockFooterButtons;

/// A button that presses a key: the word for what it does, then the key.
pub fn key_button(parent: &mut ChildSpawnerCommands, label: &str, key_disp: &str, key: KeyCode, color: Color) {
    parent
        .spawn((
            Node {
                padding: UiRect::axes(Val::Px(12.0), Val::Px(6.0)),
                column_gap: Val::Px(8.0),
                align_items: AlignItems::Baseline,
                border: UiRect::all(Val::Px(1.0)),
                flex_shrink: 0.0,
                ..default()
            },
            BackgroundColor(Color::NONE),
            BorderColor::all(Sheet::EDGE),
            Button,
            Interaction::default(),
            HudActionButton { key, modifier: None },
        ))
        .with_children(|b| {
            b.spawn((Text::new(label), TextFont { font_size: FontSize::Px(13.0), ..default() }, TextColor(color)));
            b.spawn((Text::new(key_disp), TextFont { font_size: FontSize::Px(ThemeFonts::TINY), ..default() }, TextColor(Sheet::LABEL)));
        });
}

/// A row of such buttons, for the foot of a window.
pub fn button_row() -> Node {
    Node { column_gap: Val::Px(8.0), row_gap: Val::Px(6.0), flex_wrap: FlexWrap::Wrap, align_items: AlignItems::Center, ..default() }
}

/// The menu is up whenever you're at the berth with nothing else open.
fn show_station_menu(
    mut commands: Commands,
    state: Res<State<GameState>>,
    build: Res<State<BuildState>>,
    menu: Query<(Entity, &StationMenu)>,
    services: Query<(), With<DockingOverlay>>,
    boards: (Option<Res<crate::contracts::MissionBoardOpen>>, Option<Res<crate::crew::hiring::HiringBoardOpen>>),
    port: (Option<Res<crate::resources::MarketEvents>>, Res<crate::world::home_base::SystemStations>, Query<&Transform, With<Ship>>),
) {
    let want = *state.get() == GameState::StationDocked
        && *build.get() == BuildState::Inactive
        && services.is_empty()
        && !boards.0.is_some_and(|b| b.0)
        && !boards.1.is_some_and(|b| b.0);
    if !want {
        for (e, _) in &menu {
            commands.entity(e).despawn();
        }
        return;
    }
    let (market, stations, ship) = port;
    let name = ship
        .single()
        .ok()
        .and_then(|t| stations.nearest_index(t.translation.truncate()))
        .map(crate::world::home_base::station_display_name)
        .or_else(|| market.and_then(|m| m.dock_terms.as_ref().map(|t| t.name.clone())));
    // Put up again if the name comes later: a loaded save is at its berth
    // before the station is.
    if menu.iter().any(|(_, m)| m.0 == name) {
        return;
    }
    for (e, _) in &menu {
        commands.entity(e).despawn();
    }
    let (mut node, bg, edge) = sheet_node(Some(372.0));
    node.position_type = PositionType::Absolute;
    node.left = Val::Px(Sheet::MARGIN);
    node.bottom = Val::Px(Sheet::MARGIN);
    commands.spawn((node, bg, edge, ZIndex(6), StationMenu(name.clone()))).with_children(|sheet| {
        spawn_sheet_title(sheet, &name.map_or("DOCKED".to_string(), |n| format!("DOCKED AT {}", n.to_uppercase())), "click one");
        for c in &CHOICES {
            let launch = matches!(c.does, Does::Key(KeyCode::Enter));
            let mut row = sheet.spawn((
                Node {
                    align_items: AlignItems::Center,
                    column_gap: Val::Px(8.0),
                    padding: UiRect::axes(Val::Px(10.0), Val::Px(6.0)),
                    border: UiRect::top(Val::Px(if launch { 1.0 } else { 0.0 })),
                    ..default()
                },
                BackgroundColor(Color::NONE),
                BorderColor::all(Sheet::RULE),
                Button,
                Interaction::default(),
            ));
            match c.does {
                Does::Key(key) => row.insert(HudActionButton { key, modifier: None }),
                Does::Tab(tab) => row.insert(OpensTab(tab)),
            };
            row.with_children(|r| {
                let text = |words: &str, size: f32, color: Color| (Text::new(words), TextFont { font_size: FontSize::Px(size), ..default() }, TextColor(color), TextLayout::no_wrap());
                r.spawn((text(c.name, ThemeFonts::BODY, if launch { Sheet::PICKED } else { ThemeColors::TEXT_PRIMARY }), Node { width: Val::Px(116.0), flex_shrink: 0.0, ..default() }));
                r.spawn((text(c.what, ThemeFonts::CAPTION, ThemeColors::TEXT_SECONDARY), Node { flex_grow: 1.0, ..default() }));
                r.spawn(text(c.key_disp, ThemeFonts::CAPTION, Sheet::LABEL));
            });
        }
    });
}

/// "Bar and comms": the services window, brought up on that tab.
fn open_a_tab(
    mut pressed: Query<(&Interaction, &OpensTab, &mut BackgroundColor), Changed<Interaction>>,
    mut requested: ResMut<StationServicesRequested>,
    mut open_on: ResMut<OpenOnTab>,
) {
    for (interaction, tab, mut bg) in &mut pressed {
        bg.0 = if *interaction == Interaction::None { Color::NONE } else { super::theme::button_color_for_interaction(interaction) };
        if *interaction == Interaction::Pressed {
            requested.0 = true;
            open_on.0 = Some(tab.0);
        }
    }
}

fn come_up_on_tab(mut open_on: ResMut<OpenOnTab>, mut windows: Query<&mut DockTabState, With<DockingOverlay>>) {
    let Some(tab) = open_on.0 else { return };
    if let Ok(mut state) = windows.single_mut() {
        state.tab = tab;
        open_on.0 = None;
    }
}

/// Clicks on rows and tabs, before anything in Update reads what is picked:
/// some of these lists are drawn anew every frame.
#[allow(clippy::type_complexity)]
fn click_rows(
    rows: Query<(&Interaction, &PickRow), Changed<Interaction>>,
    cards: Query<(&Interaction, &DockingRowCard), Changed<Interaction>>,
    tabs: Query<(&Interaction, &DockTabButton), Changed<Interaction>>,
    mut window: Query<(&mut DockTabState, &mut DockingMenuSelection), With<DockingOverlay>>,
    mut job: Option<ResMut<crate::contracts::ui::MissionBoardSelection>>,
    mut hand: Option<ResMut<crate::crew::hiring::HiringSelection>>,
    boards_shut: (Option<Res<crate::contracts::MissionBoardOpen>>, Option<Res<crate::crew::hiring::HiringBoardOpen>>),
) {
    for (_, row) in rows.iter().filter(|(i, _)| **i == Interaction::Pressed) {
        match *row {
            PickRow::Job(i) => {
                if let Some(s) = job.as_mut() {
                    s.index = i;
                }
            }
            PickRow::Hand(i) => {
                if let Some(s) = hand.as_mut() {
                    s.0 = i;
                }
            }
            PickRow::Contact(i) => {
                if let Ok((mut s, _)) = window.single_mut() {
                    s.contact = i;
                }
            }
            PickRow::Signature(i) => {
                if let Ok((mut s, _)) = window.single_mut() {
                    s.item = i;
                }
            }
        }
    }
    // Under a board, the services window isn't listening.
    if !super::no_board_open(boards_shut.0, boards_shut.1) {
        return;
    }
    let Ok((mut state, mut selection)) = window.single_mut() else { return };
    for (_, card) in cards.iter().filter(|(i, _)| **i == Interaction::Pressed) {
        if selection.0 != card.0 {
            selection.0 = card.0;
            selection.1 = 0;
        }
    }
    for (_, tab) in tabs.iter().filter(|(i, _)| **i == Interaction::Pressed) {
        if state.tab != tab.0 {
            state.tab = tab.0;
        }
    }
}

/// What can be done in the open tab, along the foot of the services window.
#[allow(clippy::type_complexity)]
fn footer_buttons(
    mut commands: Commands,
    state: Res<State<GameState>>,
    windows: Query<(Ref<DockTabState>, Ref<DockingMenuSelection>), With<DockingOverlay>>,
    foot: Query<Entity, With<DockFooterButtons>>,
) {
    let Ok((tab, selection)) = windows.single() else { return };
    if !tab.is_changed() && !selection.is_changed() {
        return;
    }
    let Ok(foot) = foot.single() else { return };
    // A berth's window is closed; a starport's or a settlement's IS the berth.
    let leave = if *state.get() == GameState::StationDocked { "Close" } else { "Undock" };
    commands.entity(foot).despawn_related::<Children>();
    commands.entity(foot).with_children(|p| {
        let bright = ThemeColors::TEXT_PRIMARY;
        match tab.tab {
            DockTab::Market => {
                let word = match selection.0 {
                    5 => "Sell",
                    9 => "Undock",
                    _ => "Buy",
                };
                key_button(p, word, "Enter", KeyCode::Enter, Sheet::PICKED);
                if matches!(selection.0, 5 | 7) {
                    key_button(p, "< Other goods", "Left", KeyCode::ArrowLeft, bright);
                    key_button(p, "Other goods >", "Right", KeyCode::ArrowRight, bright);
                }
            }
            DockTab::Military => key_button(p, "Buy", "Enter", KeyCode::Enter, Sheet::PICKED),
            DockTab::Comm => key_button(p, "Talk", "Enter", KeyCode::Enter, Sheet::PICKED),
            DockTab::Bar => {}
        }
        key_button(p, leave, "Esc", KeyCode::Escape, bright);
    });
}

pub struct StationMenuPlugin;

impl Plugin for StationMenuPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<OpenOnTab>()
            .add_systems(PreUpdate, (click_rows, open_a_tab).after(UiSystems::Focus))
            .add_systems(
                Update,
                (come_up_on_tab.before(crate::diplomacy::dock_tabs::refresh_dock_tabs), footer_buttons)
                    .chain()
                    .run_if(in_state(GameState::StationDocked).or_else(in_state(GameState::Docked))),
            )
            .add_systems(Update, show_station_menu);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn app() -> App {
        let mut app = App::new();
        app.add_plugins((MinimalPlugins, bevy::state::app::StatesPlugin));
        app.insert_state(GameState::StationDocked);
        app.insert_state(BuildState::Inactive);
        app.init_resource::<crate::world::home_base::SystemStations>()
            .init_resource::<StationServicesRequested>()
            .init_resource::<OpenOnTab>()
            .insert_resource(crate::contracts::MissionBoardOpen(false))
            .insert_resource(crate::crew::hiring::HiringBoardOpen(false))
            .init_resource::<crate::crew::hiring::HiringSelection>();
        app.add_systems(PreUpdate, (click_rows, open_a_tab));
        app.add_systems(Update, (show_station_menu, come_up_on_tab, footer_buttons).chain());
        app
    }

    fn up(app: &mut App) -> bool {
        app.world_mut().query::<&StationMenu>().iter(app.world()).count() == 1
    }

    fn window(app: &mut App) -> Entity {
        let e = app
            .world_mut()
            .spawn((DockingOverlay, DockingMenuSelection(0, 0), DockTabState { tab: DockTab::Market, tabs: true, contact: 0, item: 0 }))
            .id();
        app.world_mut().spawn((Node::default(), DockFooterButtons, ChildOf(e)));
        e
    }

    fn words(app: &mut App) -> Vec<String> {
        app.world_mut().query::<&Text>().iter(app.world()).map(|t| t.0.clone()).collect()
    }

    /// Up at the berth, out of the way of whatever it opened, back after.
    #[test]
    fn the_menu_is_up_when_nothing_else_is() {
        let mut app = app();
        app.update();
        assert!(up(&mut app));
        app.world_mut().resource_mut::<crate::contracts::MissionBoardOpen>().0 = true;
        app.update();
        assert!(!up(&mut app));
        app.world_mut().resource_mut::<crate::contracts::MissionBoardOpen>().0 = false;
        app.update();
        assert!(up(&mut app));
        app.world_mut().resource_mut::<NextState<BuildState>>().set(BuildState::Placing);
        app.update();
        assert!(!up(&mut app), "over the builder");
        app.world_mut().resource_mut::<NextState<BuildState>>().set(BuildState::Inactive);
        app.world_mut().resource_mut::<NextState<GameState>>().set(GameState::Exploring);
        app.update();
        assert!(!up(&mut app), "still there in flight");
    }

    /// Every line of it can be clicked, and does something.
    #[test]
    fn every_line_is_a_button() {
        let mut app = app();
        app.update();
        let keys = app.world_mut().query_filtered::<(), (With<Button>, With<HudActionButton>)>().iter(app.world()).count();
        let tabs = app.world_mut().query_filtered::<(), (With<Button>, With<OpensTab>)>().iter(app.world()).count();
        assert_eq!(keys + tabs, CHOICES.len());
    }

    /// The bar has no key of its own: the line opens the window on it.
    #[test]
    fn bar_and_comms_opens_the_window_on_the_bar() {
        let mut app = app();
        app.update();
        let line = app.world_mut().query_filtered::<Entity, With<OpensTab>>().single(app.world()).unwrap();
        *app.world_mut().get_mut::<Interaction>(line).unwrap() = Interaction::Pressed;
        app.update();
        assert!(app.world().resource::<StationServicesRequested>().0);
        let w = window(&mut app);
        app.update();
        assert_eq!(app.world().get::<DockTabState>(w).unwrap().tab, DockTab::Bar);
    }

    /// Clicking a tab, a service, a hand for hire picks it.
    #[test]
    fn clicks_pick() {
        let mut app = app();
        let w = window(&mut app);
        app.world_mut().spawn((Interaction::Pressed, DockingRowCard(5)));
        app.world_mut().spawn((Interaction::Pressed, PickRow::Hand(2)));
        app.world_mut().spawn((Interaction::Hovered, DockingRowCard(3)));
        app.update();
        assert_eq!(app.world().get::<DockingMenuSelection>(w).unwrap().0, 5);
        assert_eq!(app.world().resource::<crate::crew::hiring::HiringSelection>().0, 2);
        // Selling: the buttons say so, and offer the other goods.
        let said = words(&mut app);
        assert!(said.iter().any(|t| t == "Sell") && said.iter().any(|t| t == "Other goods >"), "{said:?}");
        assert!(said.iter().any(|t| t == "Close"), "{said:?}");
        app.world_mut().spawn((Interaction::Pressed, DockTabButton(DockTab::Comm)));
        app.update();
        assert_eq!(app.world().get::<DockTabState>(w).unwrap().tab, DockTab::Comm);
        assert!(words(&mut app).iter().any(|t| t == "Talk"));
    }

    /// A click through a board on top doesn't buy from the window beneath.
    #[test]
    fn a_board_on_top_keeps_the_clicks() {
        let mut app = app();
        let w = window(&mut app);
        app.world_mut().resource_mut::<crate::contracts::MissionBoardOpen>().0 = true;
        app.world_mut().spawn((Interaction::Pressed, DockingRowCard(5)));
        app.update();
        assert_eq!(app.world().get::<DockingMenuSelection>(w).unwrap().0, 0);
    }
}
