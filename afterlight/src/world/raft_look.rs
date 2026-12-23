//! Station pieces drawn the way the game draws a ship.
//!
//! The playtester (2026-11-24) wanted the city round a station -- its moored
//! ships, arms, hubs and sections -- to look like the ships they fly with: the
//! roof shell over the blocks (vfx::ship_roof) in faction paint, not the
//! domed gunmetal painting world::raft_art makes. A city is still pictures,
//! not blocks (Haven alone would be tens of thousands of blocks): each design
//! is laid out once as a stand-in -- its blocks' art and the very roof a
//! ship of it would get, laid as data on a thread -- turned into stamps on
//! another, and every picture of it is painted over from those stamps there,
//! the same way the far view paints a ship (vfx::far_art). The frame only
//! hands work over and takes results in. The pictures keep their size and
//! their lights layer, so nothing else about the city changes.
//!
//! AFTERLIGHT_STATION_LOOK=painted keeps the old painting.

use std::collections::{HashMap, HashSet, VecDeque};
use std::sync::{Arc, Mutex, OnceLock};

use bevy::prelude::*;

use super::raft::{design, faction_of, library, Design, CELL};
use super::raft_art::{BakeKey, RaftBakes};
use crate::building::registry::ModuleRegistry;
use crate::components::{HullLayer, HullMaterial, HullSegment, Module, ModuleType, Rotation};
use crate::vfx::far_art::{Canvas, Mip, Stamp};
use crate::vfx::ship_roof::{faction_paint, roof_quads, Paintwork, Scars};

/// Whether the city is drawn as ships are (the default) or painted.
pub fn ship_look() -> bool {
    static ON: OnceLock<bool> = OnceLock::new();
    *ON.get_or_init(|| std::env::var("AFTERLIGHT_STATION_LOOK").map_or(true, |v| v != "painted"))
}

