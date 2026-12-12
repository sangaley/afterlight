//! The roof as a few meshes a ship, not a sprite a tile.
//!
//! A big ship's roof was thousands of sprites -- plates, edges, decals, angle
//! pieces -- each its own entity: half of every entity in a fleet fight, and
//! the engine walked every one of them every frame (transforms, visibility,
//! bounds) whether anything moved or not. Now the roof is laid as data
//! (`RoofQuads`, on the ship's `RoofFrame`), and drawn as one mesh for each
//! texture at each height: a few dozen entities a ship.
//!
//! Each quad is drawn exactly as its sprite was -- same art, rect, tint and
//! blending (`ColorMaterial` multiplies vertex colour by texture as sprites
//! do), the same heights, so parts, crew and guns still sort above and below
//! it as before. The far pictures (far_art) and the station looks
//! (raft_look) paint from the quads.

use bevy::asset::RenderAssetUsages;
use bevy::mesh::{Indices, PrimitiveTopology};
use bevy::platform::collections::HashMap;
use bevy::prelude::*;

use super::ship_roof::{Edge, RoofTile};

/// One plate, edge or mark of a roof: what its sprite was.
#[derive(Clone, Debug)]
pub struct RoofQuad {
    /// The default handle is plain white.
    pub image: Handle<Image>,
    /// Pixels of the image, top-down; None for all of it.
    pub rect: Option<Rect>,
    /// Its colour with the roof fully solid (the roof's fade is the mesh's).
    pub color: Color,
    pub size: Vec2,
    /// In its frame.
    pub transform: Transform,
    pub flip_x: bool,
    pub flip_y: bool,
    /// Sized and shaded again as the camera zooms and the ship turns.
    pub edge: Option<Edge>,
}

impl RoofQuad {
    pub fn from_sprite(sprite: Sprite, transform: Transform, edge: Option<Edge>) -> Self {
        RoofQuad {
            size: sprite.custom_size.unwrap_or(Vec2::ZERO),
            image: sprite.image,
            rect: sprite.rect,
            color: sprite.color,
            transform,
            flip_x: sprite.flip_x,
            flip_y: sprite.flip_y,
            edge,
        }
    }

    /// A whole image, unflipped, at `size`: an overlay quad that is no roof
    /// (the deck's shading, the path lights).
    pub fn plain(image: Handle<Image>, color: Color, size: Vec2, transform: Transform) -> Self {
        RoofQuad { image, rect: None, color, size, transform, flip_x: false, flip_y: false, edge: None }
    }

    /// The four corners in its frame: top-left, top-right, bottom-right,
    /// bottom-left.
    pub fn corners(&self) -> [Vec2; 4] {
        let half = self.size * 0.5 * self.transform.scale.truncate();
        let at = self.transform.translation.truncate();
        let rot = self.transform.rotation;
        [Vec2::new(-1.0, 1.0), Vec2::new(1.0, 1.0), Vec2::new(1.0, -1.0), Vec2::new(-1.0, -1.0)]
            .map(|d| at + (rot * (d * half).extend(0.0)).truncate())
    }
}

/// A roof laid as data: everything on a `RoofFrame` (or a station look's
/// stand-in) that used to be a sprite of its own.
#[derive(Component, Default, Debug)]
pub struct RoofQuads(pub Vec<RoofQuad>);

/// What a roof is laid into. Takes the very bundles that used to be spawned,
/// so the laying code reads as it did.
#[derive(Default)]
pub struct Roof {
    pub quads: Vec<RoofQuad>,
}

pub trait IntoRoofQuad {
    fn into_roof_quad(self) -> RoofQuad;
}

impl IntoRoofQuad for (Sprite, Transform, RoofTile, ChildOf) {
    fn into_roof_quad(self) -> RoofQuad {
        RoofQuad::from_sprite(self.0, self.1, None)
    }
}

impl IntoRoofQuad for (Sprite, Transform, RoofTile, Edge, ChildOf) {
    fn into_roof_quad(self) -> RoofQuad {
        RoofQuad::from_sprite(self.0, self.1, Some(self.3))
    }
}

