//! What to do next: three leads, one of them chosen.
//!
//! A new player said "I don't really know what to do nor where to go". The
//! story's line on the HUD only ever offered one thing, and when that thing
//! was out of reach there was nothing else. Now there are always three:
//!
//! - **Story**: the Summit Record's next step (narrative::summit).
//! - **Work**: the job in hand, or else the nearest starport that will let
//!   you dock, where the Comm directory has people with work.
//! - **Explore**: the next expedition record, or a place a log you read
//!   pointed at, or the nearest system you have not been to.
//!
//! Comma picks which one you are following (Shift+Comma goes back). The one
//! picked is the `Goal`: the HUD's line, the map's orange mark and the edge
//! marker all read it. The choice is saved with the run.
//!
//! (Not `leads.rs`: that module holds what each log does.)

use bevy::prelude::*;
use serde::{Deserialize, Serialize};

use crate::celestial::resources::{GalaxyMap, SystemDiscovery, SystemStreamingManager};
use crate::diplomacy::contacts::Contacts;
use crate::diplomacy::jobs::Jobs;
use crate::diplomacy::{FactionStanding, StandingTier};
use crate::states::GameState;

use super::summit::{Aim, SummitObjective};

/// The three kinds of thing to do.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum LeadKind {
    #[default]
    Story,
    Work,
    Explore,
}

impl LeadKind {
    pub const ALL: [LeadKind; 3] = [LeadKind::Story, LeadKind::Work, LeadKind::Explore];

    pub fn label(self) -> &'static str {
        match self {
            LeadKind::Story => "STORY",
            LeadKind::Work => "WORK",
            LeadKind::Explore => "EXPLORE",
        }
    }

    /// The next one round (or the one before).
    pub fn step(self, back: bool) -> LeadKind {
        let i = Self::ALL.iter().position(|k| *k == self).unwrap_or(0);
        let n = Self::ALL.len();
        Self::ALL[if back { (i + n - 1) % n } else { (i + 1) % n }]
    }
}

/// One thing to do: a short line for the leads box, and where it is.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct Lead {
    pub kind: LeadKind,
    /// What the leads box says, a few words.
    pub short: String,
    /// What the HUD line says while it is the one followed.
    pub goal: SummitObjective,
}

/// The three leads, worked out every frame from what the run knows.
#[derive(Resource, Debug, Default, PartialEq)]
pub struct Leads(pub Vec<Lead>);

impl Leads {
    pub fn get(&self, kind: LeadKind) -> Option<&Lead> {
        self.0.iter().find(|l| l.kind == kind)
    }
}

/// The lead being followed: what the HUD's line, the map's mark and the edge
/// marker point at.
#[derive(Resource, Debug, Default, Clone, PartialEq)]
pub struct Goal(pub SummitObjective);

/// What the leads are made from.
pub struct World<'a> {
    pub galaxy: &'a GalaxyMap,
    pub standing: &'a FactionStanding,
    pub work: &'a Jobs,
    /// The system you are in, if any, and where you are on the galaxy map.
    pub here: Option<u32>,
    pub at: Vec2,
    /// The next expedition record: its system and title.
    pub record: Option<(u32, &'a str)>,
    /// The logs read, by title.
    pub read: &'a [String],
}

fn name_of(galaxy: &GalaxyMap, id: u32) -> String {
    galaxy.systems.iter().find(|s| s.id == id).map_or_else(|| "somewhere".to_string(), |s| s.name.clone())
}

/// The story's lead: the Summit Record's own line.
pub fn story_lead(objective: &SummitObjective) -> Lead {
    let short = objective
        .line
        .as_deref()
        .and_then(|l| l.lines().next())
        // "SUMMIT RECORD  1 of 7   The Quiet Ones: see ..." -> what's after
        // the count, and after the step's name: the box is narrow.
        .map(|l| l.split_once("   ").map_or(l, |(_, rest)| rest))
        .map(|l| l.split_once(": ").map_or(l, |(_, rest)| rest).trim().to_string())
        .unwrap_or_else(|| "nobody has called yet".to_string());
    Lead { kind: LeadKind::Story, short, goal: objective.clone() }
}

