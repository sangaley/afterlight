//! The station window's Bar and Comm directory tabs (ui::spawn_docking_menu
//! builds the window and its Market).
//!
//! - **Bar:** one to three people with something to say, and what they say is
//!   true: drawn from what the simulation is doing right now -- a battle
//!   group nearby, a convoy running through, a border slipping, a hunter
//!   wing someone put on you.
//! - **Comm directory:** the contacts at this starport (contacts.rs): pick one,
//!   talk, and they get to know you -- and offer you work (jobs.rs), which A
//!   takes. The contact who holds the Summit Record's current step offers it
//!   two ways, 1 for the deal and 2 for force (narrative::summit).

use bevy::prelude::*;
use rand::{seq::SliceRandom, Rng, SeedableRng};

use super::contacts::{self, Contacts};
use super::jobs::{self, JobStatus, Jobs};
use super::signatures;
use super::FactionStanding;
use crate::ai_ship::components::{faction_display_name, AiShipType, SimBehavior, WorldSimulation};
use crate::ai_ship::fleet::{FleetKind, Mission};
use crate::celestial::resources::{GalaxyMap, SystemDiscovery, SystemStreamingManager};
use crate::celestial::territory::{border_factions, BorderWar};
use crate::components::*;
use crate::resources::MarketEvents;
use crate::narrative::summit;
use crate::ui::station_menu::{button_row, key_button, PickRow};
use crate::ui::theme::{ThemeColors, ThemeFonts};

/// Q / E switch tabs; in the Comm directory Up / Down pick a contact, Enter
/// talks to them (and asks for work), A takes the work they offer, and 1 / 2
/// take the story's step the deal way or by force.
#[allow(clippy::too_many_arguments)]
pub fn dock_tab_keys(
    keyboard: Res<ButtonInput<KeyCode>>,
    mut windows: Query<&mut DockTabState, With<DockingOverlay>>,
    market: Res<MarketEvents>,
    galaxy: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    mut contacts: ResMut<Contacts>,
    mut work: ResMut<Jobs>,
    world: (Res<WorldSimulation>, Res<BorderWar>),
    mut inventory: ResMut<crate::resources::Inventory>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
    mut currency: ResMut<crate::resources::Currency>,
    mut story: MessageWriter<jobs::SummitStepWon>,
    mut standing: ResMut<FactionStanding>,
) {
    let Ok(mut state) = windows.single_mut() else { return };
    if !state.tabs {
        return;
    }
    let owner = market.dock_terms.as_ref().and_then(|t| t.faction);
    let tabs = DockTab::at(owner.is_some());
    let i = tabs.iter().position(|t| *t == state.tab).unwrap_or(0);
    if keyboard.just_pressed(KeyCode::KeyE) {
        state.tab = tabs[(i + 1) % tabs.len()];
    }
    if keyboard.just_pressed(KeyCode::KeyQ) {
        state.tab = tabs[(i + tabs.len() - 1) % tabs.len()];
    }
    if state.tab != DockTab::Comm {
        return;
    }
    let Some(system) = streaming.loaded_system else { return };
    // A free port has no people of its own, only a relay (contacts::comm_people).
    let relay = owner.is_none();
    let here = contacts::comm_people(&galaxy, &contacts, system, owner);
    if here.is_empty() {
        return;
    }
    if keyboard.just_pressed(KeyCode::ArrowDown) {
        state.contact = (state.contact + 1) % here.len();
    }
    if keyboard.just_pressed(KeyCode::ArrowUp) {
        state.contact = (state.contact + here.len() - 1) % here.len();
    }
    // Only when it has to: writing it every frame marked the window changed
    // every frame, which redrew this tab every frame.
    if state.contact >= here.len() {
        state.contact = here.len() - 1;
    }
    let def = here[state.contact];
    if keyboard.just_pressed(KeyCode::Enter) {
        contacts.talk(def);
        let abbess = def.id == summit::ABBESS;
        // Meeting the Abbess opens the chain: at her desk, or over a relay
        // if she has no desk left.
        if abbess && !contacts.summit.commissioned && summit::commission_here(relay, &galaxy) {
            contacts.summit.commissioned = true;
            contacts.summit.hailed = true;
            info!("SUMMIT commissioned by the Abbess{}", if relay { " (over a relay)" } else { "" });
        }
        // Shut out by whoever holds the piece you're after: she speaks for you.
        if abbess {
            if let Some(faction) = summit::speak_for(&contacts.summit, &mut standing) {
                info!("SUMMIT the Abbess spoke for you to {faction:?}");
                notes.write(crate::events::ShowNotification {
                    message: summit::data().spoken_for.clone(),
                    notification_type: crate::events::NotificationType::Success,
                    duration: 8.0,
                });
            }
        }
        // Until she has asked for the pieces she has nothing else to ask:
        // an ordinary survey job offered over the relay, before the story
        // had begun, read as the mission and wasn't.
        let not_yet = abbess && !contacts.summit.commissioned;
        if work.of(&def.id).is_none() && !not_yet {
            let (sim, war) = (&world.0, &world.1);
            // Her first jobs are written from her own house, wherever you
            // happen to be calling from.
            let errand = (abbess && summit::errands_open(&contacts))
                .then(|| summit::capital_of(&galaxy, AiShipType::TheSilence).map_or(system, |(id, _)| id))
                .map(|home| jobs::errand_offer(contacts.story.errands, &jobs::World { sim, galaxy: &galaxy, war, here: home }, &mut rand::thread_rng()));
            let at = jobs::World { sim, galaxy: &galaxy, war, here: system };
            let offered = match errand {
                Some(job) => {
                    contacts.story.errands_given = contacts.story.errands + 1;
                    Some(job)
                }
                // Ordinary work, with a word about the story or the dark
                // when there is one to be said (diplomacy::talk).
                None => jobs::offer_for(def, contacts.relationship(&def.id), &at, &mut rand::thread_rng()).map(|mut job| {
                    let scene = super::talk::Scene::at(&contacts, &galaxy, Some(system));
                    if let Some(more) = super::talk::aside(&job.kind, &scene) {
                        job.brief = format!("{} {more}", job.brief);
                    }
                    job
                }),
            };
            if let Some(job) = offered {
                info!("JOB offered by {}: {} ({} cr) - {}", def.name, job.title, job.reward, job.brief);
                work.push(job);
            }
        }
        // Change-detection on the state is what redraws the panel.
        state.set_changed();
    }
    let way = if keyboard.just_pressed(KeyCode::Digit1) {
        Some(false)
    } else if keyboard.just_pressed(KeyCode::Digit2) {
        Some(true)
    } else {
        None
    };
    if let (Some(forced), Some(step)) = (way, contacts.summit.current().filter(|_| contacts.summit.holds_current(def))) {
        let (sim, war) = (&world.0, &world.1);
        let at = jobs::World { sim, galaxy: &galaxy, war, here: system };
        let (message, kind) = match jobs::story_offer(step, forced, def, &at, &mut rand::thread_rng()) {
            jobs::StoryOffer::Pay(price) if currency.credits >= price => {
                currency.credits -= price;
                story.write(jobs::SummitStepWon(jobs::StoryMark { step, forced }));
                (format!("Paid {price} credits."), crate::events::NotificationType::Info)
            }
            jobs::StoryOffer::Pay(price) => (format!("That takes {price} credits. You have {}.", currency.credits), crate::events::NotificationType::Warning),
            jobs::StoryOffer::Work(job) => {
                let title = job.title.clone();
                info!("SUMMIT step {step} taken ({}): {} - {}", if forced { "force" } else { "deal" }, job.title, job.brief);
                match work.begin_story(job, |item, count| inventory.add_item(item, count)) {
                    Ok(()) => (format!("Taken: {title}"), crate::events::NotificationType::Info),
                    Err(why) => (why.to_string(), crate::events::NotificationType::Warning),
                }
            }
        };
        notes.write(crate::events::ShowNotification { message, notification_type: kind, duration: 4.0 });
        state.set_changed();
    }
    if keyboard.just_pressed(KeyCode::KeyA) && work.of(&def.id).is_some_and(|j| j.status == JobStatus::Offered) {
        let taken = work.accept(&def.id, |item, count| inventory.add_item(item, count));
        info!("JOB accept from {}: {:?} ({} in hand)", def.name, taken, work.active().count());
        let (message, kind) = match taken {
            Ok(()) => (format!("Job taken: {}", work.of(&def.id).map_or("", |j| j.title.as_str())), crate::events::NotificationType::Info),
            Err(why) => (why.to_string(), crate::events::NotificationType::Warning),
        };
        notes.write(crate::events::ShowNotification { message, notification_type: kind, duration: 3.5 });
        state.set_changed();
    }
}