impl Roof {
    pub fn spawn(&mut self, bundle: impl IntoRoofQuad) {
        self.quads.push(bundle.into_roof_quad());
    }
}

/// One of a roof's meshes.
#[derive(Component)]
pub struct RoofMesh;

/// A drawn roof: its meshes, and what they were last fitted for.
#[derive(Component)]
pub struct RoofMeshes {
    pub groups: Vec<Group>,
    /// Which group each quad is drawn in.
    pub group_of: Vec<u32>,
    pub alpha: f32,
    pub fitted: Option<(f32, Quat)>,
}

pub struct Group {
    pub entity: Entity,
    mesh: Handle<Mesh>,
    material: Handle<ColorMaterial>,
    quads: Vec<usize>,
    edges: bool,
}

impl RoofMeshes {
    /// A roof drawn in one mesh, `entity`, for tests elsewhere.
    #[cfg(test)]
    pub fn one_mesh(entity: Entity, quads: usize) -> Self {
        RoofMeshes {
            groups: vec![Group { entity, mesh: Handle::default(), material: Handle::default(), quads: (0..quads).collect(), edges: false }],
            group_of: vec![0; quads],
            alpha: 1.0,
            fitted: None,
        }
    }

    /// The mesh a quad is drawn in.
    pub fn entity_of(&self, quad: usize) -> Option<Entity> {
        self.group_of.get(quad).and_then(|g| self.groups.get(*g as usize)).map(|g| g.entity)
    }
}

/// Image size, for a rect's place on it; None while it loads.
fn size_of(images: &Assets<Image>, image: &Handle<Image>) -> Option<Vec2> {
    if *image == Handle::default() {
        return Some(Vec2::ONE);
    }
    images.get(image).map(|i| i.size().as_vec2())
}

/// Every image a roof uses has loaded (a sprite drew nothing till then).
pub fn ready(quads: &[RoofQuad], images: &Assets<Image>) -> bool {
    let mut seen: Vec<AssetId<Image>> = Vec::new();
    for q in quads {
        let id = q.image.id();
        if seen.contains(&id) {
            continue;
        }
        if size_of(images, &q.image).is_none() {
            return false;
        }
        seen.push(id);
    }
    true
}

fn uvs(q: &RoofQuad, image: Vec2) -> [[f32; 2]; 4] {
    let (mut u0, mut v0, mut u1, mut v1) = match q.rect {
        Some(r) if image.x > 0.0 && image.y > 0.0 => (r.min.x / image.x, r.min.y / image.y, r.max.x / image.x, r.max.y / image.y),
        _ => (0.0, 0.0, 1.0, 1.0),
    };
    if q.flip_x {
        std::mem::swap(&mut u0, &mut u1);
    }
    if q.flip_y {
        std::mem::swap(&mut v0, &mut v1);
    }
    [[u0, v0], [u1, v0], [u1, v1], [u0, v1]]
}

/// A group's vertices: positions (flat, the group's height is its entity's)
/// and colours.
fn fill(mesh: &mut Mesh, quads: &[RoofQuad], picked: &[usize]) {
    let mut positions = Vec::with_capacity(picked.len() * 4);
    let mut colours = Vec::with_capacity(picked.len() * 4);
    for &i in picked {
        let q = &quads[i];
        positions.extend(q.corners().map(|c| [c.x, c.y, 0.0]));
        colours.extend([q.color.to_linear().to_f32_array(); 4]);
    }
    mesh.insert_attribute(Mesh::ATTRIBUTE_POSITION, positions);
    mesh.insert_attribute(Mesh::ATTRIBUTE_COLOR, colours);
}

fn build(quads: &[RoofQuad], picked: &[usize], image: Vec2) -> Mesh {
    let mut mesh = Mesh::new(PrimitiveTopology::TriangleList, RenderAssetUsages::RENDER_WORLD | RenderAssetUsages::MAIN_WORLD);
    fill(&mut mesh, quads, picked);
    let uv: Vec<[f32; 2]> = picked.iter().flat_map(|&i| uvs(&quads[i], image)).collect();
    mesh.insert_attribute(Mesh::ATTRIBUTE_UV_0, uv);
    let mut indices = Vec::with_capacity(picked.len() * 6);
    for k in 0..picked.len() as u32 {
        let b = k * 4;
        indices.extend([b, b + 2, b + 1, b, b + 3, b + 2]);
    }
    mesh.insert_indices(Indices::U32(indices));
    mesh
}