/// What a look is laid out for: a design in a paint (station_style theme id,
/// 0 for Haven's own metal).
type LookKey = (&'static str, u8);

/// One sprite of a laid-out design, kept after the stand-in is gone.
struct LookStamp {
    at: Vec2,
    angle: f32,
    size: Vec2,
    rect: Rect,
    flip_x: bool,
    flip_y: bool,
    tint: LinearRgba,
    art: Arc<Mip>,
    source: AssetId<Image>,
    z: f32,
}

/// A design being laid out, waiting for its roof (laid on a thread) and
/// then its art to load.
struct Staged {
    /// The roof, once laid.
    roof: Arc<Mutex<Option<Vec<crate::vfx::roof_mesh::RoofQuad>>>>,
    /// ...taken in here when it is.
    quads: Option<Vec<crate::vfx::roof_mesh::RoofQuad>>,
    frames: u32,
    /// The block art under the roof, by path.
    blocks: Vec<(Handle<Image>, &'static str, (u8, u8, u8, u8), Vec2, f32)>,
}

#[derive(Resource, Default)]
pub struct ShipLooks {
    staged: HashMap<LookKey, Staged>,
    ready: HashMap<LookKey, Arc<Vec<LookStamp>>>,
    queue: VecDeque<LookKey>,
    queued: HashSet<LookKey>,
    /// Pictures already painted over (or being), by image.
    painted: HashSet<AssetId<Image>>,
    done: Arc<Mutex<Vec<(Handle<Image>, Image)>>>,
    /// Pictures the reader found no cached copy of.
    missed: Arc<Mutex<Vec<AssetId<Image>>>>,
    /// ...which are painted from their look when it's ready.
    uncached: HashSet<AssetId<Image>>,
    /// Frames counted, for the occasional tidy.
    frame: u32,
    /// Art shrunk for painting, by image: built on the painter thread.
    mips: Arc<Mutex<HashMap<AssetId<Image>, Arc<Mip>>>>,
    /// Looks the painter thread has turned into stamps, to be taken in.
    laid_out: Arc<Mutex<Vec<(LookKey, Arc<Vec<LookStamp>>)>>>,
    /// Frames since the last stand-in was laid out.
    since_stage: u32,
    /// Jobs out on the threads whose results aren't in yet.
    busy: Arc<std::sync::atomic::AtomicUsize>,
}

/// One job out on a thread: counted while it lives.
struct Busy(Arc<std::sync::atomic::AtomicUsize>);

impl Busy {
    fn new(count: &Arc<std::sync::atomic::AtomicUsize>) -> Self {
        count.fetch_add(1, std::sync::atomic::Ordering::Relaxed);
        Self(count.clone())
    }
}

impl Drop for Busy {
    fn drop(&mut self) {
        self.0.fetch_sub(1, std::sync::atomic::Ordering::Relaxed);
    }
}

impl ShipLooks {
    /// Every picture of the city painted over and up, nothing waiting: what
    /// the loading curtain (ui::loading) waits for.
    pub fn settled(&self, bakes: &RaftBakes) -> bool {
        self.busy.load(std::sync::atomic::Ordering::Relaxed) == 0
            && self.queue.is_empty()
            && self.staged.is_empty()
            && self.done.lock().map_or(true, |d| d.is_empty())
            && self.missed.lock().map_or(true, |m| m.is_empty())
            && self.laid_out.lock().map_or(true, |l| l.is_empty())
            && bakes.pictures().all(|(_, body, _)| self.painted.contains(&body.id()))
    }
}

/// A job for one of the two background workers.
type Job = Box<dyn FnOnce() + Send>;

/// One long-lived thread working through its jobs in turn. Painting and
/// reading used to get a thread each per picture; a cold capital started
/// hundreds at once, and they took the cores from the game (arrival ran
/// 1.6x rougher, perf session 2026-11-24). Two threads leave the rest free.
fn worker(name: &str) -> std::sync::mpsc::Sender<Job> {
    let (tx, rx) = std::sync::mpsc::channel::<Job>();
    let _ = std::thread::Builder::new().name(name.into()).spawn(move || {
        lower_priority();
        for job in rx {
            job();
        }
    });
    tx
}

/// Run this thread below the game's own: on macOS, utility QoS puts it on
/// the efficiency cores and makes it yield to Bevy's task pool, which the
/// main thread waits on (perf session: a cold arrival's slow frames were
/// the main thread in pthread_cond_wait while the painter held a P-core).
#[cfg(target_os = "macos")]
fn lower_priority() {
    extern "C" {
        fn pthread_set_qos_class_self_np(qos_class: u32, relative_priority: i32) -> i32;
    }
    const QOS_CLASS_UTILITY: u32 = 0x11;
    // SAFETY: sets this thread's own QoS class; no pointers, no state.
    unsafe {
        pthread_set_qos_class_self_np(QOS_CLASS_UTILITY, 0);
    }
}

#[cfg(not(target_os = "macos"))]
fn lower_priority() {}

fn painter() -> &'static Mutex<std::sync::mpsc::Sender<Job>> {
    static P: OnceLock<Mutex<std::sync::mpsc::Sender<Job>>> = OnceLock::new();
    P.get_or_init(|| Mutex::new(worker("station-look-paint")))
}

/// Lays stand-ins' roofs: a capital hub's is 80k quads, ~50 ms.
fn layer() -> &'static Mutex<std::sync::mpsc::Sender<Job>> {
    static L: OnceLock<Mutex<std::sync::mpsc::Sender<Job>>> = OnceLock::new();
    L.get_or_init(|| Mutex::new(worker("station-look-lay")))
}

fn reader() -> &'static Mutex<std::sync::mpsc::Sender<Job>> {
    static R: OnceLock<Mutex<std::sync::mpsc::Sender<Job>>> = OnceLock::new();
    R.get_or_init(|| Mutex::new(worker("station-look-read")))
}

fn send(to: &Mutex<std::sync::mpsc::Sender<Job>>, job: Job) {
    if let Ok(tx) = to.lock() {
        let _ = tx.send(job);
    }
}

/// Pictures painted once are kept here and read back on later visits, so a
/// city only lays out its stand-ins the first time it's ever seen: even
/// spaced out, laying a capital's worth ran at ~20 fps for 9 s on arrival
/// (perf session, 2026-11-24).
const CACHE_DIR: &str = "cache/station_looks";
/// Bump when what a look paints changes (roof, paint, stamps), so pictures
/// painted the old way aren't reused.
const LOOK_VERSION: u32 = 2;
/// Pictures bigger than this (the sharp close-ups) aren't kept.
const CACHE_MAX_PX: u32 = 4_000_000;