/// Work: the job in hand (the one in the system you're in, else the
/// nearest, if several), or the nearest starport that will have you, where
/// the Comm directory has people with work.
pub fn work_lead(w: &World) -> Lead {
    let pos_of = |id: u32| w.galaxy.systems.iter().find(|s| s.id == id).map_or(Vec2::ZERO, |s| s.galaxy_pos);
    let held = w
        .work
        .active()
        .filter(|j| j.story.is_none())
        .min_by(|a, b| {
            let away = |j: &crate::diplomacy::jobs::Job| w.here != Some(j.system());
            away(a).cmp(&away(b)).then(pos_of(a.system()).distance(w.at).total_cmp(&pos_of(b.system()).distance(w.at)))
        });
    if let Some(job) = held {
        let system = job.system();
        let short = format!("{} ({}), {}", job.title, job.progress(), name_of(w.galaxy, system));
        return Lead {
            kind: LeadKind::Work,
            goal: SummitObjective { system: Some(system), line: Some(format!("WORK   {short}")), aim: super::summit::aim_of(job), tag: "work".into(), place: None },
            short,
        };
    }
    let port = w
        .galaxy
        .systems
        .iter()
        .filter(|s| !super::front::is_taken(s))
        .filter(|s| s.faction.is_some_and(|f| w.standing.tier(f) != StandingTier::Hostile))
        .min_by(|a, b| a.galaxy_pos.distance(w.at).total_cmp(&b.galaxy_pos.distance(w.at)));
    match port {
        Some(s) => {
            let short = if w.here == Some(s.id) { "ask for work at this system's starport".to_string() } else { format!("ask for work at {}", s.name) };
            let how = "Dock [F], open the services [U], and turn to the Comm directory [E].";
            Lead {
                kind: LeadKind::Work,
                goal: SummitObjective { system: Some(s.id), line: Some(format!("WORK   {short}\n{how}")), aim: Aim::Port, tag: "work".into(), place: None },
                short,
            }
        }
        None => Lead { kind: LeadKind::Work, short: "no port will have you".into(), goal: SummitObjective { line: Some("WORK   no port will have you".into()), ..default() } },
    }
}

/// Explore: the next record, then a place a log pointed at, then the
/// nearest system you have heard of and not been to.
pub fn explore_lead(w: &World) -> Lead {
    let lead = |system: u32, short: String, tag: &str| Lead {
        kind: LeadKind::Explore,
        goal: SummitObjective { system: Some(system), line: Some(format!("EXPLORE   {short}")), aim: Aim::Nowhere, tag: tag.to_string(), place: None },
        short,
    };
    if let Some((system, _)) = w.record {
        let short = if w.here == Some(system) { "a record somewhere in this system".to_string() } else { format!("a record at {}", name_of(w.galaxy, system)) };
        return lead(system, short, "record");
    }
    let unvisited = |id: u32| w.galaxy.systems.iter().find(|s| s.id == id).is_some_and(|s| s.discovery != SystemDiscovery::Visited && !super::front::is_taken(s));
    if let Some((system, line, _)) = super::leads::notes(w.galaxy, w.read).into_iter().find(|(id, _, warning)| !warning && unvisited(*id)) {
        let _ = line;
        return lead(system, format!("{}, from a log", name_of(w.galaxy, system)), "log");
    }
    let known = super::news::known_ids(w.galaxy);
    let nearest = w
        .galaxy
        .systems
        .iter()
        .filter(|s| known.contains(&s.id) && unvisited(s.id) && Some(s.id) != w.here)
        .min_by(|a, b| a.galaxy_pos.distance(w.at).total_cmp(&b.galaxy_pos.distance(w.at)));
    match nearest {
        Some(s) => lead(s.id, format!("{}, never visited", s.name), "explore"),
        None => Lead { kind: LeadKind::Explore, short: "nothing known nearby".into(), goal: SummitObjective { line: Some("EXPLORE   nothing known nearby: the map [M] shows more".into()), ..default() } },
    }
}

