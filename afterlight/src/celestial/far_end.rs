//! What the far end of a jump still has to load.
//!
//! A jump between stars used to charge for a time set by its distance, and
//! end whether or not the place it went to was there: the station's arms,
//! moored ships and hulls came in around you afterwards. Now the charge IS
//! the loading. `watch_far_end` counts what is still coming, the light in
//! the ship spreads as far as the loading has got (vfx::warp_light reads the
//! charge), and the drive fires once most of it is there -- never sooner
//! than CHARGE_S, so a jump still weighs more than a dash, and never later
//! than LONGEST_S, so a picture that never comes can't strand the ship.
//!
//! `StillToCome` is the count itself; the loading curtain (ui::loading)
//! goes by the same one.

use bevy::ecs::system::SystemParam;
use bevy::prelude::*;

use super::components::WarpCharging;
use super::resources::{SystemStreamingManager, WarpPreload};
use crate::components::Ship;

/// The shortest charge between stars, in seconds.
pub const CHARGE_S: f32 = 4.0;
/// The longest a charge waits for the far end.
pub const LONGEST_S: f32 = 25.0;
/// Seconds after the far end is put down before the count means anything:
/// its pictures are asked for over the frames that follow.
const SETTLE_S: f32 = 0.5;
/// How long the count has to stay low: pictures ask for pictures.
const CALM_S: f32 = 0.4;
/// Of everything there was to load, how much may be left when it fires.
const MAY_BE_LEFT: f32 = 0.05;
/// Seconds between counts: it looks at every sprite there is.
const COUNT_EVERY: f32 = 0.1;

/// What is still on its way into the world, whoever asked for it.
#[derive(SystemParam)]
pub struct StillToCome<'w, 's> {
    assets: Res<'w, AssetServer>,
    images: Res<'w, Assets<Image>>,
    bakes: Option<Res<'w, crate::world::raft_art::RaftBakes>>,
    looks: Option<Res<'w, crate::world::raft_look::ShipLooks>>,
    sprites: Query<'w, 's, &'static Sprite>,
    bare_roofs: Query<'w, 's, (), (With<crate::vfx::ship_roof::RoofFrame>, Without<crate::vfx::roof_mesh::RoofMeshes>)>,
}

impl StillToCome<'_, '_> {
    /// Station pictures not laid out yet.
    pub fn layouts(&self) -> usize {
        self.bakes.as_ref().map_or(0, |b| b.left())
    }

    /// Station pictures laid out and not painted over yet.
    pub fn paintings(&self) -> usize {
        match (&self.bakes, &self.looks) {
            (Some(b), Some(l)) if crate::world::raft_look::ship_look() => l.left(b),
            _ => 0,
        }
    }

    /// Sprites whose art hasn't come.
    pub fn art(&self) -> usize {
        let none = Handle::<Image>::default().id();
        self.sprites
            .iter()
            .filter(|s| {
                let id = s.image.id();
                id != none && !self.images.contains(id) && !self.assets.load_state(id).is_failed()
            })
            .count()
    }

    /// Ships without their roofs on.
    pub fn roofs(&self) -> usize {
        self.bare_roofs.iter().count()
    }

    pub fn all(&self) -> usize {
        self.layouts() + self.paintings() + self.art() + self.roofs()
    }
}

/// Seconds this frame took by the clock on the wall: loading goes no faster
/// for time in the game being run at four times the speed. None while paused.
pub fn real_seconds(time: &Time<Virtual>) -> f32 {
    time.delta_secs() / time.relative_speed().max(0.01)
}

/// How the loading at the far end of a charging jump is getting on.
#[derive(Clone, Debug, Default)]
pub struct FarEnd {
    /// Seconds since the charge began, and since the far end was put down.
    pub waited: f32,
    since_down: f32,
    /// The most there has been to load at once, and what there is now.
    pub most: usize,
    pub left: usize,
    calm: f32,
    /// How much of it is there, 0 to 1.
    pub share: f32,
    /// Enough of it is there to come out.
    pub ready: bool,
    counted: f32,
}

impl FarEnd {
    /// `dt` more seconds, with `down` whether the far end has been put into
    /// the world at all, and `count` what is left to load, asked for only
    /// when it's time to count again.
    pub fn step(&mut self, dt: f32, down: bool, count: impl FnOnce() -> usize) {
        self.waited += dt;
        if self.ready {
            return;
        }
        if self.waited >= LONGEST_S {
            self.ready = true;
            return;
        }
        if !down {
            return;
        }
        self.since_down += dt;
        self.counted += dt;
        if self.counted < COUNT_EVERY {
            return;
        }
        let since = std::mem::take(&mut self.counted);
        self.left = count();
        self.most = self.most.max(self.left);
        self.share = if self.most == 0 { 1.0 } else { 1.0 - self.left as f32 / self.most as f32 };
        let few = self.left as f32 <= (self.most as f32 * MAY_BE_LEFT).max(2.0);
        self.calm = if few { self.calm + since } else { 0.0 };
        self.ready = self.since_down >= SETTLE_S && self.calm >= CALM_S;
    }

