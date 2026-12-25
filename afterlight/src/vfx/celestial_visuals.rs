use bevy::prelude::*;
use crate::celestial::components::*;
use super::procedural_textures::CelestialTextures;
use super::space_materials::*;

// ============================================================================
// CELESTIAL BODY VISUAL LAYERS
// Each celestial body gets multiple sprite layers for realistic appearance.
// Stars: one shader (vfx::space_materials)
// Planets: their art, night and weather over it, rings
// Black holes: center + accretion disk + outer distortion ring
// ============================================================================

/// Marks that an entity already has visual layers attached
#[derive(Component)]
pub struct HasVisualLayers;

/// How flat a ring lies. Near enough to edge-on to read as a disc seen at an
/// angle rather than as a halo around the planet.
const RING_TILT: f32 = 0.28;

/// Marker for a planet's ring layer.
#[derive(Component)]
pub struct PlanetRing;

/// Planet shadow (dark side away from star)
#[derive(Component)]
pub struct PlanetShadow;

/// Black hole accretion disk
#[derive(Component)]
pub struct AccretionDisk {
    pub rotation_speed: f32,
}

/// Black hole event horizon visual
#[derive(Component)]
pub struct EventHorizonVisual;

// ============================================================================
// ATTACH VISUAL LAYERS — runs once per entity when first seen
// ============================================================================

/// Give a body its glow, ring, atmosphere or shadow sprites, and mark it done
/// -- if it still exists when the commands land. A load or a jump clears the
/// system's bodies the same frame a fresh one can first be seen, and adding a
/// child to a despawned body panicked the game (it did, once, mid-load beside
/// a capital world). The orphaned layers go with it.
fn attach_layers(commands: &mut Commands, body: Entity, layers: Vec<Entity>) {
    commands.queue(move |world: &mut World| {
        if let Ok(mut body) = world.get_entity_mut(body) {
            body.insert(HasVisualLayers);
            body.add_children(&layers);
        } else {
            for layer in layers {
                if let Ok(e) = world.get_entity_mut(layer) {
                    e.despawn();
                }
            }
        }
    });
}

/// Give a star its face (assets/shaders/sun.wgsl) in place of the flat disc
/// it is spawned as.
pub fn attach_star_visuals(
    mut commands: Commands,
    star_query: Query<(Entity, &CelestialBody, &Star), Without<HasVisualLayers>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut suns: ResMut<Assets<SunMaterial>>,
) {
    for (entity, body, star) in star_query.iter() {
        let face = commands.spawn((
            Mesh2d(meshes.add(Rectangle::from_length(body.radius * SUN_QUAD * 2.0))),
            MeshMaterial2d(suns.add(sun_material(star.size_class, body.radius, looks_seed(body)))),
            Transform::default(),
            SunFace,
        )).id();
        commands.entity(entity).try_remove::<Sprite>();
        attach_layers(&mut commands, entity, vec![face]);
    }
}

/// Give a planet its rings, and what moves over it: night, weather, air
/// (assets/shaders/planet_ring.wgsl, planet_air.wgsl).
pub fn attach_planet_visuals(
    mut commands: Commands,
    planet_query: Query<(Entity, &CelestialBody, &Planet), Without<HasVisualLayers>>,
    mut meshes: ResMut<Assets<Mesh>>,
    mut airs: ResMut<Assets<AirMaterial>>,
    mut rings: ResMut<Assets<RingMaterial>>,
) {
    for (entity, body, planet) in planet_query.iter() {
        let radius = body.radius;
        let seed = looks_seed(body);
        // Under a capital's city lights, which are 0.01 over the planet.
        let air = commands.spawn((
            Mesh2d(meshes.add(Rectangle::from_length(radius * AIR_QUAD * 2.0))),
            MeshMaterial2d(airs.add(air_material(planet, seed))),
            Transform::from_xyz(0.0, 0.0, 0.004),
            PlanetShadow,
        )).id();
        let mut layers = vec![air];
        if planet.has_rings {
            layers.push(commands.spawn((
                Mesh2d(meshes.add(Rectangle::new(radius * RING_QUAD * 2.0, radius * RING_QUAD * 2.0 * RING_TILT))),
                MeshMaterial2d(rings.add(ring_material(planet.planet_type, RING_TILT, seed))),
                Transform::from_xyz(0.0, 0.0, 0.02),
                PlanetRing,
            )).id());
        }
        attach_layers(&mut commands, entity, layers);
    }
}

