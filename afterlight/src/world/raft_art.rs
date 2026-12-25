//! Drawing the Raft: every design it uses baked once into a painted picture,
//! on its own thread, then shown as one sprite per moored ship (and one more
//! for its lights) -- a hundred ships is a few hundred sprites, not a hundred
//! thousand blocks.
//!
//! The painting follows the previews the playtester picked: the design's own
//! block sprites as the detail, pulled toward one gunmetal so every ship in
//! the Raft looks like it belongs to the others; each hull domed and lit from
//! the upper left; its own shadow cast to the lower right; and a separate
//! layer of lit windows, portholes and red/green running lights with their
//! glow, which also spills back onto the hull round them.

use std::collections::{HashMap, HashSet};
use std::sync::{Arc, Mutex, OnceLock};

use bevy::asset::RenderAssetUsages;
use bevy::image::{CompressedImageFormats, ImageSampler, ImageType};
use bevy::prelude::*;
use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};
use rand::rngs::StdRng;
use rand::{Rng, SeedableRng};

use super::raft::{design, turn, Design, RaftPlan, CELL};

/// Picture pixels a block: about 11 m a pixel, sharp at docking zoom.
pub const PX: usize = 6;
/// Room round a hull for its shadow and glow.
const PAD: usize = 10;

/// One design, painted: the hull (with its shadow) and its lights.
pub struct Baked {
    pub body: Image,
    pub lights: Image,
    /// World size of either picture.
    pub size: Vec2,
}

// ---------------------------------------------------------------------------
// small image maths

struct Plane {
    w: usize,
    h: usize,
    v: Vec<f32>,
}

impl Plane {
    fn new(w: usize, h: usize) -> Self {
        Self { w, h, v: vec![0.0; w * h] }
    }
    fn at(&self, x: isize, y: isize) -> f32 {
        let x = x.clamp(0, self.w as isize - 1) as usize;
        let y = y.clamp(0, self.h as isize - 1) as usize;
        self.v[y * self.w + x]
    }
    /// Close to a Gaussian of radius r: three box passes each way.
    fn blur(&self, r: f32) -> Plane {
        let k = ((r * 0.6).round() as isize).max(1);
        let mut cur = Plane { w: self.w, h: self.h, v: self.v.clone() };
        for _ in 0..3 {
            for horizontal in [true, false] {
                let mut out = Plane::new(self.w, self.h);
                let n = (2 * k + 1) as f32;
                let (outer, inner) = if horizontal { (self.h, self.w) } else { (self.w, self.h) };
                for o in 0..outer {
                    let get = |i: isize| if horizontal { cur.at(i, o as isize) } else { cur.at(o as isize, i) };
                    let mut sum: f32 = (-k..=k).map(get).sum();
                    for i in 0..inner {
                        let idx = if horizontal { o * self.w + i } else { i * self.w + o };
                        out.v[idx] = sum / n;
                        sum += get(i as isize + k + 1) - get(i as isize - k);
                    }
                }
                cur = out;
            }
        }
        cur
    }
    fn shifted(&self, dx: isize, dy: isize) -> Plane {
        let mut out = Plane::new(self.w, self.h);
        for y in 0..self.h as isize {
            for x in 0..self.w as isize {
                let (sx, sy) = (x - dx, y - dy);
                if sx >= 0 && sy >= 0 && sx < self.w as isize && sy < self.h as isize {
                    out.v[y as usize * self.w + x as usize] = self.v[sy as usize * self.w + sx as usize];
                }
            }
        }
        out
    }
}