/// A starport where someone the story wants is in the Comm directory opens
/// on that tab, with them picked: dock, and Enter talks. (It opened on the
/// market, and the way to the Abbess was E, E, E, then finding her.)
pub fn open_on_the_story(
    mut windows: Query<&mut DockTabState, (With<DockingOverlay>, Added<DockTabState>)>,
    market: Res<MarketEvents>,
    galaxy: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    contacts: Res<Contacts>,
) {
    let Ok(mut state) = windows.single_mut() else { return };
    // Only a faction's starport: at a free port the window is for services.
    let Some(owner) = market.dock_terms.as_ref().and_then(|t| t.faction) else { return };
    let Some(system) = streaming.loaded_system else { return };
    let here = contacts::comm_people(&galaxy, &contacts, system, Some(owner));
    if let Some(i) = here.iter().position(|c| summit::wanted(&contacts, c)) {
        info!("DOCK: opened on the Comm directory, {} picked", here[i].name);
        state.tab = DockTab::Comm;
        state.contact = i;
    }
}

/// The window's cargo list: drawn when the window opens and whenever the hold
/// changes while you're docked.
pub fn refresh_dock_hold(
    mut commands: Commands,
    lists: Query<Entity, Added<DockHoldList>>,
    all_lists: Query<Entity, With<DockHoldList>>,
    inventory: Res<crate::resources::Inventory>,
) {
    let targets: Vec<Entity> = if inventory.is_changed() { all_lists.iter().collect() } else { lists.iter().collect() };
    for list in targets {
        commands.entity(list).despawn_related::<Children>();
        let mut items: Vec<_> = inventory.items.iter().collect();
        items.sort_by_key(|(item, _)| item.name());
        fill(&mut commands, list, 3.0, |l| {
            if items.is_empty() {
                l.spawn(line("Empty", ThemeFonts::BODY_SMALL, ThemeColors::TEXT_MUTED));
            }
            for (item, n) in items {
                l.spawn(line(format!("{} x{n}", item.name()), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_SECONDARY));
            }
        });
    }
}

/// Offers you didn't take lapse when you undock.
pub fn lapse_offers(mut work: ResMut<Jobs>) {
    work.drop_offers();
}

/// Redraw the tabs when the window opens or its state changes: which panel
/// shows, which tab button is lit, the key hints, and the Bar and Comm
/// directory's contents.
#[allow(clippy::too_many_arguments)]
pub fn refresh_dock_tabs(
    mut commands: Commands,
    windows: Query<Ref<DockTabState>, With<DockingOverlay>>,
    mut panels: Query<(Entity, &DockTabPanel, &mut Node, Option<&mut ScrollPosition>)>,
    mut buttons: Query<(&DockTabButton, &mut BackgroundColor, &mut BorderColor, &Children)>,
    mut button_text: Query<&mut TextColor>,
    mut footer: Query<&mut Text, With<DockFooterHint>>,
    world: (Res<WorldSimulation>, Res<GalaxyMap>, Res<BorderWar>, Res<FactionStanding>, Res<SystemStreamingManager>, Res<Time>),
    market: Res<MarketEvents>,
    contacts: Res<Contacts>,
    work: Res<Jobs>,
) {
    let Ok(state) = windows.single() else { return };
    // A story step paid for at the counter is settled a system later
    // (summit::advance), so a change to Contacts redraws too.
    if !state.is_changed() && !contacts.is_changed() {
        return;
    }
    let (sim, galaxy, war, standing, streaming, time) = world;
    for (entity, panel, mut node, scroll) in panels.iter_mut() {
        let show = panel.0 == state.tab;
        node.display = if show { Display::Flex } else { Display::None };
        if show && panel.0 != DockTab::Market {
            if state.is_changed() {
                if let Some(mut scroll) = scroll { scroll.0.y = 0.0; }
            }
            commands.entity(entity).despawn_related::<Children>();
            let owner = market.dock_terms.as_ref().and_then(|t| t.faction);
            match panel.0 {
                DockTab::Bar => fill_bar(&mut commands, entity, &sim, &galaxy, &war, &standing, &streaming, owner, time.elapsed_secs(), &market.stock, &contacts),
                DockTab::Comm => fill_comm(&mut commands, entity, &galaxy, &contacts, &work, &streaming, owner, state.contact),
                DockTab::Military => fill_military(&mut commands, entity, &galaxy, &standing, &contacts, &streaming, owner, state.item),
                DockTab::Market => {}
            }
        }
    }
    for (button, mut bg, mut border, children) in buttons.iter_mut() {
        let on = button.0 == state.tab;
        // Sheet tabs: no fill; the open one underlined in gold.
        bg.0 = Color::NONE;
        *border = BorderColor::all(if on { crate::ui::theme::Sheet::PICKED } else { Color::NONE });
        for child in children.iter() {
            if let Ok(mut color) = button_text.get_mut(child) {
                color.0 = if on { ThemeColors::TEXT_PRIMARY } else { ThemeColors::TEXT_MUTED };
            }
        }
    }
    if let Ok(mut text) = footer.single_mut() {
        let want = match state.tab {
            DockTab::Market => "Click a line to pick it, or Up / Down",
            DockTab::Bar => "Click a tab, or Q / E",
            DockTab::Military => "Click a module to pick it, or Up / Down",
            DockTab::Comm => "Click who you want to talk to, or Up / Down. Scroll for details",
        };
        if text.0 != want {
            text.0 = want.to_string();
        }
    }
}

/// Fill a tab's panel (or the cargo list): one holder node under it, marked,
/// and the contents under that.
///
/// The contents are spawned by commands, and so is the window's closing
/// (U or Escape at a station berth, from another system). When both happen
/// in one frame and the closing is applied first, the contents are left
/// with no parent: they become screen-level nodes that nothing owns and no
/// key removes. A whole Comm panel was left over the game that way. With
/// everything under one marked holder, `sweep_tab_contents` can find what
/// was left and take it away.
fn fill(commands: &mut Commands, parent: Entity, row_gap: f32, build: impl FnOnce(&mut ChildSpawnerCommands)) {
    commands.entity(parent).with_children(|p| {
        p.spawn((
            Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(row_gap), flex_shrink: 0.0, flex_grow: 1.0, ..default() },
            DockTabContent,
        ))
        .with_children(build);
    });
}

/// Remove tab contents that have no window: no parent at all, or a parent
/// that no longer exists. Runs always, since the window can close in any
/// state.
pub fn sweep_tab_contents(mut commands: Commands, contents: Query<(Entity, Option<&ChildOf>), With<DockTabContent>>, alive: Query<()>) {
    for (entity, parent) in &contents {
        if parent.is_none_or(|p| !alive.contains(p.parent())) {
            info!("DOCK: tab contents left without a window, removed");
            commands.entity(entity).despawn();
        }
    }
}

/// A line of text in the window's style.
fn line(text: impl Into<String>, size: f32, color: Color) -> (Text, TextFont, TextColor) {
    (Text::new(text.into()), TextFont { font_size: FontSize::Px(size), ..default() }, TextColor(color))
}

fn card() -> (Node, BackgroundColor) {
    (
        Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(4.0), padding: UiRect::axes(Val::Px(14.0), Val::Px(10.0)), ..default() },
        BackgroundColor(ThemeColors::BG_CARD),
    )
}