/// The file a picture of `key`, `w` x `h`, is kept in: named by everything
/// it was painted from.
fn cache_path(key: BakeKey, w: u32, h: u32) -> Option<std::path::PathBuf> {
    use std::hash::{Hash, Hasher};
    if w * h > CACHE_MAX_PX {
        return None;
    }
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    (LOOK_VERSION, key.0, key.1, key.2, w, h, crate::vfx::ship_roof::cosmo(), design_hash(key.0)?).hash(&mut hasher);
    Some(std::path::PathBuf::from(format!("{CACHE_DIR}/{:016x}.png", hasher.finish())))
}

/// A hash of everything in a design's cells, worked out once a design.
fn design_hash(key: &'static str) -> Option<u64> {
    use std::hash::{Hash, Hasher};
    static MEMO: OnceLock<Mutex<HashMap<&'static str, u64>>> = OnceLock::new();
    let memo = MEMO.get_or_init(|| Mutex::new(HashMap::new()));
    if let Some(h) = memo.lock().ok()?.get(key) {
        return Some(*h);
    }
    let d = design(key)?;
    let mut hasher = std::collections::hash_map::DefaultHasher::new();
    for c in &d.cells {
        (c.at.x, c.at.y, c.sprite, c.part, c.outer, c.module, c.kind).hash(&mut hasher);
    }
    let h = hasher.finish();
    memo.lock().ok()?.insert(key, h);
    Some(h)
}

/// Most the cache may hold; past it, the pictures least recently written go.
const CACHE_CAP_BYTES: u64 = 300 * 1024 * 1024;

/// Trim the cache under its cap, oldest first. Once a session, off the frame.
fn prune_cache_once() {
    static ONCE: OnceLock<()> = OnceLock::new();
    if ONCE.set(()).is_err() {
        return;
    }
    std::thread::spawn(|| {
        let Ok(dir) = std::fs::read_dir(CACHE_DIR) else { return };
        let mut files: Vec<(std::time::SystemTime, u64, std::path::PathBuf)> = dir
            .flatten()
            .filter_map(|e| {
                let m = e.metadata().ok()?;
                Some((m.modified().ok()?, m.len(), e.path()))
            })
            .collect();
        let mut total: u64 = files.iter().map(|f| f.1).sum();
        files.sort_by_key(|f| f.0);
        for (_, len, path) in files {
            if total <= CACHE_CAP_BYTES {
                break;
            }
            if std::fs::remove_file(&path).is_ok() {
                total -= len;
            }
        }
    });
}

fn read_cached(path: &std::path::Path, w: u32, h: u32) -> Option<Vec<u8>> {
    let file = std::fs::File::open(path).ok()?;
    let mut reader = png::Decoder::new(std::io::BufReader::new(file)).read_info().ok()?;
    let mut buf = vec![0; reader.output_buffer_size()?];
    let info = reader.next_frame(&mut buf).ok()?;
    if info.width != w || info.height != h || info.color_type != png::ColorType::Rgba || info.bit_depth != png::BitDepth::Eight {
        return None;
    }
    buf.truncate(info.buffer_size());
    Some(buf)
}

fn write_cached(path: &std::path::Path, w: u32, h: u32, bytes: &[u8]) {
    let _ = std::fs::create_dir_all(CACHE_DIR);
    let tmp = path.with_extension("tmp");
    let Ok(file) = std::fs::File::create(&tmp) else { return };
    let mut enc = png::Encoder::new(std::io::BufWriter::new(file), w, h);
    enc.set_color(png::ColorType::Rgba);
    enc.set_depth(png::BitDepth::Eight);
    let ok = enc.write_header().and_then(|mut wr| wr.write_image_data(bytes)).is_ok();
    if ok {
        let _ = std::fs::rename(&tmp, path);
    } else {
        let _ = std::fs::remove_file(&tmp);
    }
}

/// Frames a stand-in waits for its art before it's read as it is.
const MAX_WAIT: u32 = 240;
/// Frames between stand-ins, and how many may wait at once: laying a big
/// design's roof is thousands of sprites spawned and let go, and a city's
/// worth at one a frame made arriving at the Gilded capital run at 5-10 fps
/// for seconds (perf session, 2026-11-24). The old pictures show meanwhile.
const STAGE_EVERY: u32 = 4;
/// Finished pictures put in a frame.
const UPLOADS_PER_FRAME: usize = 3;
const MAX_STAGED: usize = 2;

