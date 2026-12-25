pub mod space_materials;
pub mod space_life;
pub mod celestial_visuals;
pub mod particles;
pub mod screen_effects;
pub mod block_visuals;
pub mod hull_seams;
pub mod ship_roof;
pub mod roof_mesh;
pub mod warp_light;
pub mod roof_wear;
pub mod paint_gen;
pub mod interior_light;
pub mod module_glow;
pub mod path_lights;
pub mod deck;
pub mod far_view;
pub mod far_art;
pub mod block_height;
pub mod starfield;
pub mod procedural_textures;
pub mod debris;
pub mod effect_textures;
pub mod fire_light;

use bevy::prelude::*;
use crate::states::GameState;

/// Hang `kids` under `parent` as the commands are applied -- or, if `parent`
/// was despawned earlier in the same batch of commands, despawn them.
///
/// A system that finds a ship and queues sprites onto it with `ChildOf(ship)`
/// races whatever despawns ships (streaming, wrecks, jumps): when the despawn
/// is applied first, every sprite arrives with a parent that's gone. Bevy warns
/// once per sprite -- hundreds in one burst on arrival -- and leaves them
/// loose in the world, drawn at their ship-local spots round the origin.
pub fn adopt_or_drop(commands: &mut Commands, parent: Entity, kids: Vec<Entity>) {
    if kids.is_empty() {
        return;
    }
    commands.queue(move |world: &mut World| {
        if let Ok(mut p) = world.get_entity_mut(parent) {
            p.add_children(&kids);
        } else {
            for kid in kids {
                if let Ok(e) = world.get_entity_mut(kid) {
                    e.despawn();
                }
            }
        }
    });
}

pub struct VfxPlugin;