/// Attach visual layers to black holes
pub fn attach_black_hole_visuals(
    mut commands: Commands,
    bh_query: Query<(Entity, &CelestialBody, &BlackHole), Without<HasVisualLayers>>,
    textures: Res<CelestialTextures>,
) {
    for (entity, _body, bh) in bh_query.iter() {
        // Event horizon — pitch black center
        let horizon = commands.spawn((
            (Sprite {
                    image: textures.solid.clone(),
                    color: Color::srgba(0.0, 0.0, 0.0, 1.0),
                    custom_size: Some(Vec2::splat(bh.event_horizon_radius * 2.0)),
                    ..default()
                }, Transform::from_xyz(0.0, 0.0, 0.02)),
            EventHorizonVisual,
        )).id();

        // Accretion disk — spinning orange/red ring
        let disk_inner = commands.spawn((
            (Sprite {
                    image: textures.glow.clone(),
                    color: Color::srgba(0.9, 0.4, 0.1, 0.6),
                    custom_size: Some(Vec2::new(bh.accretion_disk_radius * 2.5, bh.accretion_disk_radius * 0.4)),
                    ..default()
                }, Transform::from_xyz(0.0, 0.0, -0.02)),
            AccretionDisk { rotation_speed: 0.5 },
        )).id();

        // Outer accretion glow
        let disk_outer = commands.spawn((
            (Sprite {
                    image: textures.glow.clone(),
                    color: Color::srgba(0.6, 0.15, 0.05, 0.25),
                    custom_size: Some(Vec2::new(bh.accretion_disk_radius * 4.0, bh.accretion_disk_radius * 0.8)),
                    ..default()
                }, Transform::from_xyz(0.0, 0.0, -0.05)),
            AccretionDisk { rotation_speed: 0.3 },
        )).id();

        // Gravitational distortion ring — faint purple/blue outer halo
        let distortion = commands.spawn(
            (Sprite {
                    image: textures.glow.clone(),
                    color: Color::srgba(0.2, 0.1, 0.3, 0.08),
                    custom_size: Some(Vec2::splat(bh.accretion_disk_radius * 6.0)),
                    ..default()
                }, Transform::from_xyz(0.0, 0.0, -0.1)),
        ).id();

        attach_layers(&mut commands, entity, vec![horizon, disk_inner, disk_outer, distortion]);
    }
}

// ============================================================================
// ANIMATION SYSTEMS
// ============================================================================

/// Spinning accretion disk
pub fn animate_black_hole_disk(
    time: Res<Time>,
    mut disk_query: Query<(&AccretionDisk, &mut Transform)>,
) {
    let dt = time.delta_secs();
    for (disk, mut transform) in disk_query.iter_mut() {
        transform.rotation *= Quat::from_rotation_z(disk.rotation_speed * dt);
    }
}

/// Turns each planet on its axis while its ring stays level and its night
/// side stays facing away from the star.
///
/// Children inherit their parent's rotation, so spinning the planet entity
/// alone would carry the ring and the night round with it. Each frame the ring
/// is given the inverse rotation, and the night is turned so its +x points
/// away from the star. The surface rotates; the light does not.
///
/// The night used to be a dark disc the size of the planet pushed half a
/// radius away from the star, and the half of it that wasn't over the planet
/// hung beside it in open space. It's a shader now, and stays on the globe.
pub fn spin_and_light_planets(
    time: Res<Time>,
    mut planets: Query<(&PlanetSpin, &mut Transform, &OrbitalPath, &Children)>,
    stars: Query<&GlobalTransform>,
    mut layers: Query<
        (&mut Transform, Has<PlanetShadow>),
        (Or<(With<PlanetRing>, With<PlanetShadow>)>, Without<PlanetSpin>),
    >,
) {
    let dt = time.delta_secs();
    for (spin, mut transform, orbit, children) in planets.iter_mut() {
        transform.rotate_z(spin.rate * dt);
        let unspin = transform.rotation.inverse();

        // Direction from the star out through the planet, in world space.
        let away = stars
            .get(orbit.parent)
            .map(|star| (transform.translation.truncate() - star.translation().truncate()).normalize_or(Vec2::X))
            .unwrap_or(Vec2::X);

        for child in children.iter() {
            let Ok((mut layer, is_night)) = layers.get_mut(child) else { continue };
            layer.rotation = if is_night { unspin * Quat::from_rotation_z(away.to_angle()) } else { unspin };
        }
    }
}