/// All of `quads` as one mesh, each showing its whole image (rects are not
/// read): for overlays laid in one piece, whatever material draws them.
pub fn flat_mesh(quads: &[RoofQuad]) -> Mesh {
    let all: Vec<usize> = (0..quads.len()).collect();
    build(quads, &all, Vec2::ZERO)
}

/// Drawn as a sprite of `image` would be: vertex colour times texture.
pub fn sprite_material(image: &Handle<Image>) -> ColorMaterial {
    material(image, 1.0)
}

fn material(image: &Handle<Image>, alpha: f32) -> ColorMaterial {
    ColorMaterial {
        color: Color::linear_rgba(1.0, 1.0, 1.0, alpha),
        alpha_mode: bevy::sprite_render::AlphaMode2d::Blend,
        texture: (*image != Handle::default()).then(|| image.clone()),
        ..default()
    }
}

/// Draw a laid roof: one mesh for each image at each height, children of
/// `frame`. Quads keep their order within a mesh, as they were laid.
pub fn mesh_roof(
    commands: &mut Commands,
    frame: Entity,
    quads: &[RoofQuad],
    alpha: f32,
    images: &Assets<Image>,
    meshes: &mut Assets<Mesh>,
    materials: &mut Assets<ColorMaterial>,
) -> RoofMeshes {
    let mut keys: HashMap<(AssetId<Image>, u32), usize> = HashMap::default();
    let mut picks: Vec<(Handle<Image>, f32, Vec<usize>)> = Vec::new();
    let mut group_of = Vec::with_capacity(quads.len());
    for (i, q) in quads.iter().enumerate() {
        let z = q.transform.translation.z;
        let g = *keys.entry((q.image.id(), z.to_bits())).or_insert_with(|| {
            picks.push((q.image.clone(), z, Vec::new()));
            picks.len() - 1
        });
        picks[g].2.push(i);
        group_of.push(g as u32);
    }
    let groups = picks
        .into_iter()
        .map(|(image, z, picked)| {
            let size = size_of(images, &image).unwrap_or(Vec2::ONE);
            let mesh = meshes.add(build(quads, &picked, size));
            let material = materials.add(material(&image, alpha));
            let entity = commands
                .spawn((
                    Mesh2d(mesh.clone()),
                    MeshMaterial2d(material.clone()),
                    Transform::from_xyz(0.0, 0.0, z),
                    Visibility::Inherited,
                    RoofMesh,
                ))
                .id();
            let edges = picked.iter().any(|&i| quads[i].edge.is_some());
            Group { entity, mesh, material, quads: picked, edges }
        })
        .collect::<Vec<Group>>();
    // Hung on the frame only if it's still there when the commands run: a
    // roof laid again this frame despawns the old frame first, and a mesh
    // whose parent is gone would be left drawing at the world's origin.
    super::adopt_or_drop(commands, frame, groups.iter().map(|g| g.entity).collect());
    RoofMeshes { groups, group_of, alpha, fitted: None }
}

/// The edges have been fitted again: carry their new shape into the meshes
/// that hold them.
pub fn refill_edges(drawn: &RoofMeshes, quads: &[RoofQuad], meshes: &mut Assets<Mesh>) {
    for g in drawn.groups.iter().filter(|g| g.edges) {
        if let Some(mut mesh) = meshes.get_mut(&g.mesh) {
            fill(&mut mesh, quads, &g.quads);
        }
    }
}