/// All three, story first.
pub fn leads(objective: &SummitObjective, w: &World) -> Leads {
    Leads(vec![story_lead(objective), work_lead(w), explore_lead(w)])
}

/// What's followed: the chosen lead's goal. Following the story with no
/// story yet means no goal, and the HUD shows the expedition records.
pub fn goal_of(leads: &Leads, chosen: LeadKind) -> Goal {
    Goal(leads.get(chosen).map(|l| l.goal.clone()).unwrap_or_default())
}

#[allow(clippy::too_many_arguments)]
pub fn update_leads(
    objective: Res<SummitObjective>,
    contacts: Res<Contacts>,
    galaxy: Res<GalaxyMap>,
    standing: Res<FactionStanding>,
    work: Res<Jobs>,
    streaming: Res<SystemStreamingManager>,
    expedition: Res<super::expedition::Expedition>,
    stats: Res<crate::resources::Statistics>,
    mut out: (ResMut<Leads>, ResMut<Goal>),
) {
    let w = World {
        galaxy: &galaxy,
        standing: &standing,
        work: &work,
        here: streaming.loaded_system,
        at: streaming.current_galaxy_pos,
        record: expedition.next,
        read: &stats.logs_found,
    };
    let now = leads(&objective, &w);
    let goal = goal_of(&now, contacts.story.lead);
    if *out.0 != now {
        *out.0 = now;
    }
    if *out.1 != goal {
        *out.1 = goal;
    }
}

/// Comma: follow the next lead (Shift+Comma: the one before).
fn pick_lead(keyboard: Res<ButtonInput<KeyCode>>, mut contacts: ResMut<Contacts>) {
    if !keyboard.just_pressed(KeyCode::Comma) {
        return;
    }
    let back = keyboard.any_pressed([KeyCode::ShiftLeft, KeyCode::ShiftRight]);
    let next = contacts.story.lead.step(back);
    contacts.story.lead = next;
    info!("LEAD: following {}", next.label());
}

// ---------------------------------------------------------------------------
// The leads box, at the top of the HUD's right-hand column
// ---------------------------------------------------------------------------

#[derive(Component)]
pub struct LeadsBox;

#[derive(Component)]
struct LeadsLine(usize);