/// The paint a look is laid out in: a ship in its own faction's, the
/// station's own metal in its owner's, Haven's in a plain gunmetal.
fn paint_for(key: LookKey) -> Paintwork {
    let seed = key.0.bytes().fold(7u64, |a, b| a.wrapping_mul(31).wrapping_add(b as u64));
    let faction = if library().contains_key(key.0) {
        super::raft_life::faction_named(faction_of(key.0))
    } else {
        key.1.checked_sub(1).and_then(|i| super::station_style::OWNERS.get(i as usize)).copied()
    };
    let Some(faction) = faction else {
        // Haven: nobody's colours, the gunmetal the Raft was always painted.
        let mut work = faction_paint(crate::ai_ship::components::AiShipType::TerranHegemony);
        work.scheme.main = Vec3::new(0.40, 0.42, 0.47);
        work.scheme.second = Vec3::new(0.24, 0.25, 0.29);
        work.scheme.trim = Vec3::new(0.85, 0.62, 0.3);
        work.livery.base = Color::srgb(0.40, 0.42, 0.47);
        work.livery.accent = Color::srgb(0.85, 0.62, 0.3);
        return work;
    };
    let mut work = faction_paint(faction);
    if crate::vfx::ship_roof::cosmo() {
        let u8s = |c: Color| {
            let s = c.to_srgba();
            [(s.red * 255.0) as u8, (s.green * 255.0) as u8, (s.blue * 255.0) as u8]
        };
        let palette = crate::vfx::paint_gen::faction_palette(seed, u8s(work.livery.base), u8s(work.livery.accent));
        work.scheme = palette.scheme();
        work.generate = Some((seed, palette));
    }
    work
}

/// The hull and parts of a design, as a ship of it would have them.
fn blocks_of(key: &'static str, d: &Design, registry: &ModuleRegistry) -> (Vec<HullSegment>, Vec<Module>) {
    let hull_seg = |at: IVec2, layer: HullLayer, material: HullMaterial| HullSegment {
        health: 1.0,
        max_health: 1.0,
        radiation_shielding: 0.0,
        is_depressurized: false,
        depressurization_level: 0.0,
        hull_layer: layer,
        material,
        grid_position: at,
    };
    let module = |t: ModuleType, at: IVec2, rotation: Rotation| Module {
        module_type: t,
        health: 1.0,
        max_health: 1.0,
        power_consumption: 0.0,
        power_generation: 0.0,
        is_active: true,
        grid_position: at,
        size: registry.get(t).size,
        rotation,
    };
    if library().contains_key(key) {
        if let Some(bp) = crate::building::blueprint::load_design_file(format!("designs/factions/{key}.json")) {
            let hull = bp.hull_cells.iter().map(|h| hull_seg(h.grid_pos, h.layer, h.material)).collect();
            let mods = bp
                .modules
                .iter()
                .filter(|m| !m.extras.as_ref().is_some_and(|e| e.turret.is_some()))
                .filter(|m| registry.defs.contains_key(&m.module_type))
                .map(|m| module(m.module_type, m.grid_pos, m.rotation))
                .collect();
            return (hull, mods);
        }
    }
    // A built part (world::sections): its cells, its parts where their art
    // names one.
    static BY_SPRITE: OnceLock<HashMap<&'static str, ModuleType>> = OnceLock::new();
    let by_sprite = BY_SPRITE.get_or_init(|| {
        registry.defs.keys().filter_map(|t| crate::sprite_map::module_sprite_path(*t).map(|p| (p, *t))).collect()
    });
    let mut hull = Vec::new();
    let mut mods = Vec::new();
    for c in &d.cells {
        // The hull's own art says what it is: a walkway, or plate of a metal.
        let (layer, material) = match c.sprite {
            "sprites/hull/hull_hallway.png" => (HullLayer::Hallway, HullMaterial::Titanium),
            "sprites/hull/hull_steel.png" => (HullLayer::Inner, HullMaterial::Steel),
            "sprites/hull/hull_composite.png" => (HullLayer::Inner, HullMaterial::Composite),
            _ => (HullLayer::Inner, HullMaterial::Titanium),
        };
        hull.push(hull_seg(c.at, if c.outer { HullLayer::Outer } else { layer }, material));
        if c.module && c.part.0 == 0 && c.part.1 + 1 == c.part.3 {
            if let Some(t) = c.kind.as_ref().or_else(|| by_sprite.get(c.sprite)) {
                if registry.get(*t).size == IVec2::new(c.part.2 as i32, c.part.3 as i32) {
                    mods.push(module(*t, c.at, Rotation::North));
                }
            }
        }
    }
    (hull, mods)
}