    /// Where a charge at `p` (0 to 1) is `dt` seconds later: spreading as the
    /// loading does, holding short of the end until it's ready, then through.
    pub fn charge(&self, p: f32, dt: f32) -> f32 {
        // Some of it is only the drive spinning up; the rest is the loading.
        let goal = if self.ready { 1.0 } else { 0.25 + 0.65 * self.share };
        // Kept waiting past the shortest charge, the last of it goes quickly.
        let rate = if self.ready && self.waited >= CHARGE_S { 1.0 } else { 1.0 / CHARGE_S };
        (p + rate * dt).min(goal).max(p).min(1.0)
    }
}

/// Keep count of what the far end of a charging jump still has to load.
pub fn watch_far_end(
    time: Res<Time<Virtual>>,
    mut preload: ResMut<WarpPreload>,
    streaming: Res<SystemStreamingManager>,
    ship: Query<&WarpCharging, With<Ship>>,
    coming: StillToCome,
) {
    let Ok(charge) = ship.single() else { return };
    if !charge.until_loaded || preload.target != Some(charge.target) {
        return;
    }
    // Open space has nothing to put down, nor has the system you're in.
    let down = preload.system.is_none() || preload.info.is_some() || preload.system == streaming.loaded_system;
    let was = preload.far.ready;
    let early = preload.far.waited < CHARGE_S;
    preload.far.step(real_seconds(&time), down, || coming.all());
    let far = &preload.far;
    if early && far.waited >= CHARGE_S && !far.ready {
        info!("WARP waiting on the far end: {} of {} still to load at {CHARGE_S:.0} s", far.left, far.most);
    }
    if far.ready && !was {
        if far.waited >= LONGEST_S {
            warn!("WARP far end not loaded after {LONGEST_S:.0} s ({} of {} left): jumping anyway", far.left, far.most);
        } else {
            info!("WARP far end loaded in {:.1} s ({} of {} left)", far.waited, far.left, far.most);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run a charge at 60 fps against a loading that has `left(t)` to go,
    /// put down after half a second. Returns how long it took, and how much
    /// was left when the drive fired.
    fn jump(left: impl Fn(f32) -> usize) -> (f32, usize) {
        let (mut far, mut p, mut t) = (FarEnd::default(), 0.0f32, 0.0f32);
        let dt = 1.0 / 60.0;
        while p < 1.0 {
            t += dt;
            assert!(t < 60.0, "the drive never fired");
            far.step(dt, t > 0.5, || left(t));
            let next = far.charge(p, dt);
            assert!(next >= p, "the charge ran backwards");
            p = next;
        }
        (t, left(t))
    }

    /// Nothing to wait for: the shortest charge, no more.
    #[test]
    fn a_loaded_far_end_takes_the_shortest_charge() {
        let (t, _) = jump(|_| 0);
        assert!((t - CHARGE_S).abs() < 0.1, "{t} s with nothing to load");
        // Loaded in good time is the same.
        let (t, _) = jump(|t| if t < 2.0 { 300 } else { 0 });
        assert!((CHARGE_S - 0.1..CHARGE_S + 1.0).contains(&t), "{t} s for two seconds of loading");
    }

    /// The jump lasts as long as the loading does, and comes out to a place
    /// that is mostly there.
    #[test]
    fn the_jump_lasts_as_long_as_the_loading() {
        for secs in [6.0f32, 9.0, 14.0] {
            let load = move |t: f32| (400.0 * (1.0 - t / secs)).max(0.0) as usize;
            let (t, left) = jump(load);
            assert!(t >= secs * 0.9 && t <= secs + 2.0, "{t} s for {secs} s of loading");
            assert!(left <= 20, "came out with {left} of 400 to go");
        }
    }

    /// Pictures that ask for more pictures don't fire it in the gap between.
    #[test]
    fn a_lull_is_not_the_end_of_it() {
        let (t, _) = jump(|t| if (3.0..3.2).contains(&t) { 0 } else if t < 7.0 { 200 } else { 0 });
        assert!(t >= 7.0, "fired at {t} s, in the lull");
    }

    /// Something that never loads can't strand the ship.
    #[test]
    fn it_goes_in_the_end() {
        let (t, _) = jump(|_| 50);
        assert!(t >= LONGEST_S && t < LONGEST_S + 2.0, "{t} s");
    }
}