/// Who's at the bar, by the station's owner.
fn patrons(owner: Option<AiShipType>) -> &'static [&'static str] {
    use AiShipType::*;
    match owner {
        Some(TerranHegemony) => &["An off-duty rating", "A dock foreman", "A pilot in a Hegemony jacket"],
        Some(GildedThrone) => &["A junior auditor", "A bodyguard on her break", "A man counting his chips twice"],
        Some(MerchantPrinces) => &["A pedlar between contracts", "A Guild clerk", "Someone selling the table they sit at"],
        Some(FreeHaulersCompact) => &["A tug pilot", "A miner with a broken hand", "A union steward"],
        Some(TheSilence) => &["A pilgrim, writing instead of speaking", "A novice who whispers", "A visitor who stopped talking"],
        Some(BrokenChoir) => &["Three voices from one mouth", "A chorister, off key", "Somebody humming your name"],
        Some(SynthesisCollective) => &["A body the Collective is using today", "A graft-tender", "Two of them, talking as one"],
        Some(CorpseStars) => &["A procession hand", "An old cultist, older than he looks", "A mourner"],
        Some(StellarPreserve) => &["A keeper off shift", "A ranger with herd-dust on her boots", "A specimen handler"],
        Some(RecursiveKingdom) => &["Rex, aged thirty", "Rex, aged twelve", "Rex, aged sixty-one"],
        _ => &["A hauler", "A pilot", "A dock hand"],
    }
}

/// What the bar is talking about, drawn from what is actually happening:
/// one to three rumours, the same for a few minutes at a time.
pub fn rumours(
    sim: &WorldSimulation,
    galaxy: &GalaxyMap,
    war: &BorderWar,
    standing: &FactionStanding,
    system_id: u32,
    seed: u64,
    stock: &crate::world::economy::Stock,
) -> Vec<String> {
    let mut rng = rand::rngs::StdRng::seed_from_u64(seed);
    let name_of = |id: u32| galaxy.systems.iter().find(|s| s.id == id).map_or("somewhere".to_string(), |s| s.name.clone());
    let mut near: Vec<u32> = vec![system_id];
    near.extend(crate::celestial::galaxy::nearest_neighbors(galaxy, system_id, 3));
    let mut said: Vec<String> = Vec::new();
    // The dark next door, first: it's all anyone talks about.
    if crate::narrative::front::hops_from_dark(galaxy, system_id) == Some(1) {
        let from = crate::celestial::galaxy::nearest_neighbors(galaxy, system_id, 3)
            .into_iter()
            .find(|n| galaxy.systems.iter().find(|s| s.id == *n).is_some_and(crate::narrative::front::is_taken));
        let place = from.map_or("next door".to_string(), name_of);
        said.push(format!("Refugees from {place} keep coming through. Nobody is escorting them, and nobody is going back."));
    }
    let members = |fleet: u32| sim.ships.iter().filter(|s| s.fleet == fleet && s.behavior != SimBehavior::Dead).collect::<Vec<_>>();

    // A battle group nearby.
    if let Some(f) = sim.fleets.iter().filter(|f| f.kind == FleetKind::BattleGroup && near.contains(&f.system_id) && f.mission == Mission::None).collect::<Vec<_>>().choose(&mut rng) {
        let m = members(f.id);
        if let Some(lead) = m.first() {
            let class = lead.class.and_then(|k| crate::ai_ship::roster::find(lead.faction, k)).map_or("capital ship", |c| c.name);
            let at = if f.system_id == system_id { "here, in this system".to_string() } else { format!("in {}", name_of(f.system_id)) };
            said.push(format!("A {} battle group is {at}: {} hulls behind a {class}.", faction_display_name(f.faction), m.len()));
        }
    }
    // A convoy running through.
    if let Some(f) = sim.fleets.iter().filter(|f| f.kind == FleetKind::Convoy && f.system_id == system_id).collect::<Vec<_>>().choose(&mut rng) {
        let m = members(f.id);
        let civilian = |s: &&&crate::ai_ship::components::SimulatedShip| {
            crate::ai_ship::fleet::role_of(s.faction, s.class) == crate::ai_ship::roster::ClassRole::Civilian
        };
        let haulers = m.iter().filter(civilian).count();
        let guards = m.len() - haulers;
        let guard = match m.iter().find(|s| s.faction != f.faction) {
            Some(g) => format!(", with {guards} {} guns riding along", faction_display_name(g.faction)),
            None if guards > 0 => format!(", {guards} guarding"),
            None => ", and nobody guarding it".to_string(),
        };
        said.push(format!("A {} convoy is running through here: {haulers} haulers{guard}.", faction_display_name(f.faction)));
    }
    // Who's short of what, and who has too much (world::economy): near here,
    // where a station's stock has been moving.
    let port_name = |idx: usize| -> String {
        if idx >= crate::world::economy::STARPORT_BASE {
            format!("the starport at {}", name_of((idx - crate::world::economy::STARPORT_BASE) as u32))
        } else {
            crate::world::home_base::station_display_name(idx)
        }
    };
    let near_ports: Vec<usize> = near
        .iter()
        .filter_map(|id| galaxy.systems.iter().find(|s| s.id == *id))
        .flat_map(|def| {
            let mut v: Vec<usize> = crate::world::home_base::station_sites(def).iter().map(|s| s.index).collect();
            v.push(crate::world::economy::STARPORT_BASE + def.id as usize);
            v
        })
        .collect();
    let mut short: Vec<(usize, crate::resources::ItemType)> = Vec::new();
    let mut glut: Vec<(usize, crate::resources::ItemType)> = Vec::new();
    for &(idx, item) in stock.levels.keys() {
        if !near_ports.contains(&idx) {
            continue;
        }
        if stock.short(idx, item) {
            short.push((idx, item));
        } else if stock.plenty(idx, item) {
            glut.push((idx, item));
        }
    }
    short.sort_by_key(|(i, g)| (*i, *g as u8));
    glut.sort_by_key(|(i, g)| (*i, *g as u8));
    if let Some(&(idx, item)) = short.choose(&mut rng) {
        said.push(format!("{} is short of {}. They're paying well for it, if you've any aboard.", port_name(idx), item.name().to_lowercase()));
    }
    if let Some(&(idx, item)) = glut.choose(&mut rng) {
        said.push(format!("{} is sitting on more {} than it can shift. Cheap, if you want it.", port_name(idx), item.name().to_lowercase()));
    }
    // A border slipping.
    let slipping: Vec<(u32, AiShipType, f32)> = near
        .iter()
        .filter_map(|&id| war.contest(id))
        .flat_map(|c| c.claims.iter().filter(|(_, s)| *s >= 25.0).map(move |&(f, s)| (c.system_id, f, s)))
        .collect();
    if let Some(&(id, f, share)) = slipping.choose(&mut rng) {
        said.push(format!("{} is slipping. The {} hold {share:.0}% of it now.", name_of(id), faction_display_name(f)));
    }
    // Someone after you.
    if let Some(f) = sim.fleets.iter().filter(|f| matches!(f.mission, Mission::Hunt { .. }) && f.system_id == system_id).collect::<Vec<_>>().choose(&mut rng) {
        said.push(format!(
            "Someone's sent a {} wing after a ship like yours. {} hulls. I'd leave by a different door.",
            faction_display_name(f.faction),
            members(f.id).len()
        ));
    }
    // The news.
    if let Some((id, _, to)) = war.news.iter().rev().find(|(id, ..)| galaxy.systems.iter().any(|s| s.id == *id && s.discovery != SystemDiscovery::Unknown)) {
        said.push(format!("Did you hear? {} fell to the {}.", name_of(*id), faction_display_name(*to)));
    }
    // Who wants you dead.
    let haters: Vec<AiShipType> = border_factions(galaxy, system_id).into_iter().filter(|f| standing.attacks_player(*f)).collect();
    if let Some(f) = haters.choose(&mut rng) {
        if let Some(their) = galaxy.systems.iter().find(|s| s.faction == Some(*f) && near.contains(&s.id)) {
            said.push(format!("The {} count you hostile, you know. Their patrols cross {}.", faction_display_name(*f), their.name));
        }
    }
    // Somewhere nobody goes -- or, here.
    if let Some(h) = galaxy.systems.iter().find(|s| s.haunt.is_some() && near.contains(&s.id)) {
        let boss = faction_display_name(h.haunt.unwrap());
        said.push(if h.id == system_id {
            format!("Nobody leaves the dock here if they can help it. The {boss} is out there.")
        } else {
            format!("Nobody goes to {}. The {boss} is there.", h.name)
        });
    }
    said.shuffle(&mut rng);
    let keep = rng.gen_range(1..=3);
    said.truncate(keep);
    if said.is_empty() {
        said.push("A quiet night. Nobody here has anything worth selling you.".into());
    }
    said
}