impl Plugin for VfxPlugin {
    fn build(&self, app: &mut App) {
        app
            .add_plugins(fire_light::FireLightPlugin)
            .add_systems(Startup, (
                procedural_textures::generate_celestial_textures,
                effect_textures::load_effect_textures,
            ))
            .add_systems(
                Update,
                (
                    celestial_visuals::animate_black_hole_disk,
                    particles::spawn_breach_particles,
                    particles::update_particles,
                    particles::update_blasts,
                    debris::spawn_block_debris,
                    debris::update_debris,
                    screen_effects::update_screen_effects,
                ).run_if(in_state(GameState::Exploring)),
            )
            // Spawn visual layers when celestial bodies are created
            .add_systems(
                Update,
                (
                    celestial_visuals::attach_star_visuals,
                    celestial_visuals::attach_planet_visuals,
                    celestial_visuals::attach_black_hole_visuals,
                    // After orbits move the planets, so the night side is
                    // aimed from where the planet is this frame, not last.
                    celestial_visuals::spin_and_light_planets
                        .after(crate::celestial::orbits::update_orbital_positions),
                ).run_if(in_state(GameState::Exploring)),
            )
            // Block visuals DISABLED: this bolted crude colored-rectangle
            // silhouettes (barrel stubs, cores, rails) onto every module to
            // give the old flat-placeholder art some shape. Every module now
            // has a real detailed sprite, so these overlays just clashed —
            // "old graphics on top of the new ones". Left in the tree
            // commented rather than deleted in case a per-module overlay is
            // wanted again later.
            // .add_systems(Update, block_visuals::attach_block_visuals)
            // Parallax starfield — menu, docked and exploring, so the void
            // reads as space and motion is always perceptible. The menu was
            // excluded and so opened on text over a flat colour, with the
            // starfield the game already draws sitting one state away.
            // Hull tiles pick their own seams from their neighbours. Visual
            // only, and gated internally on the live tile count, so it costs
            // an archetype scan on the frames where nothing was built or shot.
            // The inside of every ship lit up from its dark art.
            .add_systems(Update, interior_light::light_interiors)
            // The modules' lights glow in their system's colour.
            .add_plugins(bevy::sprite_render::Material2dPlugin::<module_glow::GlowMaterial>::default())
            .add_plugins(bevy::sprite_render::Material2dPlugin::<module_glow::HaloMaterial>::default())
            .add_systems(Update, (module_glow::add_module_glow, module_glow::put_out_module_glow))
            // Suns, planets' weather, rings and nebulas; small signs of life.
            .add_plugins((space_materials::SpaceMaterialsPlugin, space_life::SpaceLifePlugin))
            // Path lights at the walkways' turns and junctions.
            .add_systems(Update, path_lights::lay_path_lights)
            // Corridors, open deck and rooms told apart.
            .add_systems(Update, deck::lay_deck)
            // Zoomed out, the ship shows plating instead of its insides.
            .add_systems(
                Update,
                (
                    ship_roof::toggle_see_inside.before(crate::ui::pressure_overlay::toggle_pressure_overlay),
                    ship_roof::update_ai_ship_roofs,
                    ship_roof::raise_weapons_over_roof,
                )
                    .chain()
                    .run_if(in_state(GameState::Exploring)),
            )
            // Your ship's roof: in flight, and in the builder for paint mode
            // alone (building::paint_mode), painted as you paint it.
            .add_systems(
                Update,
                (
                    ship_roof::repaint_on_paint_change,
                    ship_roof::update_ship_roof,
                    ship_roof::fit_roofs.after(ship_roof::update_ai_ship_roofs),
                    ship_roof::update_section_roofs,
                    ship_roof::hide_wreckage_under_roof,
                    ship_roof::dress_angled_armour,
                    ship_roof::paint_guns,
                )
                    .chain()
                    .after(ship_roof::toggle_see_inside)
                    .run_if(in_state(GameState::Exploring).or_else(in_state(GameState::StationDocked))),
            )
            .init_resource::<ship_roof::SeeInside>()
            // Hits that don't break a block still mark the roof over it.
            .init_resource::<roof_wear::WearImages>()
            .add_systems(
                Update,
                roof_wear::wear_roofs
                    .after(ship_roof::update_ai_ship_roofs)
                    .run_if(in_state(GameState::Exploring).or_else(in_state(GameState::StationDocked))),
            )
            .add_systems(Update, roof_wear::fade_wear.after(roof_wear::wear_roofs))
            // The warp seen from outside (vfx::warp_light).
            .init_resource::<warp_light::WarpLight>()
            .add_systems(Update, (warp_light::warp_dash_test_hook, warp_light::warp_light).chain().run_if(in_state(GameState::Exploring)))
            .add_systems(PostUpdate, warp_light::face_the_jump.before(bevy::transform::TransformSystems::Propagate).run_if(in_state(GameState::Exploring)))
            .add_systems(OnExit(GameState::Exploring), (ship_roof::clear_ship_roof, ship_roof::lower_weapons))
            // Far out, every enemy carries its faction and class.
            .add_systems(
                Update,
                (far_view::attach_far_view, far_view::measure_far_view, far_view::show_far_view)
                    .chain()
                    .run_if(in_state(GameState::Exploring)),
            )
            .register_required_components::<crate::components::Ship, ship_roof::Scars>()
            .register_required_components::<crate::ai_ship::components::AiShip, ship_roof::Scars>()
            .add_systems(Update, ship_roof::note_scars.before(ship_roof::update_ship_roof).run_if(in_state(GameState::Exploring)))
            .add_systems(Update, far_view::label_ships.run_if(in_state(GameState::Exploring)))
            .add_systems(OnExit(GameState::Exploring), far_view::clear_far_labels)
            // Further out still, each ship and turret is one baked picture
            // of itself instead of hundreds of tiny blocks.
            .add_systems(
                Update,
                (far_art::attach_far_art, far_art::bake_far_art, far_art::show_far_art)
                    .chain()
                    // After the roof is laid for this frame's losses, so the
                    // picture is patched the frame a block goes.
                    .after(ship_roof::hide_wreckage_under_roof)
                    .after(ship_roof::update_ai_ship_roofs)
                    .run_if(in_state(GameState::Exploring)),
            )
            .add_systems(OnExit(GameState::Exploring), far_art::clear_far_art)
            // Tall blocks (towers, masts, guns) cast a shadow, so they read as
            // standing up off the hull. Wherever ships are drawn: the berth
            // and the builder show the ship too.
            .add_systems(
                PostUpdate,
                (block_height::attach_height_shadows, block_height::place_height_shadows)
                    .chain()
                    .before(bevy::transform::TransformSystems::Propagate),
            )
            .add_systems(
                Update,
                hull_seams::update_hull_seams.run_if(
                    in_state(GameState::Exploring).or_else(in_state(GameState::StationDocked))
                ),
            )
            .add_systems(
                Update,
                (
                    starfield::spawn_starfield,
                    // Scrolls by how far the camera moved, so it has to see
                    // this frame's move: run before the follow and the
                    // background lagged a frame and shuddered at speed.
                    starfield::update_starfield
                        .after(starfield::spawn_starfield)
                        .after(crate::camera::camera_follow_ship),
                ).run_if(
                    in_state(GameState::Exploring)
                        .or_else(in_state(GameState::StationDocked))
                        .or_else(in_state(GameState::MainMenu))
                ),
            );
    }
}