/// The leads box goes at the top of the right-hand column, above the
/// messages (and above the old contract tracker, hidden by default).
fn spawn_leads_box(mut commands: Commands, column: Query<Entity, With<crate::ui::RightColumn>>) {
    use crate::ui::theme::{ThemeColors, ThemeFonts};
    let rows = commands
        .spawn((
            Node {
                max_width: Val::Px(360.0),
                min_width: Val::Px(300.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(2.0),
                padding: UiRect::axes(Val::Px(10.0), Val::Px(7.0)),
                border: UiRect::left(Val::Px(3.0)),
                ..default()
            },
            BackgroundColor(ThemeColors::BG_PANEL.with_alpha(0.85)),
            BorderColor::all(ThemeColors::ACCENT_ORANGE),
            ZIndex(50),
            LeadsBox,
        ))
        .with_children(|b| {
            b.spawn((
                Text::new("LEADS     [,] next lead   [/] set course"),
                TextFont { font_size: FontSize::Px(ThemeFonts::CAPTION), ..default() },
                TextColor(ThemeColors::TEXT_MUTED),
            ));
            for i in 0..LeadKind::ALL.len() {
                b.spawn((Text::new(""), TextFont { font_size: FontSize::Px(13.0), ..default() }, TextColor(ThemeColors::TEXT_SECONDARY), LeadsLine(i)));
            }
        })
        .id();
    if let Ok(column) = column.single() {
        commands.entity(column).insert_children(0, &[rows]);
    }
}

fn despawn_leads_box(mut commands: Commands, boxes: Query<Entity, With<LeadsBox>>) {
    for e in &boxes {
        commands.entity(e).despawn();
    }
}

/// The lines, the followed one lit.
pub fn box_lines(leads: &Leads, chosen: LeadKind) -> Vec<(String, bool)> {
    leads.0.iter().map(|l| (format!("{} {:<8} {}", if l.kind == chosen { ">" } else { " " }, l.kind.label(), l.short), l.kind == chosen)).collect()
}

fn refresh_leads_box(tutorial: Option<Res<crate::tutorial::Tutorial>>, mut boxes: Query<&mut Node, With<LeadsBox>>, leads: Res<Leads>, contacts: Res<Contacts>, mut lines: Query<(&LeadsLine, &mut Text, &mut TextColor)>) {
    use crate::ui::theme::ThemeColors;
    for mut node in &mut boxes {
        let display = if tutorial.as_ref().is_some_and(|t| t.active) { Display::None } else { Display::Flex };
        if node.display != display { node.display = display; }
    }
    let want = box_lines(&leads, contacts.story.lead);
    for (line, mut text, mut color) in &mut lines {
        let Some((words, lit)) = want.get(line.0) else { continue };
        if text.0 != *words {
            text.0 = words.clone();
        }
        let c = if *lit { ThemeColors::ACCENT_ORANGE } else { ThemeColors::TEXT_SECONDARY };
        if color.0 != c {
            color.0 = c;
        }
    }
}

pub struct DirectionPlugin;

impl Plugin for DirectionPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Leads>()
            .init_resource::<Goal>()
            .add_systems(
                Update,
                (pick_lead.run_if(in_state(GameState::Exploring).or_else(in_state(GameState::StationDocked)).or_else(in_state(GameState::Docked))), update_leads)
                    .chain()
                    .after(super::summit::update_objective)
                    .before(super::summit::place_story_target),
            )
            .add_systems(OnEnter(GameState::Exploring), spawn_leads_box.after(crate::contracts::ui::spawn_contract_hud))
            .add_systems(OnExit(GameState::Exploring), despawn_leads_box)
            .add_systems(Update, refresh_leads_box.run_if(in_state(GameState::Exploring)));
    }
}

#[cfg(test)]
mod direction_tests {
    use super::*;
    use crate::ai_ship::components::AiShipType;
    use crate::diplomacy::jobs::{Job, JobKind, JobStatus};

    fn galaxy() -> GalaxyMap {
        crate::celestial::galaxy::generate_galaxy_map(42)
    }