fn smoothstep(a: f32, b: f32, x: f32) -> f32 {
    let t = ((x - a) / (b - a)).clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

/// A block sprite shrunk to `PX` pixels a block (RGBA, 0..1).
struct Shrunk {
    w: usize,
    h: usize,
    px: Vec<[f32; 4]>,
}

fn shrunk(path: &'static str, px_a_block: usize) -> Option<&'static Shrunk> {
    static CACHE: OnceLock<Mutex<HashMap<(&'static str, usize), Option<&'static Shrunk>>>> = OnceLock::new();
    let cache = CACHE.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(hit) = cache.lock().ok()?.get(&(path, px_a_block)) {
        return *hit;
    }
    let made = (|| {
        let bytes = std::fs::read(format!("assets/{path}")).ok()?;
        let img = Image::from_buffer(
            &bytes,
            ImageType::Extension("png"),
            CompressedImageFormats::NONE,
            true,
            ImageSampler::Default,
            RenderAssetUsages::MAIN_WORLD,
        )
        .ok()?;
        let (sw, sh) = (img.width() as usize, img.height() as usize);
        let data = img.data.as_ref()?;
        if data.len() < sw * sh * 4 {
            return None;
        }
        let (bw, bh) = (((sw as f32 / 378.0).round() as usize).max(1), ((sh as f32 / 378.0).round() as usize).max(1));
        let (w, h) = (bw * px_a_block, bh * px_a_block);
        let mut px = vec![[0.0f32; 4]; w * h];
        for y in 0..h {
            for x in 0..w {
                let (x0, x1) = (x * sw / w, ((x + 1) * sw / w).max(x * sw / w + 1));
                let (y0, y1) = (y * sh / h, ((y + 1) * sh / h).max(y * sh / h + 1));
                let mut acc = [0.0f32; 4];
                let mut n = 0.0;
                for yy in (y0..y1).step_by(2) {
                    for xx in (x0..x1).step_by(2) {
                        let i = (yy * sw + xx) * 4;
                        let a = data[i + 3] as f32 / 255.0;
                        for c in 0..3 {
                            acc[c] += data[i + c] as f32 / 255.0 * a;
                        }
                        acc[3] += a;
                        n += 1.0;
                    }
                }
                if acc[3] > 0.0 {
                    px[y * w + x] = [acc[0] / acc[3], acc[1] / acc[3], acc[2] / acc[3], acc[3] / n];
                }
            }
        }
        Some(&*Box::leak(Box::new(Shrunk { w, h, px })))
    })();
    cache.lock().ok()?.insert((path, px_a_block), made);
    made
}

pub(crate) fn image(w: usize, h: usize, rgba: Vec<u8>) -> Image {
    Image::new(
        Extent3d { width: w as u32, height: h as u32, depth_or_array_layers: 1 },
        TextureDimension::D2,
        rgba,
        TextureFormat::Rgba8UnormSrgb,
        RenderAssetUsages::RENDER_WORLD,
    )
}

/// Paint one design turned `quarter` quarter-turns. The lighting is fixed to
/// the screen, so each turn is painted on its own.
pub fn bake(design: &Design, quarter: u8, seed: u64, theme: super::station_style::Theme) -> Baked {
    bake_at(design, quarter, seed, theme, PX)
}

/// `bake` at `px` pixels a block: the shading, shadows and glow keep their
/// size in blocks whatever the sharpness.
pub fn bake_at(design: &Design, quarter: u8, seed: u64, theme: super::station_style::Theme, px: usize) -> Baked {
    let k = px as f32 / PX as f32;
    let pad = (PAD as f32 * k).round() as usize;
    let sh = |v: f32| ((v * k).round() as isize).max(1);
    let mut rng = StdRng::seed_from_u64(seed ^ (quarter as u64) << 40);
    // Cells turned, and their box.
    let turned: Vec<(IVec2, &super::raft::DesignCell)> = design
        .cells
        .iter()
        .map(|c| (turn(c.at.as_vec2(), quarter).round().as_ivec2(), c))
        .collect();
    let min = turned.iter().fold(IVec2::MAX, |a, (p, _)| a.min(*p));
    let max = turned.iter().fold(IVec2::MIN, |a, (p, _)| a.max(*p));
    let (gw, gh) = ((max.x - min.x + 1) as usize, (max.y - min.y + 1) as usize);
    let (w, h) = (gw * px + 2 * pad, gh * px + 2 * pad);
    let idx = |x: usize, y: usize| y * w + x;

    let mut rgb = vec![[0.0f32; 3]; w * h];
    let mut mask = Plane::new(w, h);
    let mut module = Plane::new(w, h);
    let mut lift = Plane::new(w, h);
    let mut tinted = vec![false; w * h];
    let mut lit_cells: Vec<(usize, usize)> = Vec::new();
    let steel = [0.42f32, 0.45, 0.52];
    for (p, c) in &turned {
        let x0 = pad + (p.x - min.x) as usize * px;
        let y0 = pad + (max.y - p.y) as usize * px;
        let src = shrunk(c.sprite, px);
        for dy in 0..px {
            for dx in 0..px {
                let mut col = steel;
                if let Some(s) = src {
                    let (pc, pr, pw, ph) = c.part;
                    let sx = (pc as usize * px + dx) * s.w / (pw as usize * px).max(1);
                    let sy = (pr as usize * px + dy) * s.h / (ph as usize * px).max(1);
                    let v = s.px[sy.min(s.h - 1) * s.w + sx.min(s.w - 1)];
                    for k in 0..3 {
                        col[k] = steel[k] * (1.0 - v[3]) + v[k] * v[3];
                    }
                }
                if c.outer {
                    col = col.map(|v| v * 0.82);
                }
                let mut own = c.tint.is_some();
                if let (true, Some(l)) = (c.outer && c.tint.is_none(), theme.livery) {
                    // The owner's paint over the plate, as a faction paints
                    // its ships: base and accent in its own pattern.
                    let p = if l.accent_at(c.at, design.min, design.max) { l.accent } else { l.base }.to_srgba();
                    col = [col[0] * p.red * 1.6, col[1] * p.green * 1.6, col[2] * p.blue * 1.6].map(|v| v.min(1.0));
                    own = true;
                }
                if let Some(t) = c.tint {
                    col = t;
                }
                let i = idx(x0 + dx, y0 + dy);
                rgb[i] = col;
                mask.v[i] = 1.0;
                if c.module {
                    module.v[i] = 1.0;
                }
                lift.v[i] = c.lift;
                tinted[i] = own;
            }
        }
        if c.lit {
            lit_cells.push((x0, y0));
        }
    }

    // One material: the detail kept, the colour pulled to gunmetal.
    let gunmetal = [0.21 * theme.tint[0], 0.23 * theme.tint[1], 0.29 * theme.tint[2]];
    for i in 0..w * h {
        if tinted[i] {
            continue; // glass, panels, cargo keep their own colour
        }
        let c = rgb[i];
        let lum = c[0] * 0.3 + c[1] * 0.59 + c[2] * 0.11;
        for k in 0..3 {
            rgb[i][k] = c[k] * 0.45 + gunmetal[k] * (0.6 + lum * 1.2) * 0.55;
        }
    }

    // Shape: anti-aliased edge, domed body, lit from the upper left.
    let soft = mask.blur(1.0);
    let m: Vec<f32> = soft.v.iter().map(|v| smoothstep(0.42, 0.58, *v)).collect();
    let d1 = mask.blur(5.0 * k);
    let d2 = mask.blur(12.0 * k);
    let mb = module.blur(2.0 * k);
    let lb = lift.blur(2.0 * k);
    let mut height = Plane::new(w, h);
    for i in 0..w * h {
        height.v[i] = (d1.v[i] * 0.3 + d2.v[i] * 0.3 + mb.v[i] * 0.05 + lb.v[i] * 0.35) * m[i];
    }
    let hb = height.blur(1.2 * k);
    let ao = height.blur(7.0 * k);
    let cast = height.blur(2.0 * k).shifted(sh(5.0), sh(5.0));
    let key = Vec3::new(-0.55, -0.5, 0.67).normalize();
    let fill = Vec3::new(0.6, 0.55, 0.58).normalize();
    let warm = Vec3::new(1.0, 0.86, 0.70);
    let cool = Vec3::new(0.42, 0.52, 0.85);
    let kn = 45.0 * k;
    let mut lit = vec![Vec3::ZERO; w * h];
    for y in 0..h {
        for x in 0..w {
            let i = idx(x, y);
            let gx = (hb.at(x as isize + 1, y as isize) - hb.at(x as isize - 1, y as isize)) * 0.5;
            let gy = (hb.at(x as isize, y as isize + 1) - hb.at(x as isize, y as isize - 1)) * 0.5;
            let n = Vec3::new(-gx * kn, -gy * kn, 1.0).normalize();
            let diff = n.dot(key).max(0.0);
            let fil = n.dot(fill).max(0.0);
            let spec = diff.powi(24);
            let albedo = Vec3::from(rgb[i]);
            let mut c = albedo * (warm * diff * 1.25 + cool * fil * 0.35 + cool * 0.12) + Vec3::new(1.0, 0.95, 0.85) * spec * 0.55;
            c *= 1.0 - ((ao.v[i] - height.v[i]).max(0.0) * 2.2).min(0.9);
            c *= 1.0 - ((cast.v[i] - height.v[i] - 0.02).max(0.0) * 1.8).min(0.6);
            lit[i] = c;
        }
    }

    // Lights: windows in the lit rooms, portholes round the edge, running
    // lights at the ends.
    let mut light = vec![Vec3::ZERO; w * h];
    let warm_win = Vec3::from(theme.windows[0]);
    let white = Vec3::from(theme.windows[1]);
    let cyan = Vec3::from(theme.windows[2]);
    // Under a ship's roof (world::raft_look) windows scattered over the
    // rooms read as glitter: only the rim's portholes and running lights.
    let lit_cells = if super::raft_look::ship_look() { Vec::new() } else { lit_cells };
    for (x0, y0) in lit_cells {
        for _ in 0..rng.gen_range(0..3) {
            let (x, y) = (x0 + rng.gen_range(1..px - 2), y0 + rng.gen_range(1..px - 1));
            let col = if rng.gen_bool(0.8) { warm_win } else if rng.gen_bool(0.6) { white } else { cyan };
            let s = rng.gen_range(0.9..1.6);
            let (ww, wh) = ((2.0 * k).round().max(2.0) as usize, k.round().max(1.0) as usize);
            for dy in 0..wh {
                for dx in 0..ww {
                    light[idx((x + dx).min(w - 1), (y + dy).min(h - 1))] += col * s;
                }
            }
        }
    }
    let inner = mask.blur(2.5 * k);
    for y in (0..h).step_by((3.0 * k) as usize) {
        for x in (0..w).step_by((3.0 * k) as usize) {
            let i = idx(x, y);
            let rim = m[i] - smoothstep(0.75, 0.95, inner.v[i]);
            if rim > 0.5 && rng.gen_bool(0.3) {
                light[i] += warm_win * 0.8;
            }
        }
    }
    let long_x = gw >= gh;
    let ends = if long_x {
        [(pad + 1, h / 2), (w - pad - 2, h / 2)]
    } else {
        [(w / 2, pad + 1), (w / 2, h - pad - 2)]
    };
    for ((x, y), col) in ends.into_iter().zip([Vec3::new(1.0, 0.2, 0.15), Vec3::new(0.3, 1.0, 0.45)]) {
        for (dx, dy) in [(0, 0), (1, 0), (0, 1), (1, 1)] {
            light[idx((x + dx).min(w - 1), (y + dy).min(h - 1))] += col * 2.4;
        }
    }

    // Glow: the lights blurred out, and spilling onto the hull.
    let chan = |c: usize| {
        let mut p = Plane::new(w, h);
        for i in 0..w * h {
            p.v[i] = light[i][c];
        }
        p
    };
    let mut glow = vec![Vec3::ZERO; w * h];
    for c in 0..3 {
        let base = chan(c);
        let (g1, g2, g3, spill) = (base.blur(1.5 * k), base.blur(5.0 * k), base.blur(12.0 * k), base.blur(9.0 * k));
        for i in 0..w * h {
            glow[i][c] = base.v[i] * 0.8 + g1.v[i] * 1.0 + g2.v[i] * 0.8 + g3.v[i] * 0.5;
            lit[i][c] += rgb[i][c] * spill.v[i] * 4.0 * m[i];
        }
    }

    // The hull's shadow on whatever is below it.
    let shadow = mask.shifted(sh(5.0), sh(5.0)).blur(4.0 * k);
    let mut body = Vec::with_capacity(w * h * 4);
    let mut lights = Vec::with_capacity(w * h * 4);
    for i in 0..w * h {
        let a_hull = m[i];
        let a_shadow = shadow.v[i] * 0.55 * (1.0 - a_hull);
        let a = a_hull + a_shadow;
        // Tone map, then straight alpha: the shadow is black.
        let c = lit[i].map(|v| 1.0 - (-v * 1.15).exp());
        let c = if a > 0.0 { c * (a_hull / a) } else { Vec3::ZERO };
        body.extend_from_slice(&[(c.x * 255.0) as u8, (c.y * 255.0) as u8, (c.z * 255.0) as u8, (a.min(1.0) * 255.0) as u8]);
        let g = glow[i];
        let peak = g.max_element();
        if peak > 0.002 {
            let col = (g / peak).map(|v| v.min(1.0));
            lights.extend_from_slice(&[(col.x * 255.0) as u8, (col.y * 255.0) as u8, (col.z * 255.0) as u8, (peak.min(1.0) * 255.0) as u8]);
        } else {
            lights.extend_from_slice(&[0, 0, 0, 0]);
        }
    }
    let size = Vec2::new(w as f32, h as f32) * (CELL / px as f32);
    Baked { body: image(w, h, body), lights: image(w, h, lights), size }
}

// ---------------------------------------------------------------------------
// in the world

/// What a picture is of: a design, turned, painted in a theme (station_style).
pub type BakeKey = (&'static str, u8, u8);

/// Pictures painted so far, and the ones being painted. Each design is
/// painted once at `PX` (the whole station draws from those), and the pieces
/// the camera is close to are painted again sharp (`fine`) while it stays.
#[derive(Resource, Default)]
pub struct RaftBakes {
    done: HashMap<BakeKey, (Handle<Image>, Handle<Image>, Vec2)>,
    asked: HashSet<BakeKey>,
    pending: Arc<Mutex<Vec<(BakeKey, Baked)>>>,
    fine: HashMap<BakeKey, (Handle<Image>, Handle<Image>, Vec2)>,
    fine_asked: HashSet<BakeKey>,
    fine_pending: Arc<Mutex<Vec<(BakeKey, Baked)>>>,
    /// When each sharp picture was last wanted.
    fine_used: HashMap<BakeKey, f32>,
}

/// Pixels a block for a design's sharp picture: as many as keep its long side
/// near 3,600 pixels, up to 22 (a block is 22 screen pixels at camera scale 3).
pub fn fine_px(design: &Design) -> usize {
    (3_600 / design.span().max_element().max(1) as usize).clamp(PX + 2, 22)
}

/// The picture a key is really painted as: at a faction's station a moored
/// ship keeps its own faction's paint (a visitor looks like one), while the
/// station's own metal is in the owner's. At Haven everything is one gunmetal.
pub fn painted_as(key: BakeKey) -> BakeKey {
    if key.2 == 0 || super::raft::ship(key.0).is_none() {
        return key;
    }
    let own = super::raft_life::faction_named(super::raft::faction_of(key.0)).and_then(|f| super::station_style::OWNERS.iter().position(|o| *o == f));
    (key.0, key.1, own.map_or(key.2, |i| i as u8 + 1))
}

impl RaftBakes {
    /// Pictures asked for and not painted yet (sharp ones let go of aside).
    pub fn left(&self) -> usize {
        self.asked.iter().filter(|k| !self.done.contains_key(*k)).count() + self.fine_asked.iter().filter(|k| !self.fine.contains_key(*k)).count()
    }

    /// Every picture asked for is painted.
    pub fn settled(&self) -> bool {
        self.left() == 0
    }

    /// Every hull picture painted so far, plain and sharp, with its world
    /// size: what world::raft_look paints over.
    pub(crate) fn pictures(&self) -> impl Iterator<Item = (BakeKey, &Handle<Image>, Vec2)> {
        self.done.iter().chain(self.fine.iter()).map(|(k, (body, _, size))| (*k, body, *size))
    }

    /// The sharp picture of `key`, if it's painted.
    pub fn fine_get(&self, key: &BakeKey) -> Option<&(Handle<Image>, Handle<Image>, Vec2)> {
        self.fine.get(&painted_as(*key))
    }

    /// Paint `key` sharp, unless it is or is being; either way it's wanted now.
    pub fn ask_fine(&mut self, key: BakeKey, now: f32) {
        let key = painted_as(key);
        self.fine_used.insert(key, now);
        if self.fine.contains_key(&key) || !self.fine_asked.insert(key) {
            return;
        }
        let out = self.fine_pending.clone();
        std::thread::spawn(move || {
            let Some(d) = design(key.0) else { return };
            let seed = key.0.bytes().fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
            let baked = bake_at(d, key.1, seed, super::station_style::theme(key.2), fine_px(d));
            if let Ok(mut p) = out.lock() {
                p.push((key, baked));
            }
        });
    }

    /// Let go of sharp pictures nobody has wanted for `idle` seconds.
    pub fn release_fine(&mut self, now: f32, idle: f32) {
        let stale: Vec<BakeKey> = self.fine_used.iter().filter(|(_, t)| now - **t > idle).map(|(k, _)| *k).collect();
        for k in stale {
            self.fine_used.remove(&k);
            self.fine.remove(&k);
            self.fine_asked.remove(&k);
        }
    }

    /// Let go of plain pictures nothing is drawn with (`used`), once there
    /// are more than `keep` of them. They were kept for the whole run, and
    /// every trader design that ever moored added four turns of itself.
    /// Returns how many went.
    pub fn forget_unused(&mut self, used: &HashSet<BakeKey>, keep: usize) -> usize {
        if self.done.len() <= keep {
            return 0;
        }
        let spare: Vec<BakeKey> = self.done.keys().filter(|k| !used.contains(k)).copied().collect();
        let over = self.done.len() - keep;
        for k in spare.iter().take(over) {
            self.done.remove(k);
            self.asked.remove(k);
        }
        spare.len().min(over)
    }

    /// A finished picture: (hull, lights, world size).
    pub fn done_get(&self, key: &BakeKey) -> Option<&(Handle<Image>, Handle<Image>, Vec2)> {
        self.done.get(&painted_as(*key))
    }

    /// Paint these on a thread of their own, unless they're done or asked.
    pub fn ask(&mut self, keys: impl IntoIterator<Item = BakeKey>) {
        let new: Vec<BakeKey> = keys.into_iter().map(painted_as).filter(|k| !self.done.contains_key(k) && self.asked.insert(*k)).collect();
        if new.is_empty() {
            return;
        }
        let out = self.pending.clone();
        std::thread::spawn(move || {
            for key in new {
                let Some(d) = design(key.0) else { continue };
                let seed = key.0.bytes().fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
                let baked = bake(d, key.1, seed, super::station_style::theme(key.2));
                if let Ok(mut p) = out.lock() {
                    p.push((key, baked));
                }
            }
        });
    }
}

/// The art beyond the baked hulls: a soft glow, a walkway tube, a girder.
#[derive(Resource, Clone)]
pub struct RaftArt {
    pub glow: Handle<Image>,
    pub tube: Handle<Image>,
    pub girder: Handle<Image>,
    pub shuttle: Handle<Image>,
}

pub fn make_raft_art(mut commands: Commands, mut images: ResMut<Assets<Image>>) {
    let n = 96usize;
    let mut glow = Vec::with_capacity(n * n * 4);
    for y in 0..n {
        for x in 0..n {
            let d = Vec2::new(x as f32 - n as f32 / 2.0, y as f32 - n as f32 / 2.0).length() / (n as f32 / 2.0);
            let f = (1.0 - d).max(0.0);
            glow.extend_from_slice(&[255, 255, 255, (f * f * f * 255.0) as u8]);
        }
    }
    // A tube seen from above: round in section, lit along its back, with a
    // row of lit ports.
    let (tw, th) = (64usize, 12usize);
    let mut tube = Vec::with_capacity(tw * th * 4);
    for y in 0..th {
        let s = (y as f32 + 0.5) / th as f32 * 2.0 - 1.0;
        let shade = (1.0 - s * s).sqrt() * (0.75 - s * 0.35);
        for x in 0..tw {
            let port = y == th / 2 && x % 8 == 0;
            let c = if port { [255, 200, 130] } else { [(70.0 * shade + 20.0) as u8, (76.0 * shade + 22.0) as u8, (92.0 * shade + 28.0) as u8] };
            tube.extend_from_slice(&[c[0], c[1], c[2], 255]);
        }
    }
    // A girder: two rails and diagonals.
    let (gw, gh) = (64usize, 16usize);
    let mut girder = vec![0u8; gw * gh * 4];
    let mut put = |x: usize, y: usize, v: u8| {
        if x < gw && y < gh {
            let i = (y * gw + x) * 4;
            girder[i..i + 4].copy_from_slice(&[v, v.saturating_add(6), v.saturating_add(18), 255]);
        }
    };
    for x in 0..gw {
        put(x, 1, 120);
        put(x, 2, 90);
        put(x, gh - 2, 70);
        put(x, gh - 3, 90);
        let t = x % 16;
        let y = if (x / 16) % 2 == 0 { 2 + t * (gh - 5) / 16 } else { gh - 3 - t * (gh - 5) / 16 };
        put(x, y, 100);
    }
    // A shuttle: a small grey hull, its nose lit, its drive glowing.
    let (sw, sh) = (20usize, 10usize);
    let mut shuttle = vec![0u8; sw * sh * 4];
    for y in 0..sh {
        for x in 0..sw {
            let dy = (y as f32 + 0.5 - sh as f32 / 2.0).abs() / (sh as f32 / 2.0);
            let taper = 1.0 - (x as f32 / sw as f32).powi(3) * 0.8;
            if dy < taper {
                let i = (y * sw + x) * 4;
                let shade = (1.0 - dy * 0.5) * 110.0;
                let c = if x >= sw - 3 && dy < 0.4 { [255, 220, 150] } else if x < 2 { [120, 200, 255] } else { [shade as u8, (shade * 1.05) as u8, (shade * 1.2) as u8] };
                shuttle[i..i + 4].copy_from_slice(&[c[0], c[1], c[2], 255]);
            }
        }
    }
    commands.insert_resource(RaftArt {
        glow: images.add(image(n, n, glow)),
        tube: images.add(image(tw, th, tube)),
        girder: images.add(image(gw, gh, girder)),
        shuttle: images.add(image(sw, sh, shuttle)),
    });
}

/// A moored ship's picture (or its lights), waiting for its bake.
#[derive(Component)]
pub struct RaftHull {
    pub key: BakeKey,
    pub lights: bool,
}

/// Build the Raft's sprites under `root`.
pub fn spawn_raft(commands: &mut Commands, root: Entity, plan: &RaftPlan, art: &RaftArt, bakes: &mut RaftBakes, seed: u64, theme: u8) {
    // The empty berths' ships too, and the tug: arrivals need their pictures.
    bakes.ask(plan.moorings.iter().chain(&plan.spares).map(|m| (m.design, m.quarter, theme)).chain((0..2).map(|q| ("free_haulers_compact/tug", q, theme))).chain([(super::sections::shuttle(), 0, theme)]));
    let mut kids = Vec::new();
    // Haze: the city's light in the space round it.
    kids.push(
        commands
            .spawn((Sprite { image: art.glow.clone(), color: Color::srgba(1.0, 0.82, 0.6, 0.10), custom_size: Some(Vec2::splat(plan.extent * 2.4)), ..default() }, Transform::from_xyz(0.0, 0.0, -0.04)))
            .id(),
    );
    // Streets: girders, with lights down them and a beacon at the end.
    for (a, b) in &plan.streets {
        let along = *b - *a;
        let len = along.length();
        let angle = along.to_angle();
        // The arm itself is built (world::sections); lights down it.
        let seg = CELL * 9.0;
        let n = (len / seg).ceil() as usize;
        for i in 0..n {
            let at = *a + along * ((i as f32 + 0.5) / n as f32);
            kids.push(
                commands
                    .spawn((Sprite { image: art.glow.clone(), color: Color::srgba(1.0, 0.8, 0.5, 0.6), custom_size: Some(Vec2::splat(CELL * 3.0)), ..default() }, Transform::from_translation(at.extend(0.03))))
                    .id(),
            );
        }
        let _ = angle;
        kids.push(
            commands
                .spawn((
                    Sprite { image: art.glow.clone(), color: Color::srgb(0.35, 0.9, 0.5), custom_size: Some(Vec2::splat(CELL * 9.0)), ..default() },
                    Transform::from_translation(b.extend(0.06)),
                    super::home_base::StationBeacon::new(len * 0.01, Color::srgb(0.35, 0.9, 0.5)),
                ))
                .id(),
        );
    }
    // Walkways.
    for tube in &plan.tubes {
        kids.push(spawn_tube(commands, art, tube));
    }
    // The ships, higher ones over lower ones, lights over each.
    for m in &plan.moorings {
        super::raft_life::spawn_ship(commands, root, m, bakes, seed, theme);
    }
    super::raft_life::spawn_traffic(commands, root, plan, art, bakes, seed, theme);
    commands.entity(root).add_children(&kids);
}

/// A walkway between two points, owned by the berths it joins.
pub fn spawn_tube(commands: &mut Commands, art: &RaftArt, tube: &super::raft::Tube) -> Entity {
    let along = tube.b - tube.a;
    commands
        .spawn((
            Sprite { image: art.tube.clone(), custom_size: Some(Vec2::new(along.length().max(1.0), tube.width)), ..default() },
            Transform::from_translation(((tube.a + tube.b) * 0.5).extend(0.004)).with_rotation(Quat::from_rotation_z(along.to_angle())),
            super::raft_life::TubeOf(tube.ends),
        ))
        .id()
}

/// Put finished pictures on the ships waiting for them.
pub fn apply_raft_bakes(mut images: ResMut<Assets<Image>>, bakes: Option<ResMut<RaftBakes>>, mut hulls: Query<(&RaftHull, &mut Sprite)>) {
    let Some(mut bakes) = bakes else { return };
    let sharp: Vec<(BakeKey, Baked)> = bakes.fine_pending.lock().map(|mut p| p.drain(..).collect()).unwrap_or_default();
    for (key, baked) in sharp {
        // Let go of while it was being painted: not kept.
        if bakes.fine_asked.contains(&key) {
            let entry = (images.add(baked.body), images.add(baked.lights), baked.size);
            bakes.fine.insert(key, entry);
        }
    }
    let ready: Vec<(BakeKey, Baked)> = match bakes.pending.lock() {
        Ok(mut p) if !p.is_empty() => p.drain(..).collect(),
        _ => return,
    };
    for (key, baked) in ready {
        let entry = (images.add(baked.body), images.add(baked.lights), baked.size);
        bakes.done.insert(key, entry);
    }
    for (hull, mut sprite) in &mut hulls {
        if sprite.color != Color::NONE {
            continue;
        }
        if let Some((body, glow, size)) = bakes.done.get(&painted_as(hull.key)) {
            sprite.image = if hull.lights { glow.clone() } else { body.clone() };
            sprite.custom_size = Some(*size);
            sprite.color = Color::WHITE;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_design_bakes_to_a_picture_its_own_size() {
        let d = design("free_haulers_compact/tug").expect("tug design");
        let b = bake(d, 0, 1, crate::world::station_style::theme(0));
        let span = d.span();
        let (w, h) = (b.body.width() as usize, b.body.height() as usize);
        assert_eq!(w, span.x as usize * PX + 2 * PAD);
        assert_eq!(h, span.y as usize * PX + 2 * PAD);
        // Turned a quarter, it's the other way round.
        let t = bake(d, 1, 1, crate::world::station_style::theme(0));
        assert_eq!(t.body.width() as usize, h);
        // It has a hull and it has lights.
        let data = b.body.data.as_ref().unwrap();
        assert!(data.chunks(4).filter(|p| p[3] == 255).count() > span.x as usize * PX);
        let lights = b.lights.data.as_ref().unwrap();
        assert!(lights.chunks(4).any(|p| p[3] > 200), "no lights at all");
    }
}

/// Plain station pictures held at most, before those nothing is drawn with go.
const BAKES_KEPT: usize = 240;

/// Every half minute, let go of the station pictures nothing uses.
pub fn evict_unused_bakes(
    time: Res<Time>,
    mut next: Local<f32>,
    mut bakes: ResMut<RaftBakes>,
    hulls: Query<&RaftHull>,
    far: Query<&crate::ai_ship::preview::Preview>,
) {
    let now = time.elapsed_secs();
    if now < *next {
        return;
    }
    *next = now + 30.0;
    let used: HashSet<BakeKey> = hulls.iter().map(|h| h.key).chain(far.iter().filter_map(|p| p.key)).map(painted_as).collect();
    let gone = bakes.forget_unused(&used, BAKES_KEPT);
    if gone > 0 {
        debug!("RaftBakes: let go of {gone} unused pictures");
    }
}

#[cfg(test)]
mod bake_tests {
    use super::*;

    #[test]
    fn unused_pictures_go_once_there_are_too_many_and_used_ones_stay() {
        let mut bakes = RaftBakes::default();
        let keys: Vec<BakeKey> = ["a/x", "b/y", "c/z", "d/w"].iter().map(|k| (*k, 0u8, 0u8)).collect();
        for k in &keys {
            bakes.done.insert(*k, (Handle::default(), Handle::default(), Vec2::ONE));
        }
        let used: HashSet<BakeKey> = [keys[0], keys[1]].into_iter().collect();
        assert_eq!(bakes.forget_unused(&used, 10), 0, "under the limit, nothing goes");
        assert_eq!(bakes.forget_unused(&used, 2), 2);
        assert!(bakes.done.contains_key(&keys[0]) && bakes.done.contains_key(&keys[1]));
        assert_eq!(bakes.done.len(), 2);
    }
}