/// Lay out looks the city wants, read back the ones whose art has loaded,
/// and paint the city's pictures over from them.
pub fn paint_ship_looks(
    assets: Res<AssetServer>,
    registry: Option<Res<ModuleRegistry>>,
    bakes: Option<Res<RaftBakes>>,
    mut looks: ResMut<ShipLooks>,
    mut images: ResMut<Assets<Image>>,
) {
    if !ship_look() {
        return;
    }
    let (Some(bakes), Some(registry)) = (bakes, registry) else { return };
    prune_cache_once();
    let looks = &mut *looks;

    // Pictures painted on the threads go in, a few a frame: each is a GPU
    // upload, and a burst of them made slow frames of their own.
    let finished: Vec<(Handle<Image>, Image)> = looks
        .done
        .lock()
        .map(|mut d| {
            let n = d.len().min(UPLOADS_PER_FRAME);
            d.drain(..n).collect()
        })
        .unwrap_or_default();
    for (handle, image) in finished {
        let _ = images.insert(&handle, image);
    }
    let laid_out: Vec<(LookKey, Arc<Vec<LookStamp>>)> = looks.laid_out.lock().map(|mut l| l.drain(..).collect()).unwrap_or_default();
    looks.ready.extend(laid_out);

    // Every picture of the city not yet painted over: from a look, if it's
    // ready; otherwise the look is asked for.
    let mut want: Vec<(BakeKey, Handle<Image>, Vec2, LookKey)> = Vec::new();
    for (key, body, size) in bakes.pictures() {
        if looks.painted.contains(&body.id()) {
            continue;
        }
        want.push((key, body.clone(), size, (key.0, key.2)));
    }
    let missed: Vec<AssetId<Image>> = looks.missed.lock().map(|mut m| m.drain(..).collect()).unwrap_or_default();
    for id in missed {
        looks.painted.remove(&id);
        looks.uncached.insert(id);
    }
    for (key, body, size, look) in want {
        let Some(old) = images.get(&body) else { continue };
        let (w, h) = (old.width(), old.height());
        // Not looked for on disk yet: the reader looks (off the frame), and
        // reads it back if it's there.
        if !looks.uncached.contains(&body.id()) {
            looks.painted.insert(body.id());
            let (out, missed, busy) = (looks.done.clone(), looks.missed.clone(), Busy::new(&looks.busy));
            send(reader(), Box::new(move || {
                let path = cache_path(key, w, h);
                match path.as_ref().filter(|p| p.exists()).and_then(|p| read_cached(p, w, h)) {
                    Some(bytes) => {
                        if let Ok(mut d) = out.lock() {
                            d.push((body, super::raft_art::image(w as usize, h as usize, bytes)));
                        }
                    }
                    None => {
                        if let Ok(mut m) = missed.lock() {
                            m.push(body.id());
                        }
                    }
                }
                drop(busy);
            }));
            continue;
        }
        // Not on disk: painted from its look, once that's laid out.
        let Some(stamps) = looks.ready.get(&look).cloned() else {
            if looks.queued.insert(look) {
                looks.queue.push_back(look);
            }
            continue;
        };
        looks.painted.insert(body.id());
        looks.uncached.remove(&body.id());
        let (out, busy) = (looks.done.clone(), Busy::new(&looks.busy));
        // Only a moored ship is seen in other turns (traffic, another
        // berth); a station's own arms and sections stay as built.
        let all_turns = library().contains_key(key.0);
        send(painter(), Box::new(move || {
            let path = cache_path(key, w, h);
            let bytes = paint(&stamps, key.1, w, h, size);
            let keep = path.is_some();
            if let Some(path) = path {
                write_cached(&path, w, h, &bytes);
            }
            if let Ok(mut d) = out.lock() {
                d.push((body, super::raft_art::image(w as usize, h as usize, bytes)));
            }
            drop(busy);
            // Its other three turns too, while the stamps are here: a ship
            // seen once in one turn is often moored in another next visit,
            // and a turn missing from the cache costs a whole stand-in.
            if keep && all_turns {
                for q in (0..4u8).filter(|q| *q != key.1) {
                    let odd = (q + 4 - key.1) % 2 == 1;
                    let (w2, h2, size2) = if odd { (h, w, Vec2::new(size.y, size.x)) } else { (w, h, size) };
                    let Some(p2) = cache_path((key.0, q, key.2), w2, h2) else { continue };
                    if !p2.exists() {
                        write_cached(&p2, w2, h2, &paint(&stamps, q, w2, h2, size2));
                    }
                }
            }
        }));
    }
    // Pictures let go (sharp ones the camera left) are forgotten, now and then.
    looks.frame = looks.frame.wrapping_add(1);
    if looks.frame % 60 == 0 {
        let live: HashSet<AssetId<Image>> = bakes.pictures().map(|(_, h, _)| h.id()).collect();
        looks.painted.retain(|id| live.contains(id));
        looks.uncached.retain(|id| live.contains(id));
    }

    // A new stand-in every few frames, a couple at a time.
    looks.since_stage += 1;
    let free = looks.since_stage >= STAGE_EVERY && looks.staged.len() < MAX_STAGED;
    if let Some(look) = if free { looks.queue.pop_front() } else { None } {
        looks.since_stage = 0;
        if let Some(d) = design(look.0) {
            let (hull, mods) = blocks_of(look.0, d, &registry);
            let roof = Arc::new(Mutex::new(None));
            let (into, server) = (roof.clone(), assets.clone());
            send(layer(), Box::new(move || {
                let hull_refs: Vec<&HullSegment> = hull.iter().collect();
                let mod_refs: Vec<&Module> = mods.iter().collect();
                let quads = roof_quads(&server, (6.5, Quat::IDENTITY, 1.0), &hull_refs, &mod_refs, &Scars::default(), &paint_for(look), false);
                if let Ok(mut r) = into.lock() {
                    *r = Some(quads);
                }
            }));
            // The blocks' own art under the roof: what shows through it.
            let blocks = d
                .cells
                .iter()
                .map(|c| (assets.load(c.sprite), c.sprite, c.part, crate::building::grid_to_local(c.at), if c.module { 0.5 } else { 0.0 }))
                .collect();
            looks.staged.insert(look, Staged { roof, quads: None, frames: 0, blocks });
        }
    }

    // Stand-ins whose art has all loaded are read back and let go.
    let keys: Vec<LookKey> = looks.staged.keys().copied().collect();
    for look in keys {
        let Some(st) = looks.staged.get_mut(&look) else { continue };
        // Its roof first: the wait for art starts once that's laid.
        if st.quads.is_none() {
            st.quads = st.roof.lock().ok().and_then(|mut r| r.take());
        }
        let Some(quads) = st.quads.as_ref() else { continue };
        st.frames += 1;
        if st.frames < 3 {
            continue;
        }
        let default_art = Handle::<Image>::default().id();
        let loaded = |h: &Handle<Image>| h.id() == default_art || images.get(h).is_some();
        let all_in = quads.iter().all(|q| loaded(&q.image)) && st.blocks.iter().all(|b| loaded(&b.0));
        if !all_in && st.frames < MAX_WAIT {
            continue;
        }
        let Some(d) = design(look.0) else { continue };
        let centre = Vec2::new((d.min.x + d.max.x) as f32, (d.min.y + d.max.y) as f32) * 0.5 * CELL - Vec2::new(0.0, 33.0);
        // What the stamps are cut from, copied out; the art is shrunk and
        // the stamps made on the painter thread (reading a capital's art
        // back here froze arrival for 30-100 ms a frame).
        let blocks: Vec<BlockSource> = st.blocks.iter().map(|(h, _, part, at, z)| BlockSource { art: h.id(), part: *part, at: *at - centre, z: *z }).collect();
        let roof: Vec<RoofSource> = quads
            .iter()
            .map(|q| RoofSource {
                art: q.image.id(),
                rect: q.rect,
                size: Some(q.size),
                scale: q.transform.scale.truncate().abs(),
                at: q.transform.translation.truncate() - centre,
                angle: q.transform.rotation.to_euler(EulerRot::ZYX).0,
                flip_x: q.flip_x,
                flip_y: q.flip_y,
                tint: q.color.to_linear(),
                z: 2.0 + q.transform.translation.z,
            })
            .collect();
        let known: HashSet<AssetId<Image>> = looks.mips.lock().map(|m| m.keys().copied().collect()).unwrap_or_default();
        let mut wanted: HashSet<AssetId<Image>> = HashSet::new();
        let mut arts: Vec<(AssetId<Image>, Image)> = Vec::new();
        for id in blocks.iter().map(|b| b.art).chain(roof.iter().map(|r| r.art)) {
            if id == default_art || known.contains(&id) || !wanted.insert(id) {
                continue;
            }
            if let Some(image) = images.get(id).filter(|i| i.data.is_some()) {
                arts.push((id, image.clone()));
            }
        }
        let (mips, out, busy) = (looks.mips.clone(), looks.laid_out.clone(), Busy::new(&looks.busy));
        send(painter(), Box::new(move || {
            let stamps = lay_out_stamps(&blocks, &roof, arts, &mips, default_art);
            if let Ok(mut o) = out.lock() {
                o.push((look, Arc::new(stamps)));
            }
            drop(busy);
        }));
        looks.staged.remove(&look);
    }
}