    fn world<'a>(galaxy: &'a GalaxyMap, standing: &'a FactionStanding, work: &'a Jobs, record: Option<(u32, &'a str)>, read: &'a [String]) -> World<'a> {
        World { galaxy, standing, work, here: Some(0), at: Vec2::ZERO, record, read }
    }

    /// Whatever the run, there are three leads, in order, each with words;
    /// and the goal is the chosen one's.
    #[test]
    fn there_are_always_three_leads() {
        let g = galaxy();
        let standing = FactionStanding::default();
        let work = Jobs::default();
        for objective in [SummitObjective::default(), SummitObjective { system: Some(3), line: Some("SUMMIT RECORD  0 of 7   the Abbess wants you, at Morrow".into()), ..default() }] {
            let l = leads(&objective, &world(&g, &standing, &work, None, &[]));
            assert_eq!(l.0.iter().map(|x| x.kind).collect::<Vec<_>>(), LeadKind::ALL.to_vec());
            for x in &l.0 {
                assert!(!x.short.is_empty() && x.short.is_ascii(), "{:?}", x);
            }
        }
        let objective = SummitObjective { system: Some(3), line: Some("SUMMIT RECORD  0 of 7   the Abbess wants you, at Morrow".into()), ..default() };
        let l = leads(&objective, &world(&g, &standing, &work, None, &[]));
        assert_eq!(l.get(LeadKind::Story).unwrap().short, "the Abbess wants you, at Morrow");
        let step = SummitObjective { system: Some(3), line: Some("SUMMIT RECORD  1 of 7   Salvage Rights: see Dispatcher Maren Holt at Halcyon".into()), ..default() };
        assert_eq!(story_lead(&step).short, "see Dispatcher Maren Holt at Halcyon");
        assert_eq!(goal_of(&l, LeadKind::Story).0, objective);
        assert_eq!(goal_of(&l, LeadKind::Work).0, l.get(LeadKind::Work).unwrap().goal);
        // Round and round, both ways.
        assert_eq!(LeadKind::Story.step(false), LeadKind::Work);
        assert_eq!(LeadKind::Explore.step(false), LeadKind::Story);
        assert_eq!(LeadKind::Story.step(true), LeadKind::Explore);
    }

    /// Work is the job in hand, and its system; with none, the nearest port
    /// that will have you, never one that counts you hostile.
    #[test]
    fn work_points_at_the_job_in_hand_else_a_port() {
        let g = galaxy();
        let mut standing = FactionStanding::default();
        let none = Jobs::default();
        let port = work_lead(&world(&g, &standing, &none, None, &[]));
        let system = port.goal.system.expect("no port at all");
        let owner = g.systems.iter().find(|s| s.id == system).unwrap().faction.unwrap();
        assert_ne!(standing.tier(owner), StandingTier::Hostile);
        assert_eq!(port.goal.aim, Aim::Port);
        assert!(port.goal.line.as_ref().unwrap().contains("Comm directory"));
        // That faction turns on you: another port.
        let v = standing.value(owner);
        standing.change(owner, -90.0 - v, "test");
        let other = work_lead(&world(&g, &standing, &none, None, &[]));
        let owner2 = g.systems.iter().find(|s| Some(s.id) == other.goal.system).unwrap().faction.unwrap();
        assert_ne!(owner2, owner);
        // A job in hand wins, and the line names it.
        let mut work = Jobs::default();
        work.push(Job {
            id: 0,
            giver: "x".into(),
            faction: AiShipType::TerranHegemony,
            kind: JobKind::Survey { system: 7, seconds: 0.0 },
            title: "Survey Kestrel".into(),
            brief: String::new(),
            reward: 300,
            status: JobStatus::Active,
            story: None,
        });
        let job = work_lead(&world(&g, &standing, &work, None, &[]));
        assert_eq!(job.goal.system, Some(7));
        assert!(job.short.contains("Survey Kestrel"), "{}", job.short);
    }

    /// With three jobs in three systems, the one in the system you're in is
    /// the one shown, wherever the others are.
    #[test]
    fn in_a_jobs_system_that_job_is_the_work() {
        let g = galaxy();
        let standing = FactionStanding::default();
        let ids: Vec<u32> = g.systems.iter().map(|s| s.id).take(3).collect();
        let mut work = Jobs::default();
        for (n, id) in ids.iter().enumerate() {
            work.push(Job {
                id: n as u32,
                giver: "x".into(),
                faction: AiShipType::TerranHegemony,
                kind: JobKind::Survey { system: *id, seconds: 0.0 },
                title: format!("Survey {n}"),
                brief: String::new(),
                reward: 300,
                status: JobStatus::Active,
                story: None,
            });
        }
        // Stood at the first system's spot on the map, but in the third.
        let at = g.systems.iter().find(|s| s.id == ids[0]).unwrap().galaxy_pos;
        for here in &ids {
            let w = World { galaxy: &g, standing: &standing, work: &work, here: Some(*here), at, record: None, read: &[] };
            assert_eq!(work_lead(&w).goal.system, Some(*here));
        }
    }

    /// Explore: the next record first; with none, a place a read log pointed
    /// at; else the nearest system heard of and not visited.
    #[test]
    fn explore_prefers_the_record_then_a_note_then_the_unknown() {
        let g = galaxy();
        let standing = FactionStanding::default();
        let work = Jobs::default();
        let record = explore_lead(&world(&g, &standing, &work, Some((5, "Some Log")), &[]));
        assert_eq!((record.goal.system, record.goal.tag.as_str()), (Some(5), "record"));
        let unknown = explore_lead(&world(&g, &standing, &work, None, &[]));
        let target = unknown.goal.system.expect("nothing to explore in a fresh galaxy");
        let sys = g.systems.iter().find(|s| s.id == target).unwrap();
        assert_ne!(sys.discovery, SystemDiscovery::Visited);
        assert_ne!(target, 0, "Haven offered as somewhere new");
        // A note from a read log comes before the merely unvisited, when it
        // points somewhere not yet visited.
        let titles: Vec<String> = crate::narrative::logs::LOG_ENTRIES.iter().map(|e| e.title.to_string()).collect();
        let notes = crate::narrative::leads::notes(&g, &titles);
        if let Some((id, _, _)) = notes.iter().find(|(id, _, warning)| !warning && g.systems.iter().any(|s| s.id == *id && s.discovery != SystemDiscovery::Visited)) {
            let from_log = explore_lead(&world(&g, &standing, &work, None, &titles));
            assert_eq!(from_log.goal.system, Some(*id));
            assert_eq!(from_log.goal.tag, "log");
        }
    }

    /// The chosen lead is what the HUD, the map and the marker are given,
    /// and Comma moves the choice on.
    #[test]
    fn the_selected_lead_drives_the_line_mark_and_marker() {
        let mut app = App::new();
        let mut objective = SummitObjective::default();
        objective.system = Some(3);
        objective.line = Some("SUMMIT RECORD  0 of 7   the Abbess wants you, at Morrow".into());
        app.insert_resource(galaxy())
            .insert_resource(objective.clone())
            .init_resource::<Contacts>()
            .init_resource::<FactionStanding>()
            .init_resource::<Jobs>()
            .insert_resource(SystemStreamingManager { loaded_system: Some(0), ..default() })
            .init_resource::<super::super::expedition::Expedition>()
            .init_resource::<crate::resources::Statistics>()
            .init_resource::<Leads>()
            .init_resource::<Goal>()
            .init_resource::<ButtonInput<KeyCode>>()
            .add_systems(Update, (pick_lead, update_leads).chain());
        app.update();
        assert_eq!(app.world().resource::<Goal>().0, objective, "the story isn't followed by default");
        app.world_mut().resource_mut::<ButtonInput<KeyCode>>().press(KeyCode::Comma);
        app.update();
        let goal = app.world().resource::<Goal>().0.clone();
        assert_eq!(app.world().resource::<Contacts>().story.lead, LeadKind::Work);
        assert!(goal.line.as_ref().unwrap().starts_with("WORK"), "{:?}", goal.line);
        assert_ne!(goal.system, objective.system.filter(|_| false));
        let lines = box_lines(app.world().resource::<Leads>(), LeadKind::Work);
        assert_eq!(lines.iter().filter(|(_, lit)| *lit).count(), 1);
        assert!(lines[1].1 && lines[1].0.contains("WORK"));
    }

    /// The choice is part of the run: it survives a save, and a save from
    /// before there was a choice follows the story.
    #[test]
    fn the_choice_survives_a_save() {
        let mut c = Contacts::default();
        c.story.lead = LeadKind::Explore;
        let back: Contacts = serde_json::from_str(&serde_json::to_string(&c).unwrap()).unwrap();
        assert_eq!(back.story.lead, LeadKind::Explore);
    }

    #[test]
    fn old_saves_select_the_story() {
        let old: Contacts = serde_json::from_str(r#"{"known":[],"story":{"errands":3}}"#).unwrap();
        assert_eq!(old.story.lead, LeadKind::Story);
    }
}