/// The roof fades with the zoom: one colour a mesh.
pub fn fade(drawn: &mut RoofMeshes, alpha: f32, materials: &mut Assets<ColorMaterial>) {
    if (drawn.alpha - alpha).abs() <= 0.001 {
        return;
    }
    drawn.alpha = alpha;
    for g in &drawn.groups {
        if let Some(mut m) = materials.get_mut(&g.material) {
            m.color = Color::linear_rgba(1.0, 1.0, 1.0, alpha);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn quad(at: Vec3, size: Vec2, turn: f32) -> RoofQuad {
        RoofQuad {
            image: Handle::default(),
            rect: None,
            color: Color::WHITE,
            size,
            transform: Transform::from_translation(at).with_rotation(Quat::from_rotation_z(turn)),
            flip_x: false,
            flip_y: false,
            edge: None,
        }
    }

    #[test]
    fn a_quad_covers_the_square_its_sprite_did() {
        let c = quad(Vec3::new(10.0, 20.0, 0.7), Vec2::new(4.0, 2.0), 0.0).corners();
        assert_eq!(c, [Vec2::new(8.0, 21.0), Vec2::new(12.0, 21.0), Vec2::new(12.0, 19.0), Vec2::new(8.0, 19.0)]);
        // Turned a quarter, it lies the other way.
        let c = quad(Vec3::ZERO, Vec2::new(4.0, 2.0), std::f32::consts::FRAC_PI_2).corners();
        assert!(c[0].abs_diff_eq(Vec2::new(-1.0, -2.0), 1e-5), "{c:?}");
    }

    #[test]
    fn a_rect_maps_to_its_part_of_the_image_top_down() {
        let mut q = quad(Vec3::ZERO, Vec2::ONE, 0.0);
        q.rect = Some(Rect::new(128.0, 0.0, 256.0, 128.0));
        assert_eq!(uvs(&q, Vec2::splat(256.0)), [[0.5, 0.0], [1.0, 0.0], [1.0, 0.5], [0.5, 0.5]]);
        q.flip_y = true;
        assert_eq!(uvs(&q, Vec2::splat(256.0))[0], [0.5, 0.5]);
    }

    #[test]
    fn one_mesh_for_each_image_at_each_height() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Assets<Image>>().init_resource::<Assets<Mesh>>().init_resource::<Assets<ColorMaterial>>();
        let quads = vec![
            quad(Vec3::new(0.0, 0.0, 0.7), Vec2::ONE, 0.0),
            quad(Vec3::new(1.0, 0.0, 0.7), Vec2::ONE, 0.0),
            quad(Vec3::new(2.0, 0.0, 0.72), Vec2::ONE, 0.0),
        ];
        let frame = app.world_mut().spawn_empty().id();
        let drawn = app.world_mut().run_system_once(move |mut commands: Commands, images: Res<Assets<Image>>, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<ColorMaterial>>| {
            let d = mesh_roof(&mut commands, frame, &quads, 1.0, &images, &mut meshes, &mut materials);
            (d.groups.len(), d.group_of.clone())
        });
        let (groups, of) = drawn.unwrap();
        assert_eq!(groups, 2);
        assert_eq!(of, vec![0, 0, 1]);
    }

    /// A roof whose frame goes the same frame it's drawn leaves no mesh
    /// behind drawing at the world's origin.
    #[test]
    fn a_roof_drawn_as_its_frame_goes_leaves_nothing_behind() {
        let mut app = App::new();
        app.add_plugins(MinimalPlugins);
        app.init_resource::<Assets<Image>>().init_resource::<Assets<Mesh>>().init_resource::<Assets<ColorMaterial>>();
        let frame = app.world_mut().spawn(Transform::default()).id();
        let quads = vec![quad(Vec3::new(0.0, 0.0, 0.7), Vec2::ONE, 0.0)];
        app.world_mut()
            .run_system_once(move |mut commands: Commands, images: Res<Assets<Image>>, mut meshes: ResMut<Assets<Mesh>>, mut materials: ResMut<Assets<ColorMaterial>>| {
                commands.entity(frame).despawn();
                mesh_roof(&mut commands, frame, &quads, 1.0, &images, &mut meshes, &mut materials);
            })
            .unwrap();
        app.world_mut().flush();
        let left = app.world_mut().query_filtered::<(), With<RoofMesh>>().iter(app.world()).count();
        assert_eq!(left, 0, "a mesh outlived its frame");
    }

    use bevy::ecs::system::RunSystemOnce;
}