#[cfg(test)]
mod spin_tests {
    use super::*;

    /// No `MinimalPlugins`: its TimePlugin rewrites `Time` from the wall
    /// clock every update and would discard the delta these tests advance by.
    ///
    /// Running the system at all is the first thing under test. Bevy checks
    /// query conflicts when a system is INITIALISED, not when it compiles, so
    /// two queries overlapping on `&mut Transform` would sail through
    /// `cargo check` and panic with B0001 on the first frame of a real game.
    fn app() -> (App, Entity, Entity, Entity, Entity) {
        let mut app = App::new();
        app.init_resource::<Time>();
        app.add_systems(Update, spin_and_light_planets);

        // Star at the origin. GlobalTransform is set by hand because without
        // TransformPlugin nothing propagates it.
        let star = app
            .world_mut()
            .spawn((Transform::default(), GlobalTransform::default()))
            .id();

        // Planet due east of the star, so "away from the star" is +X.
        let planet = app
            .world_mut()
            .spawn((
                Transform::from_xyz(100_000.0, 0.0, -0.9),
                CelestialBody {
                    body_type: CelestialBodyType::Planet,
                    mass: 1_000.0,
                    radius: 20_000.0,
                    name: "Test".into(),
                },
                OrbitalPath {
                    parent: star,
                    semi_major_axis: 100_000.0,
                    eccentricity: 0.0,
                    phase: 0.0,
                    period: 1_000.0,
                    clockwise: false,
                },
                PlanetSpin { rate: 1.0 },
            ))
            .id();

        let shadow = app
            .world_mut()
            .spawn((Transform::from_xyz(0.0, 0.0, 0.01), PlanetShadow, ChildOf(planet)))
            .id();
        let ring = app
            .world_mut()
            .spawn((Transform::from_xyz(0.0, 0.0, -0.08), PlanetRing, ChildOf(planet)))
            .id();

        (app, star, planet, shadow, ring)
    }

    fn step(app: &mut App, seconds: f32) {
        app.world_mut()
            .resource_mut::<Time>()
            .advance_by(std::time::Duration::from_secs_f32(seconds));
        app.update();
    }

    #[test]
    fn the_planet_actually_turns() {
        let (mut app, _, planet, _, _) = app();
        step(&mut app, 0.5);
        let turned = app.world().get::<Transform>(planet).unwrap().rotation;
        let (_, angle) = turned.to_axis_angle();
        assert!(angle > 0.4, "planet turned only {angle} rad in half a second at 1 rad/s");
    }

    /// Inheriting the planet's rotation would spin the ring round with it.
    /// Its world orientation must stay level however far the planet turns.
    #[test]
    fn the_ring_stays_level() {
        let (mut app, _, planet, _, ring) = app();
        for _ in 0..20 {
            step(&mut app, 0.25);
        }
        let parent = app.world().get::<Transform>(planet).unwrap().rotation;
        let local = app.world().get::<Transform>(ring).unwrap().rotation;
        let world = parent * local;
        assert!(
            world.angle_between(Quat::IDENTITY) < 1e-3,
            "ring has tilted {} rad in world space -- it is spinning with the planet",
            world.angle_between(Quat::IDENTITY)
        );
    }

    /// The night side points away from the star in WORLD space, no matter
    /// how far the body has turned beneath it.
    #[test]
    fn the_night_side_faces_away_from_the_star() {
        let (mut app, _, planet, shadow, _) = app();
        for _ in 0..13 {
            step(&mut app, 0.37);
        }
        let parent = *app.world().get::<Transform>(planet).unwrap();
        let local = *app.world().get::<Transform>(shadow).unwrap();

        // Star at origin, planet at +X, so away from the star is +X.
        let dir = (parent.rotation * local.rotation * Vec3::X).truncate();
        assert!(dir.dot(Vec2::X) > 0.999, "night side points {dir}, not away from the star (+X)");
        // And it is on the planet, not beside it.
        assert_eq!(local.translation.truncate(), Vec2::ZERO);
    }

    /// The shadow keeps its own depth: it must stay drawn above the planet
    /// body, or the night side vanishes behind the surface.
    #[test]
    fn the_shadow_keeps_its_layer() {
        let (mut app, _, _, shadow, _) = app();
        step(&mut app, 1.0);
        let z = app.world().get::<Transform>(shadow).unwrap().translation.z;
        assert_eq!(z, 0.01, "repositioning the shadow moved it to z={z}");
    }
}