/// A block's art under a look's roof, centred on the design.
struct BlockSource {
    art: AssetId<Image>,
    part: (u8, u8, u8, u8),
    at: Vec2,
    z: f32,
}

/// A roof sprite of a look, centred on the design.
struct RoofSource {
    art: AssetId<Image>,
    rect: Option<Rect>,
    size: Option<Vec2>,
    scale: Vec2,
    at: Vec2,
    angle: f32,
    flip_x: bool,
    flip_y: bool,
    tint: LinearRgba,
    z: f32,
}

/// A look's stamps, bottom up, from its blocks and roof: art not yet in
/// `mips` is shrunk from `arts` and kept there. Art that never loaded is
/// left out.
fn lay_out_stamps(
    blocks: &[BlockSource],
    roof: &[RoofSource],
    arts: Vec<(AssetId<Image>, Image)>,
    mips: &Mutex<HashMap<AssetId<Image>, Arc<Mip>>>,
    default_art: AssetId<Image>,
) -> Vec<LookStamp> {
    let made: Vec<(AssetId<Image>, Arc<Mip>)> = arts.iter().filter_map(|(id, image)| Some((*id, Arc::new(Mip::of_image(image)?)))).collect();
    let mut have: HashMap<AssetId<Image>, Arc<Mip>> = match mips.lock() {
        Ok(mut m) => {
            m.extend(made.iter().cloned());
            m.clone()
        }
        Err(_) => made.into_iter().collect(),
    };
    have.insert(default_art, Arc::new(Mip::white()));
    let mut stamps: Vec<LookStamp> = Vec::with_capacity(blocks.len() + roof.len());
    for b in blocks {
        let Some(art) = have.get(&b.art).cloned() else { continue };
        let src = art.source_size();
        let (pc, pr, pw, ph) = (b.part.0 as f32, b.part.1 as f32, b.part.2.max(1) as f32, b.part.3.max(1) as f32);
        let rect = Rect::new(pc * src.x / pw, pr * src.y / ph, (pc + 1.0) * src.x / pw, (pr + 1.0) * src.y / ph);
        stamps.push(LookStamp {
            at: b.at,
            angle: 0.0,
            size: Vec2::splat(CELL),
            rect,
            flip_x: false,
            flip_y: false,
            tint: LinearRgba::WHITE,
            art,
            source: b.art,
            z: b.z,
        });
    }
    for r in roof {
        let Some(art) = have.get(&r.art).cloned() else { continue };
        let src = art.source_size();
        let rect = r.rect.unwrap_or(Rect::new(0.0, 0.0, src.x, src.y));
        stamps.push(LookStamp {
            at: r.at,
            angle: r.angle,
            size: r.size.unwrap_or(rect.size()) * r.scale,
            rect,
            flip_x: r.flip_x,
            flip_y: r.flip_y,
            tint: r.tint,
            art,
            source: r.art,
            z: r.z,
        });
    }
    stamps.sort_by(|a, b| a.z.total_cmp(&b.z));
    stamps
}