#[allow(clippy::too_many_arguments)]
fn fill_bar(
    commands: &mut Commands,
    panel: Entity,
    sim: &WorldSimulation,
    galaxy: &GalaxyMap,
    war: &BorderWar,
    standing: &FactionStanding,
    streaming: &SystemStreamingManager,
    owner: Option<AiShipType>,
    now: f32,
    stock: &crate::world::economy::Stock,
    contacts: &Contacts,
) {
    let system = streaming.loaded_system.unwrap_or(0);
    // The same talk for five minutes at a stretch, not a new crowd every tab.
    let seed = system as u64 * 1_000_003 + (now / 300.0) as u64;
    let mut said = rumours(sim, galaxy, war, standing, system, seed, stock);
    // And one thing they've heard about you, or about the dark, first
    // (diplomacy::talk): the bar has heard of the Summit Record.
    if let Some(story) = super::talk::rumour(&super::talk::Scene::at(contacts, galaxy, streaming.loaded_system)) {
        said.retain(|s| !s.starts_with("A quiet night"));
        said.insert(0, story);
        said.truncate(3);
    }
    let who = patrons(owner);
    fill(commands, panel, 8.0, |p| {
        p.spawn(line("WHO'S TALKING", ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
        for (i, rumour) in said.into_iter().enumerate() {
            p.spawn(card()).with_children(|c| {
                c.spawn(line(who[i % who.len()], ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
                c.spawn(line(format!("\"{rumour}\""), 16.0, ThemeColors::TEXT_PRIMARY));
            });
        }
    });
}

#[allow(clippy::too_many_arguments)]
fn fill_comm(
    commands: &mut Commands,
    panel: Entity,
    galaxy: &GalaxyMap,
    contacts: &Contacts,
    work: &Jobs,
    streaming: &SystemStreamingManager,
    owner: Option<AiShipType>,
    selected: usize,
) {
    let relay = owner.is_none();
    let here = match streaming.loaded_system {
        Some(system) => contacts::comm_people(galaxy, contacts, system, owner),
        None => Vec::new(),
    };
    fill(commands, panel, 8.0, |p| {
        if here.is_empty() {
            if relay {
                // A free port: nobody of its own, only the relay.
                p.spawn(line("COMM RELAY", ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
                p.spawn(line(summit::data().relay_idle.clone(), ThemeFonts::BODY, ThemeColors::TEXT_MUTED));
                p.spawn(line(
                    "At a faction's starport this tab lists its people: Enter talks to one, and A takes the work they offer.",
                    ThemeFonts::BODY_SMALL,
                    ThemeColors::TEXT_MUTED,
                ));
            } else {
                p.spawn(line("No one here takes calls.", ThemeFonts::BODY, ThemeColors::TEXT_MUTED));
            }
            return;
        }
        p.spawn(Node { flex_direction: FlexDirection::Row, column_gap: Val::Px(12.0), ..default() }).with_children(|row| {
            // Who's here.
            row.spawn(Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(5.0), width: Val::Percent(29.0), flex_shrink: 0.0, ..default() })
                .with_children(|list| {
                    list.spawn(line(if relay { "ON THE RELAY" } else { "CONTACTS" }, ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
                    for (i, def) in here.iter().enumerate() {
                        let on = i == selected.min(here.len() - 1);
                        let rel = contacts.relationship(&def.id);
                        let met = contacts.state(&def.id).is_some_and(|s| s.met);
                        list.spawn((
                            Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(2.0), padding: UiRect::axes(Val::Px(12.0), Val::Px(7.0)), border: UiRect::left(Val::Px(3.0)), ..default() },
                            BackgroundColor(if on { ThemeColors::BG_ELEVATED } else { ThemeColors::BG_CARD }),
                            BorderColor::all(if on { ThemeColors::ACCENT_CYAN } else { Color::NONE }),
                            Interaction::default(),
                            PickRow::Contact(i),
                        )).with_children(|c| {
                            let star = if def.story { "  *" } else { "" };
                            c.spawn(line(format!("{}{star}", def.name), 15.0, if on { Color::WHITE } else { ThemeColors::TEXT_PRIMARY }));
                            let known = if met { format!("{}  |  relationship {rel:.0}", def.role.label()) } else { format!("{}  |  not met", def.role.label()) };
                            c.spawn(line(known, ThemeFonts::CAPTION, ThemeColors::TEXT_SECONDARY));
                        });
                    }
                });
            // The one you're talking to.
            let def = here[selected.min(here.len() - 1)];
            let state = contacts.state(&def.id);
            let rel = state.map_or(0.0, |s| s.relationship);
            // Over a relay, while she still has a house, she only tells you
            // to come.
            let waiting = relay && def.id == summit::ABBESS && !contacts.summit.commissioned && !summit::commission_here(relay, galaxy);
            let scene = super::talk::Scene::at(contacts, galaxy, streaming.loaded_system);
            let said = if waiting { summit::relay_wait(galaxy) } else { super::talk::quote(def, contacts, work, &scene) };
            row.spawn((
                Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(8.0), padding: UiRect::all(Val::Px(12.0)), flex_basis: Val::Px(0.0), min_width: Val::Px(0.0), flex_grow: 1.0, ..default() },
                BackgroundColor(ThemeColors::BG_CARD),
            )).with_children(|d| {
                d.spawn(line(def.name.clone(), ThemeFonts::H3, ThemeColors::TEXT_TITLE));
                d.spawn(line(format!("{}  |  {}", faction_display_name(def.faction), def.role.label()), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_SECONDARY));
                // Relationship, as a bar.
                d.spawn((Node { width: Val::Percent(100.0), height: Val::Px(6.0), ..default() }, BackgroundColor(ThemeColors::BG_INPUT)))
                    .with_children(|bar| {
                        bar.spawn((Node { width: Val::Percent(rel.clamp(0.0, 100.0)), height: Val::Percent(100.0), ..default() }, BackgroundColor(ThemeColors::ACCENT_GREEN)));
                    });
                d.spawn((line(format!("\"{said}\""), 17.0, ThemeColors::TEXT_PRIMARY), Node { margin: UiRect::top(Val::Px(8.0)), ..default() }));
                story_box(d, def, contacts, work, galaxy, relay);
                // The work they have for you.
                let held = work.held();
                d.spawn((
                    Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(4.0), padding: UiRect::all(Val::Px(12.0)), margin: UiRect::top(Val::Px(10.0)), border: UiRect::left(Val::Px(3.0)), ..default() },
                    BackgroundColor(ThemeColors::BG_ELEVATED),
                    BorderColor::all(ThemeColors::ACCENT_YELLOW),
                )).with_children(|w| match work.of(&def.id) {
                    Some(job) if job.status == JobStatus::Offered => {
                        w.spawn(line("WORK", ThemeFonts::CAPTION, ThemeColors::ACCENT_YELLOW));
                        w.spawn(line(job.title.clone(), 16.0, ThemeColors::TEXT_TITLE));
                        w.spawn(line(job.brief.clone(), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_PRIMARY));
                        w.spawn(line(format!("Pays {} cr", job.reward), ThemeFonts::BODY_SMALL, ThemeColors::ACCENT_GREEN));
                        if held >= jobs::MAX_ACTIVE {
                            w.spawn(line("Your hands are full: three jobs at a time.", ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
                        } else {
                            w.spawn(button_row()).with_children(|b| {
                                key_button(b, "Take the job", "A", KeyCode::KeyA, ThemeColors::ACCENT_YELLOW);
                                b.spawn(line(format!("{held}/{} in hand", jobs::MAX_ACTIVE), ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
                            });
                        }
                    }
                    Some(job) => {
                        w.spawn(line("IN HAND", ThemeFonts::CAPTION, ThemeColors::ACCENT_YELLOW));
                        w.spawn(line(job.title.clone(), 16.0, ThemeColors::TEXT_TITLE));
                        w.spawn(line(job.brief.clone(), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_PRIMARY));
                        w.spawn(line(format!("{}  |  pays {} cr", job.progress(), job.reward), ThemeFonts::CAPTION, ThemeColors::TEXT_SECONDARY));
                    }
                    None => {
                        w.spawn(line("WORK", ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
                        let ask = if waiting { "None yet. Go to her first: her work comes after." } else { "Talk to them and ask." };
                        w.spawn(line(ask, ThemeFonts::BODY_SMALL, ThemeColors::TEXT_MUTED));
                    }
                });
            });
        });
    });
}

/// The standing chip in the station window's header.
#[derive(Component)]
pub struct DockStandingChip;

/// Standing can change while you're docked (a story step taken the deal way
/// makes you a friend on the spot): keep the header chip saying so. Prices
/// stay as agreed until you dock again.
pub fn refresh_standing_chip(
    standing: Res<FactionStanding>,
    mut market: ResMut<MarketEvents>,
    mut chip: Query<(&mut Text, &mut TextColor), With<DockStandingChip>>,
) {
    if !standing.is_changed() {
        return;
    }
    let Some(terms) = market.dock_terms.as_mut() else { return };
    let Some(faction) = terms.faction else { return };
    let label = standing.tier(faction).label();
    if terms.standing == label {
        return;
    }
    terms.standing = label;
    let color = match label {
        "Allied" => ThemeColors::ACCENT_GREEN,
        "Friendly" => ThemeColors::STATUS_OK,
        "Neutral" => ThemeColors::TEXT_SECONDARY,
        "Unfriendly" => ThemeColors::ACCENT_ORANGE,
        _ => ThemeColors::ACCENT_RED,
    };
    for (mut t, mut c) in &mut chip {
        t.0 = label.to_uppercase();
        c.0 = color;
    }
}

/// Why this starport's military market won't sell to you, if it won't: only
/// a capital's High Command keeps one, and only for its friends.
pub fn military_closed(galaxy: &GalaxyMap, standing: &FactionStanding, contacts: &Contacts, system: Option<u32>, owner: Option<AiShipType>) -> Option<String> {
    let owner = owner?;
    let capital = system.and_then(|id| galaxy.systems.iter().find(|s| s.id == id)).is_some_and(|s| s.capital && s.faction == Some(owner));
    if !capital {
        return Some(format!("Only {}'s High Command, at its capital, keeps a military market.", faction_display_name(owner)));
    }
    let tier = standing.tier(owner);
    if !matches!(tier, super::StandingTier::Friendly | super::StandingTier::Allied) {
        let mut why = format!(
            "They sell this only to friends. You are {} with {} ({:.0}); Friendly starts at {:.0}.",
            tier.label(),
            faction_display_name(owner),
            standing.value(owner),
            super::StandingTier::FRIENDLY_FROM
        );
        // The story's way in: their piece of the summit record, taken the deal way.
        let progress = &contacts.summit;
        let holder = (progress.done + 1..=summit::last_step()).filter_map(summit::contact_of).find(|c| c.faction == owner);
        if let Some(who) = holder {
            why.push_str(&format!(" {} holds a piece of the summit record: get it the deal way and they will count you a friend.", who.name));
        }
        return Some(why);
    }
    None
}

/// Up/Down pick a signature module, Enter buys it into the build menu.
#[allow(clippy::too_many_arguments)]
pub fn military_keys(
    keyboard: Res<ButtonInput<KeyCode>>,
    mut windows: Query<&mut DockTabState, With<DockingOverlay>>,
    market: Res<MarketEvents>,
    galaxy: Res<GalaxyMap>,
    streaming: Res<SystemStreamingManager>,
    mut standing: ResMut<FactionStanding>,
    mut currency: ResMut<crate::resources::Currency>,
    mut notes: MessageWriter<crate::events::ShowNotification>,
    contacts: Res<Contacts>,
) {
    let Ok(mut state) = windows.single_mut() else { return };
    if !state.tabs || state.tab != DockTab::Military {
        return;
    }
    let owner = market.dock_terms.as_ref().and_then(|t| t.faction);
    let Some(faction) = owner else { return };
    let items: Vec<_> = signatures::of(faction).collect();
    if items.is_empty() {
        return;
    }
    if keyboard.just_pressed(KeyCode::ArrowDown) {
        state.item = (state.item + 1) % items.len();
    }
    if keyboard.just_pressed(KeyCode::ArrowUp) {
        state.item = (state.item + items.len() - 1) % items.len();
    }
    state.item = state.item.min(items.len() - 1);
    if !keyboard.just_pressed(KeyCode::Enter) {
        return;
    }
    let sig = items[state.item];
    let (message, kind) = if let Some(why) = military_closed(&galaxy, &standing, &contacts, streaming.loaded_system, owner) {
        (why, crate::events::NotificationType::Warning)
    } else if standing.signatures.iter().any(|s| s == sig.id) {
        (format!("{} is already in your build menu.", sig.name), crate::events::NotificationType::Info)
    } else if currency.credits < sig.price {
        (format!("{} costs {} credits. You have {}.", sig.name, sig.price, currency.credits), crate::events::NotificationType::Warning)
    } else {
        currency.credits -= sig.price;
        standing.signatures.push(sig.id.to_string());
        info!("SIGNATURE bought: {} ({} cr)", sig.name, sig.price);
        (
            format!("{} is in your build menu: select {} and press V.", sig.name, sig.base.name()),
            crate::events::NotificationType::Success,
        )
    };
    notes.write(crate::events::ShowNotification { message, notification_type: kind, duration: 5.0 });
    state.set_changed();
}

#[allow(clippy::too_many_arguments)]
fn fill_military(
    commands: &mut Commands,
    panel: Entity,
    galaxy: &GalaxyMap,
    standing: &FactionStanding,
    contacts: &Contacts,
    streaming: &SystemStreamingManager,
    owner: Option<AiShipType>,
    selected: usize,
) {
    let Some(faction) = owner else { return };
    let items: Vec<_> = signatures::of(faction).collect();
    let closed = military_closed(galaxy, standing, contacts, streaming.loaded_system, owner);
    fill(commands, panel, 8.0, |p| {
        p.spawn(line(format!("{} SIGNATURE MODULES", faction_display_name(faction).to_uppercase()), ThemeFonts::CAPTION, ThemeColors::TEXT_MUTED));
        p.spawn(line(signatures::summit_line(faction), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_PRIMARY));
        p.spawn(line(
            "Their own build of a block you know: one edge, one cost. Buy one and it stays in your build menu for this run.",
            ThemeFonts::BODY_SMALL,
            ThemeColors::TEXT_SECONDARY,
        ));
        if let Some(why) = &closed {
            p.spawn((
                Node { padding: UiRect::all(Val::Px(12.0)), border: UiRect::left(Val::Px(3.0)), ..default() },
                BackgroundColor(ThemeColors::BG_ELEVATED),
                BorderColor::all(ThemeColors::ACCENT_ORANGE),
            ))
            .with_children(|b| {
                b.spawn(line(why.clone(), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_PRIMARY));
            });
        }
        for (i, sig) in items.iter().enumerate() {
            let on = i == selected.min(items.len().saturating_sub(1));
            let owned = standing.signatures.iter().any(|s| s == sig.id);
            p.spawn((
                Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(3.0), padding: UiRect::axes(Val::Px(14.0), Val::Px(8.0)), border: UiRect::left(Val::Px(3.0)), ..default() },
                BackgroundColor(if on { ThemeColors::BG_ELEVATED } else { ThemeColors::BG_CARD }),
                BorderColor::all(if on { ThemeColors::ACCENT_CYAN } else { Color::NONE }),
                Interaction::default(),
                PickRow::Signature(i),
            ))
            .with_children(|row| {
                let price = if owned { "owned".to_string() } else { format!("{} cr", sig.price) };
                row.spawn(line(format!("{}   ({})   {price}", sig.name, sig.base.name()), 16.0, if closed.is_some() { ThemeColors::TEXT_MUTED } else { ThemeColors::TEXT_TITLE }));
                row.spawn(line(format!("+ {}      - {}", sig.edge, sig.cost), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_SECONDARY));
            });
        }
    });
}

/// What a contact has to do with the Summit Record: the Abbess's reading of
/// where it stands, the current step's two ways, or a note that they hold a
/// piece for later.
fn story_box(d: &mut ChildSpawnerCommands, def: &contacts::ContactDef, contacts: &Contacts, work: &Jobs, galaxy: &GalaxyMap, relay: bool) {
    let progress = &contacts.summit;
    let boxed = (
        Node { flex_direction: FlexDirection::Column, row_gap: Val::Px(6.0), padding: UiRect::all(Val::Px(12.0)), margin: UiRect::top(Val::Px(10.0)), border: UiRect::left(Val::Px(3.0)), ..default() },
        BackgroundColor(ThemeColors::BG_ELEVATED),
        BorderColor::all(ThemeColors::ACCENT_ORANGE),
    );
    let header = |n: u8| format!("THE SUMMIT RECORD   {n} of {}", summit::STEPS_IN_ALL);
    if def.id == summit::ABBESS {
        d.spawn(boxed).with_children(|b| {
            b.spawn(line(header(progress.done), ThemeFonts::CAPTION, ThemeColors::ACCENT_ORANGE));
            let said = if !progress.commissioned {
                if summit::commission_here(relay, galaxy) {
                    "Talk to her: press Enter.".to_string()
                } else {
                    let home = summit::capital_of(galaxy, AiShipType::TheSilence).map_or("her house".to_string(), |(_, name)| name);
                    format!("She will ask it of you in person. Go to {home}: open the map [M], click {home}, close the map and jump [G]. Dock there [F] and find her in this tab.")
                }
            } else if progress.done == 0 {
                summit::commission(galaxy)
            } else {
                summit::abbess_after(progress.done, galaxy)
            };
            b.spawn(line(said, ThemeFonts::BODY_SMALL, ThemeColors::TEXT_PRIMARY));
        });
        return;
    }
    if !def.story {
        return;
    }
    let Some(n) = progress.current().filter(|_| progress.holds_current(def)) else {
        let had = (1..=progress.done).any(|n| summit::contact_of(n).is_some_and(|c| c.id == def.id));
        let note = if had { "*  You have their piece of the summit record" } else { "*  Holds a piece of the summit record" };
        d.spawn(line(note, ThemeFonts::CAPTION, ThemeColors::ACCENT_YELLOW));
        return;
    };
    let Some(step) = summit::step(n) else { return };
    d.spawn(boxed).with_children(|b| {
        b.spawn(line(format!("{}   {}", header(progress.done), step.name), ThemeFonts::CAPTION, ThemeColors::ACCENT_ORANGE));
        b.spawn(line(format!("\"{}\"", summit::pitch(n, galaxy)), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_PRIMARY));
        if let Some(job) = work.story().filter(|j| j.story.is_some_and(|m| m.step == n)) {
            b.spawn(line(format!("IN HAND   {}", job.title), 15.0, ThemeColors::TEXT_TITLE));
            b.spawn(line(job.brief.clone(), ThemeFonts::BODY_SMALL, ThemeColors::TEXT_PRIMARY));
            b.spawn(line(format!("{}  |  pays {} cr", job.progress(), job.reward), ThemeFonts::CAPTION, ThemeColors::TEXT_SECONDARY));
            let (other, disp, key) = if job.story.is_some_and(|m| m.forced) {
                ("Change your mind: the deal", "1", KeyCode::Digit1)
            } else {
                ("Change your mind: force", "2", KeyCode::Digit2)
            };
            b.spawn(button_row()).with_children(|r| key_button(r, other, disp, key, ThemeColors::TEXT_SECONDARY));
        } else {
            let deal = if n == 1 { format!("{}   ({} cr)", step.deal, crate::diplomacy::jobs::MINUTES_PRICE) } else { step.deal.to_string() };
            b.spawn(button_row()).with_children(|r| {
                key_button(r, &deal, "1", KeyCode::Digit1, ThemeColors::ACCENT_GREEN);
                key_button(r, &step.force, "2", KeyCode::Digit2, ThemeColors::ACCENT_RED);
            });
        }
    });
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The bar knows who near here is short of what.
    #[test]
    fn the_bar_talks_about_shortages_near_here() {
        let galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        let here = galaxy.systems.iter().find(|s| s.faction.is_some()).unwrap();
        let idx = crate::world::home_base::station_sites(here)[0].index;
        let mut stock = crate::world::economy::Stock::default();
        stock.touch(idx);
        stock.add(idx, crate::resources::ItemType::Crystal, -1_000.0);
        let sim = WorldSimulation::default();
        let heard = (0..40).any(|seed| {
            rumours(&sim, &galaxy, &BorderWar::default(), &FactionStanding::default(), here.id, seed, &stock)
                .iter()
                .any(|l| l.contains("short of crystal"))
        });
        assert!(heard, "nobody mentioned the crystal shortage");
    }

    #[test]
    fn the_bar_always_has_something_to_say_and_it_is_true() {
        let galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        let mut sim = WorldSimulation::default();
        let capital = galaxy.systems.iter().find(|s| s.capital && s.faction == Some(AiShipType::TerranHegemony)).unwrap();
        // An empty world: a quiet night.
        let quiet = rumours(&sim, &galaxy, &BorderWar::default(), &FactionStanding::default(), capital.id, 1, &Default::default());
        assert_eq!(quiet.len(), 1);
        // A populated one: real fleets in this system get talked about.
        crate::ai_ship::simulation::ensure_system_population(&mut sim, &galaxy, capital.id);
        let mut heard_fleet = false;
        for seed in 0..40 {
            let said = rumours(&sim, &galaxy, &BorderWar::default(), &FactionStanding::default(), capital.id, seed, &Default::default());
            assert!((1..=3).contains(&said.len()));
            heard_fleet |= said.iter().any(|s| s.contains("battle group") || s.contains("convoy"));
        }
        assert!(heard_fleet, "forty nights at the Hegemony's capital and nobody mentioned a fleet");
    }

    /// The comm keys drive the story: Enter on the Abbess opens the chain,
    /// and 1 at the step's contact takes the deal (step 1: pay for the
    /// minutes), which reports the step won.
    #[test]
    fn the_comm_keys_open_the_chain_and_take_a_step() {
        use crate::resources::{Currency, DockTerms, Inventory};
        let galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        let capital = |f: AiShipType| galaxy.systems.iter().find(|s| s.capital && s.faction == Some(f)).unwrap().id;
        let (silence, princes) = (capital(AiShipType::TheSilence), capital(AiShipType::MerchantPrinces));
        let terms = |f: AiShipType| MarketEvents {
            dock_terms: Some(DockTerms { faction: Some(f), name: "x".into(), standing: "Neutral", buy: 1.0, sell: 1.0 }),
            ..Default::default()
        };

        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<crate::events::ShowNotification>()
            .add_message::<jobs::SummitStepWon>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(terms(AiShipType::TheSilence))
            .insert_resource(galaxy)
            .insert_resource(SystemStreamingManager { loaded_system: Some(silence), ..default() })
            .init_resource::<Contacts>()
            .init_resource::<Jobs>()
            .init_resource::<WorldSimulation>()
            .init_resource::<BorderWar>()
            .init_resource::<Inventory>()
            .init_resource::<FactionStanding>()
            .insert_resource(Currency { credits: 5_000 })
            .add_systems(Update, dock_tab_keys);
        app.world_mut().spawn((DockingOverlay, DockTabState { tab: DockTab::Comm, tabs: true, contact: 0, item: 0 }));
        let press = |app: &mut App, key: KeyCode| {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
            app.update();
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(key);
            keys.clear();
        };

        // The Abbess is first in the Silence capital's directory.
        press(&mut app, KeyCode::Enter);
        assert!(app.world().resource::<Contacts>().summit.commissioned, "talking to the Abbess didn't open the chain");

        // Fly to the Princes; the broker holds step 1 and is listed first.
        app.insert_resource(terms(AiShipType::MerchantPrinces));
        app.world_mut().resource_mut::<SystemStreamingManager>().loaded_system = Some(princes);
        press(&mut app, KeyCode::Digit1);
        let paid = 5_000 - app.world().resource::<Currency>().credits;
        assert_eq!(paid, jobs::MINUTES_PRICE);
        let won = app.world().resource::<Messages<jobs::SummitStepWon>>();
        assert_eq!(won.len(), 1, "paying didn't report the step");

        // 2 instead takes it by force: real work, in hand, outside the three-job limit.
        press(&mut app, KeyCode::Digit2);
        let work = app.world().resource::<Jobs>();
        let story = work.story().expect("force gave no work");
        assert_eq!(story.story, Some(jobs::StoryMark { step: 1, forced: true }));
        assert_eq!(work.held(), 0);
    }

    /// A free port's Comm tab is a relay. Before the Silence call it is
    /// empty; after, the Abbess is on it. With her house standing she won't
    /// ask for the pieces over it, but once she has asked, Enter there gets
    /// her first job offered and A takes it, as at any starport. A free port
    /// has no Military tab to turn to.
    #[test]
    fn a_free_port_relays_the_abbess_and_her_work() {
        use crate::resources::{Currency, DockTerms, Inventory};
        let galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<crate::events::ShowNotification>()
            .add_message::<jobs::SummitStepWon>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(MarketEvents {
                dock_terms: Some(DockTerms { faction: None, name: "Haven".into(), standing: "Free Port", buy: 1.0, sell: 1.0 }),
                ..Default::default()
            })
            .insert_resource(galaxy)
            .insert_resource(SystemStreamingManager { loaded_system: Some(0), ..default() })
            .init_resource::<Contacts>()
            .init_resource::<Jobs>()
            .init_resource::<WorldSimulation>()
            .init_resource::<BorderWar>()
            .init_resource::<Inventory>()
            .init_resource::<FactionStanding>()
            .insert_resource(Currency { credits: 750 })
            .add_systems(Update, dock_tab_keys);
        let window = app.world_mut().spawn((DockingOverlay, DockTabState { tab: DockTab::Market, tabs: true, contact: 0, item: 0 })).id();
        let press = |app: &mut App, key: KeyCode| {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(key);
            app.update();
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(key);
            keys.clear();
        };
        let tab = |app: &App| app.world().get::<DockTabState>(window).unwrap().tab;

        // Market -> Bar -> Comm -> Market: three tabs, no Military.
        press(&mut app, KeyCode::KeyE);
        assert_eq!(tab(&app), DockTab::Bar);
        press(&mut app, KeyCode::KeyE);
        assert_eq!(tab(&app), DockTab::Comm);
        press(&mut app, KeyCode::KeyE);
        assert_eq!(tab(&app), DockTab::Market);
        press(&mut app, KeyCode::KeyQ);
        assert_eq!(tab(&app), DockTab::Comm);

        // Nobody has called: Enter talks to no one.
        press(&mut app, KeyCode::Enter);
        assert!(!app.world().resource::<Contacts>().summit.commissioned);

        // Hailed: she's on the relay, but asks in person.
        app.world_mut().resource_mut::<Contacts>().summit.hailed = true;
        press(&mut app, KeyCode::Enter);
        assert!(!app.world().resource::<Contacts>().summit.commissioned, "commissioned over a relay with her house standing");

        // Once she has asked (at her desk), the relay hands out her first job.
        app.world_mut().resource_mut::<Contacts>().summit.commissioned = true;
        app.world_mut().resource_mut::<Jobs>().list.clear();
        press(&mut app, KeyCode::Enter);
        let offered = app.world().resource::<Jobs>().of(summit::ABBESS).cloned().expect("she offered nothing");
        assert_eq!((offered.status, offered.reward), (JobStatus::Offered, summit::ERRAND_PAY[0]));
        assert_eq!(app.world().resource::<Contacts>().story.errands_given, 1);
        press(&mut app, KeyCode::KeyA);
        assert_eq!(app.world().resource::<Jobs>().of(summit::ABBESS).unwrap().status, JobStatus::Active);
    }

    /// Tab contents left with no window are taken away, whether they have no
    /// parent or a parent that is gone; contents in a live window stay. (A
    /// Comm panel was left over the game, with no key to remove it, when the
    /// window closed in the same frame its tab was redrawn.)
    #[test]
    fn closing_the_window_leaves_nothing_behind() {
        let mut app = App::new();
        app.add_systems(Update, sweep_tab_contents);
        let window = app.world_mut().spawn(Node::default()).id();
        let kept = app.world_mut().spawn((Node::default(), DockTabContent, ChildOf(window))).id();
        let kept_line = app.world_mut().spawn((Text::new("inside"), ChildOf(kept))).id();
        // Left with no parent at all.
        let loose = app.world_mut().spawn((Node::default(), DockTabContent)).id();
        let loose_line = app.world_mut().spawn((Text::new("left behind"), ChildOf(loose))).id();
        app.update();
        assert!(app.world().get_entity(loose).is_err(), "contents with no window are still on screen");
        assert!(app.world().get_entity(loose_line).is_err(), "their text is still on screen");
        assert!(app.world().get_entity(kept).is_ok() && app.world().get_entity(kept_line).is_ok(), "a live window lost its contents");
        // The window goes: its contents go with it, and nothing is left.
        app.world_mut().despawn(window);
        app.update();
        assert!(app.world().get_entity(kept).is_err());
        let left = app.world_mut().query::<&DockTabContent>().iter(app.world()).count();
        assert_eq!(left, 0);
    }

    /// The frame that left a Comm panel stuck over the game: the window is
    /// closed (U or Escape at a station berth, another system's commands)
    /// in the same frame its tab is redrawn, and the closing is applied
    /// first. The redraw's contents then have no parent. This runs the real
    /// redraw through exactly that order, checks that it does leave them
    /// behind, and that the sweep then clears every last node.
    #[test]
    fn a_window_closed_as_its_tab_redraws_leaves_nothing() {
        use crate::resources::DockTerms;
        use bevy::ecs::schedule::ScheduleBuildSettings;
        fn close_on_the_second_frame(mut commands: Commands, windows: Query<Entity, With<DockingOverlay>>, mut frame: Local<u32>) {
            *frame += 1;
            if *frame == 2 {
                for w in &windows {
                    commands.entity(w).despawn();
                }
            }
        }
        let mut app = App::new();
        // As the game runs: a command aimed at an entity that has just gone
        // is survived, not a crash (despawn_races). That is what lets the
        // rest of the redraw go ahead and spawn its parentless contents.
        app.set_error_handler(crate::despawn_races::survive_despawned);
        app.init_resource::<Time>()
            .insert_resource(MarketEvents {
                dock_terms: Some(DockTerms { faction: None, name: "Haven".into(), standing: "Free Port", buy: 1.0, sell: 1.0 }),
                ..Default::default()
            })
            .insert_resource(crate::celestial::galaxy::generate_galaxy_map(42))
            .insert_resource(SystemStreamingManager { loaded_system: Some(0), ..default() })
            .init_resource::<Contacts>()
            .init_resource::<Jobs>()
            .init_resource::<WorldSimulation>()
            .init_resource::<BorderWar>()
            .init_resource::<FactionStanding>()
            .add_systems(Update, (close_on_the_second_frame, refresh_dock_tabs).chain());
        // Both systems' commands applied together at the end of the frame,
        // the closing first: as when two unordered systems share a frame.
        app.edit_schedule(Update, |s| {
            s.set_build_settings(ScheduleBuildSettings { auto_insert_apply_deferred: false, ..default() });
        });
        app.world_mut().resource_mut::<Contacts>().summit.hailed = true;
        let window = app.world_mut().spawn((DockingOverlay, DockTabState { tab: DockTab::Comm, tabs: true, contact: 0, item: 0 })).id();
        app.world_mut().spawn((Node::default(), DockTabPanel(DockTab::Comm), ChildOf(window)));
        let texts = |app: &mut App| app.world_mut().query::<&Text>().iter(app.world()).count();

        app.update();
        assert!(texts(&mut app) > 0, "the Comm tab drew nothing");
        // Redrawn and closed in one frame.
        app.world_mut().get_mut::<DockTabState>(window).unwrap().set_changed();
        app.update();
        assert!(app.world().get_entity(window).is_err());
        let stranded = texts(&mut app);
        assert!(stranded > 0, "nothing was left behind: this test no longer reproduces the stuck panel, find out why before trusting it");

        app.add_systems(Update, sweep_tab_contents);
        app.update();
        assert_eq!(texts(&mut app), 0, "{stranded} lines of a closed window were left on screen");
        assert_eq!(app.world_mut().query::<&DockTabContent>().iter(app.world()).count(), 0);
    }

    /// On the Comm tab with someone listed, a frame with no key pressed
    /// leaves the window unchanged: it was being marked changed every frame,
    /// which redrew the tab every frame.
    #[test]
    fn an_idle_comm_tab_is_not_redrawn_every_frame() {
        use crate::resources::{Currency, DockTerms, Inventory};
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<crate::events::ShowNotification>()
            .add_message::<jobs::SummitStepWon>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(MarketEvents {
                dock_terms: Some(DockTerms { faction: None, name: "Haven".into(), standing: "Free Port", buy: 1.0, sell: 1.0 }),
                ..Default::default()
            })
            .insert_resource(crate::celestial::galaxy::generate_galaxy_map(42))
            .insert_resource(SystemStreamingManager { loaded_system: Some(0), ..default() })
            .init_resource::<Contacts>()
            .init_resource::<Jobs>()
            .init_resource::<WorldSimulation>()
            .init_resource::<BorderWar>()
            .init_resource::<Inventory>()
            .init_resource::<FactionStanding>()
            .init_resource::<Currency>()
            .init_resource::<Seen>()
            .add_systems(Update, (dock_tab_keys, watch).chain());
        // What a system after the keys sees of the window, frame by frame:
        // the same view the redraw has.
        #[derive(Resource, Default)]
        struct Seen(Vec<bool>);
        fn watch(windows: Query<Ref<DockTabState>, With<DockingOverlay>>, mut seen: ResMut<Seen>) {
            if let Ok(state) = windows.single() {
                seen.0.push(state.is_changed());
            }
        }
        app.world_mut().resource_mut::<Contacts>().summit.hailed = true;
        app.world_mut().spawn((DockingOverlay, DockTabState { tab: DockTab::Comm, tabs: true, contact: 0, item: 0 }));
        for _ in 0..4 {
            app.update();
        }
        let seen = app.world().resource::<Seen>().0.clone();
        assert_eq!(seen, vec![true, false, false, false], "changed on the frame it opened and never again without a key");
        // And with the Abbess not yet met, talking to her over the relay
        // offers no work: the mission is to go to her.
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
        app.update();
        assert!(app.world().resource::<Jobs>().list.is_empty(), "she offered work before she had asked for anything");
        assert!(!app.world().resource::<Contacts>().summit.commissioned);
    }

    /// Docking where the story's person is opens the window on the Comm
    /// directory with them picked; anywhere else it opens on the market.
    #[test]
    fn a_starport_opens_on_who_the_story_wants() {
        use crate::resources::DockTerms;
        let galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        let capital = |f: AiShipType| galaxy.systems.iter().find(|s| s.capital && s.faction == Some(f)).unwrap().id;
        let (silence, hegemony) = (capital(AiShipType::TheSilence), capital(AiShipType::TerranHegemony));
        let open = |at: u32, owner: AiShipType, contacts: Contacts| {
            let mut app = App::new();
            app.insert_resource(MarketEvents { dock_terms: Some(DockTerms { faction: Some(owner), name: "x".into(), standing: "Neutral", buy: 1.0, sell: 1.0 }), ..Default::default() })
                .insert_resource(crate::celestial::galaxy::generate_galaxy_map(42))
                .insert_resource(SystemStreamingManager { loaded_system: Some(at), ..default() })
                .insert_resource(contacts)
                .add_systems(Update, open_on_the_story);
            let w = app.world_mut().spawn((DockingOverlay, DockTabState { tab: DockTab::Market, tabs: true, contact: 0, item: 0 })).id();
            app.update();
            *app.world().get::<DockTabState>(w).unwrap()
        };
        let mut hailed = Contacts::default();
        hailed.summit.hailed = true;
        let s = open(silence, AiShipType::TheSilence, hailed.clone());
        assert_eq!(s.tab, DockTab::Comm, "the Abbess's house opened on the market");
        let people = contacts::present_at(&galaxy, &hailed, silence, AiShipType::TheSilence);
        assert_eq!(people[s.contact].id, summit::ABBESS);
        // Nobody the story wants here: the market, as before.
        assert_eq!(open(hegemony, AiShipType::TerranHegemony, hailed).tab, DockTab::Market);
    }

    /// The military market sells at a Friendly capital and nowhere else:
    /// Enter buys the selected module into the build list for good, once.
    #[test]
    fn the_military_market_sells_to_friends_at_the_capital() {
        use crate::resources::{Currency, DockTerms};
        let galaxy = crate::celestial::galaxy::generate_galaxy_map(42);
        let capital = |f: AiShipType| galaxy.systems.iter().find(|s| s.capital && s.faction == Some(f)).unwrap().id;
        let (silence, hegemony) = (capital(AiShipType::TheSilence), capital(AiShipType::TerranHegemony));
        let terms = |f: AiShipType| MarketEvents {
            dock_terms: Some(DockTerms { faction: Some(f), name: "x".into(), standing: "Neutral", buy: 1.0, sell: 1.0 }),
            ..Default::default()
        };
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .add_message::<crate::events::ShowNotification>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(terms(AiShipType::TerranHegemony))
            .insert_resource(galaxy)
            .insert_resource(SystemStreamingManager { loaded_system: Some(hegemony), ..default() })
            .init_resource::<FactionStanding>()
            .init_resource::<Contacts>()
            .insert_resource(Currency { credits: 20_000 })
            .add_systems(Update, military_keys);
        app.world_mut().spawn((DockingOverlay, DockTabState { tab: DockTab::Military, tabs: true, contact: 0, item: 0 }));
        let enter = |app: &mut App| {
            app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Enter);
            app.update();
            let mut keys = app.world_mut().resource_mut::<ButtonInput<KeyCode>>();
            keys.release(KeyCode::Enter);
            keys.clear();
        };

        // The Hegemony start at Neutral: no sale.
        enter(&mut app);
        assert!(app.world().resource::<FactionStanding>().signatures.is_empty(), "sold to a stranger");

        // The Silence start Friendly: their capital sells.
        app.insert_resource(terms(AiShipType::TheSilence));
        app.world_mut().resource_mut::<SystemStreamingManager>().loaded_system = Some(silence);
        enter(&mut app);
        let first = signatures::of(AiShipType::TheSilence).next().unwrap();
        assert_eq!(app.world().resource::<FactionStanding>().signatures, vec![first.id.to_string()]);
        assert_eq!(app.world().resource::<Currency>().credits, 20_000 - first.price);
        // Bought once is bought.
        enter(&mut app);
        assert_eq!(app.world().resource::<Currency>().credits, 20_000 - first.price);
    }

    /// Becoming a friend while docked updates the header chip on the spot.
    #[test]
    fn the_standing_chip_follows_standing_while_docked() {
        use crate::resources::DockTerms;
        let mut app = App::new();
        app.add_plugins(MinimalPlugins)
            .init_resource::<FactionStanding>()
            .insert_resource(MarketEvents {
                dock_terms: Some(DockTerms { faction: Some(AiShipType::MerchantPrinces), name: "x".into(), standing: "Neutral", buy: 1.0, sell: 1.0 }),
                ..Default::default()
            })
            .add_systems(Update, refresh_standing_chip);
        let chip = app.world_mut().spawn((Text::new("NEUTRAL"), TextColor(Color::WHITE), DockStandingChip)).id();
        app.update();
        app.world_mut().resource_mut::<FactionStanding>().change(AiShipType::MerchantPrinces, 40.0, "test");
        app.update();
        assert_eq!(app.world().get::<Text>(chip).unwrap().0, "FRIENDLY");
        assert_eq!(app.world().resource::<MarketEvents>().dock_terms.as_ref().unwrap().standing, "Friendly");
    }
}