/// A design's picture turned `quarter` quarter-turns, `w` x `h` pixels over
/// `size` world units centred on the design, from its laid-out stamps.
fn paint(stamps: &[LookStamp], quarter: u8, w: u32, h: u32, size: Vec2) -> Vec<u8> {
    let upp = size.x / w as f32;
    let mut canvas = Canvas { origin: -size * 0.5, w, h, px: vec![LinearRgba::NONE; (w * h) as usize], upp };
    let turn = quarter as f32 * std::f32::consts::FRAC_PI_2;
    for s in stamps {
        let stamp = Stamp {
            at: super::raft::turn(s.at, quarter),
            angle: s.angle + turn,
            size: s.size,
            rect: s.rect,
            flip_x: s.flip_x,
            flip_y: s.flip_y,
            tint: s.tint,
            burn: 0.0,
            art: &s.art,
            source: s.source,
            z: s.z,
        };
        canvas.paint(&stamp);
    }
    canvas.rim();
    let mut bytes = Vec::with_capacity((w * h * 4) as usize);
    for y in (0..h).rev() {
        for x in 0..w {
            let c = canvas.px[(y * w + x) as usize];
            let straight = if c.alpha > 0.0 {
                LinearRgba::new(c.red / c.alpha, c.green / c.alpha, c.blue / c.alpha, c.alpha.min(1.0))
            } else {
                LinearRgba::NONE
            };
            bytes.extend_from_slice(&Color::LinearRgba(straight).to_srgba().to_u8_array());
        }
    }
    bytes
}

#[cfg(test)]
mod tests {
    use super::*;
    use bevy::asset::RenderAssetUsages;
    use bevy::render::render_resource::{Extent3d, TextureDimension, TextureFormat};

    fn art(px: [u8; 4]) -> Image {
        Image::new(Extent3d { width: 2, height: 2, depth_or_array_layers: 1 }, TextureDimension::D2, px.repeat(4), TextureFormat::Rgba8UnormSrgb, RenderAssetUsages::all())
    }

    fn roof_at(art: AssetId<Image>, z: f32) -> RoofSource {
        RoofSource { art, rect: None, size: Some(Vec2::splat(10.0)), scale: Vec2::ONE, at: Vec2::ZERO, angle: 0.0, flip_x: false, flip_y: false, tint: LinearRgba::WHITE, z }
    }

    /// Stamps are made on the painter thread from copies of the art: bottom
    /// up, art that never loaded left out, no art drawn as its colour, and
    /// the shrunk art kept for the next look.
    #[test]
    fn a_looks_stamps_are_made_from_copies_of_its_art() {
        let mut images = Assets::<Image>::default();
        let red = images.add(art([255, 0, 0, 255])).id();
        let blue = images.add(art([0, 0, 255, 255])).id();
        let never = images.reserve_handle().id();
        let none = Handle::<Image>::default().id();
        let blocks = vec![BlockSource { art: red, part: (0, 0, 1, 1), at: Vec2::ZERO, z: 0.5 }];
        let roof = vec![roof_at(blue, 2.9), roof_at(never, 2.5), roof_at(none, 2.1)];
        let mips = Mutex::new(HashMap::new());
        let copies = vec![(red, images.get(red).unwrap().clone()), (blue, images.get(blue).unwrap().clone())];
        let stamps = lay_out_stamps(&blocks, &roof, copies, &mips, none);
        let order: Vec<AssetId<Image>> = stamps.iter().map(|s| s.source).collect();
        assert_eq!(order, vec![red, none, blue]);
        assert_eq!(stamps[0].rect, Rect::new(0.0, 0.0, 2.0, 2.0), "a whole one-cell part");
        assert_eq!(stamps[2].size, Vec2::splat(10.0));
        assert!(mips.lock().unwrap().contains_key(&red) && mips.lock().unwrap().contains_key(&blue));
        // The next look needs no copies of art already shrunk.
        let again = lay_out_stamps(&blocks, &roof, Vec::new(), &mips, none);
        assert_eq!(again.len(), 3);
    }
}
