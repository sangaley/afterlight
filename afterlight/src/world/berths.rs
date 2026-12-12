//! The player's berths: where your ship parks at a station.
//!
//! There used to be one, at the end of the east arm. Now every empty berth
//! along a station's arms is one you can take, if your ship fits it. Each
//! berth is the size of the ship it was laid out for, so a big ship can't
//! squeeze into a small one. The east arm's berth stays, open at its far
//! end: the large berth every station keeps, so nobody is ever turned away.
//!
//! Your ship parks the way it always has, nose to the east, so the shipyard
//! looks as it always did. It fits a berth when its length (east-west) and
//! its width (north-south) both fit inside the berth's outline. A berth
//! whose ship lay north-south takes only a short ship broadside.
//!
//! Which one: the smallest size of berth your ship fits that has one free,
//! and of those the nearest. Small ships leave the big berths to big ships.

use bevy::prelude::*;

use super::raft::{outline, Mooring, CELL};
use super::raft_life::RaftLive;

/// How big a berth is, by the long side of the ship it was laid out for.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub enum BerthSize {
    Small,
    Medium,
    Large,
}

impl BerthSize {
    /// Long side, in blocks: under 45 small, under 75 medium.
    pub fn of_long(long: f32) -> Self {
        let cells = long / CELL;
        if cells < 45.0 {
            BerthSize::Small
        } else if cells < 75.0 {
            BerthSize::Medium
        } else {
            BerthSize::Large
        }
    }

    pub fn label(self) -> &'static str {
        match self {
            BerthSize::Small => "small",
            BerthSize::Medium => "medium",
            BerthSize::Large => "large",
        }
    }
}

/// The ship's outline, parked nose east: half its length (x) and width (y),
/// and how far the middle of that is from the ship's own centre.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Footprint {
    pub half: Vec2,
    pub offset: Vec2,
}

impl Footprint {
    /// From the ship's collision circles (its own frame).
    pub fn of(circles: &[(Vec2, f32)]) -> Self {
        let mut lo = Vec2::splat(f32::MAX);
        let mut hi = Vec2::splat(f32::MIN);
        for (c, r) in circles {
            lo = lo.min(*c - Vec2::splat(*r));
            hi = hi.max(*c + Vec2::splat(*r));
        }
        if circles.is_empty() {
            return Self::round(1_200.0);
        }
        Self { half: (hi - lo) * 0.5, offset: (hi + lo) * 0.5 }
    }

    /// A ship known only by how far it reaches.
    pub fn round(radius: f32) -> Self {
        Self { half: Vec2::splat(radius), offset: Vec2::ZERO }
    }
}

/// A berth the player can take. Positions are from the station's centre.
#[derive(Clone, Debug, PartialEq)]
pub struct Berth {
    /// Its number on the station (None: the east arm's open berth).
    pub slot: Option<usize>,
    /// Where the ship's centre sits, parked.
    pub park: Vec2,
    /// Out from the berth, the way in and out (one of the four).
    pub lane: Vec2,
    /// Where the walkway meets the station.
    pub tip: Vec2,
    /// From the ship's centre to its side nearest the station, along the lane.
    pub ship_edge: f32,
    /// The lane lights, this far either side of it.
    pub lane_half: f32,
    pub size: BerthSize,
}

impl Berth {
    /// Which side of the station it opens to, for traffic control.
    pub fn side(&self) -> &'static str {
        let l = self.lane;
        if l.x > 0.5 {
            "east"
        } else if l.x < -0.5 {
            "west"
        } else if l.y > 0.0 {
            "north"
        } else {
            "south"
        }
    }

    /// What traffic control calls it.
    pub fn called(&self) -> String {
        match self.slot {
            None if self.lane.x > 0.5 => format!("berth called  -  {}, the east arm", self.size.label()),
            None => format!("berth called  -  {}, off the {} side", self.size.label(), self.side()),
            Some(n) => format!("berth {} called  -  {}, {} side", n + 1, self.size.label(), self.side()),
        }
    }
}

/// Open berths off a station's other three sides, just outside all of it
/// (`extent`): any size, for when the east arm's lane runs into a planet and
/// nothing else fits. No walkway to speak of: the ship lies off the station.
pub fn outer_berths(extent: f32, ship_radius: f32) -> Vec<Berth> {
    [Vec2::NEG_X, Vec2::Y, Vec2::NEG_Y]
        .into_iter()
        .map(|lane| Berth {
            slot: None,
            park: lane * (extent + ship_radius + 1_500.0),
            lane,
            tip: lane * (extent + ship_radius * 0.2 + 1_500.0),
            ship_edge: ship_radius * 0.8,
            lane_half: 2_200.0,
            size: BerthSize::Large,
        })
        .collect()
}

/// The east arm's berth: open at its end, any size, never taken by traffic.
/// `tip` is how far east of the middle the arm ends.
pub fn east_lane(tip: f32, ship_radius: f32) -> Berth {
    Berth {
        slot: None,
        park: super::home_base::berth_position(Vec2::ZERO, tip, ship_radius),
        lane: Vec2::X,
        tip: Vec2::X * tip,
        ship_edge: ship_radius * 0.8,
        lane_half: 2_200.0,
        size: BerthSize::Large,
    }
}

/// The berth `spare` as one the ship could take: None if the ship doesn't
/// fit it, or its way out runs into something (`solid`: every outline on
/// the station but its own).
fn as_berth(spare: &Mooring, ship: &Footprint, solid: &[(Option<usize>, Rect)], extent: f32) -> Option<Berth> {
    let slot = spare.slot?;
    let rect = outline(spare, 0.0)?;
    let half = rect.half_size();
    if ship.half.x > half.x || ship.half.y > half.y {
        return None;
    }
    let lane = (spare.at - spare.dock).normalize_or_zero();
    if lane == Vec2::ZERO {
        return None;
    }
    // Square to the grid: berths face one of the four ways.
    let lane = if lane.x.abs() >= lane.y.abs() { Vec2::new(lane.x.signum(), 0.0) } else { Vec2::new(0.0, lane.y.signum()) };
    let across = lane.perp().abs();
    let centre = rect.center();
    // The way out: from the berth's outer end to well past the station, as
    // wide as the ship and a block either side. Nothing may stand in it.
    let side = ship.half.dot(across) + CELL;
    let from = centre + lane * half.dot(lane.abs());
    let to = centre + lane * (extent + ship.half.length() + 2_000.0);
    let corridor = Rect::from_corners(from - lane.perp() * side, to + lane.perp() * side);
    if solid.iter().any(|(s, r)| *s != Some(slot) && !r.intersect(corridor).is_empty()) {
        return None;
    }
    Some(Berth {
        slot: Some(slot),
        park: centre - ship.offset,
        lane,
        tip: spare.dock,
        ship_edge: ship.half.dot(lane.abs()) - ship.offset.dot(lane),
        lane_half: side + 400.0,
        size: BerthSize::of_long(rect.size().max_element()),
    })
}

/// Every outline on the station: what's moored, what's empty, what's on its
/// way in or out. Berth number with each.
fn solids(live: &RaftLive) -> Vec<(Option<usize>, Rect)> {
    live.plan
        .moorings
        .iter()
        .chain(&live.plan.spares)
        .chain(&live.departing)
        .chain(&live.arriving)
        .filter_map(|m| Some((m.slot, outline(m, 0.0)?)))
        .collect()
}

/// The berths free for a ship this size: empty, not being moored into,
/// fitting, with a clear way out. Not the east arm's.
pub fn free_berths(live: &RaftLive, ship: &Footprint) -> Vec<Berth> {
    let solid = solids(live);
    live.plan
        .spares
        .iter()
        .filter(|m| m.slot.is_some_and(|s| !live.busy.contains(&s) && !live.visitors.contains_key(&s)))
        .filter_map(|m| as_berth(m, ship, &solid, live.plan.extent))
        .collect()
}

/// How much further a ship will fly to leave a bigger berth free, per size
/// it would take up: going round a big station costs more than it's worth.
pub const SIZE_DETOUR: f32 = 20_000.0;

/// How far it is in to `b` from `from`: round the station (a station
/// `extent` across, a ship reaching `ship_radius`) to the gate, then the lane.
fn way_in(b: &Berth, from: Vec2, extent: f32, ship_radius: f32) -> f32 {
    let gate = b.park + b.lane * super::docking::GATE;
    let path = super::docking::transit_path(from, gate, b.lane, Vec2::ZERO, extent, ship_radius, &[]);
    path.windows(2).map(|w| w[0].distance(w[1])).sum::<f32>() + super::docking::GATE
}

/// The berths to call for a ship at `from` (from the station's centre), best
/// first: the smallest it fits, unless that's a long way round and a bigger
/// one is near. The east arm's is always among them.
pub fn ranked(free: Vec<Berth>, east: Berth, from: Vec2, extent: f32, ship_radius: f32) -> Vec<Berth> {
    let mut all: Vec<(f32, Berth)> = free
        .into_iter()
        .chain(std::iter::once(east))
        .map(|b| (way_in(&b, from, extent, ship_radius) + b.size as u8 as f32 * SIZE_DETOUR, b))
        .collect();
    all.sort_by(|a, b| a.0.total_cmp(&b.0));
    all.into_iter().map(|(_, b)| b).collect()
}

/// The berth to call (the best of `ranked`), with how many there were to
/// pick from.
pub fn choose(free: Vec<Berth>, east: Berth, from: Vec2, extent: f32, ship_radius: f32) -> (Berth, usize) {
    let all = ranked(free, east, from, extent, ship_radius);
    let count = all.len();
    (all.into_iter().next().expect("the east arm is always there"), count)
}

/// The berth a ship parked at `at` (from the station's centre) sits in, if
/// any: after a load the game knows where the ship is, not which berth.
pub fn berth_at(live: &RaftLive, ship: &Footprint, east: Berth, at: Vec2) -> Option<Berth> {
    let solid = solids(live);
    live.plan
        .spares
        .iter()
        .filter_map(|m| as_berth(m, ship, &solid, live.plan.extent))
        .chain(std::iter::once(east))
        .find(|b| b.park.distance(at) < 400.0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn station(seed: u64) -> RaftLive {
        let look = super::super::station_style::look(None);
        let pool = super::super::raft::pool_for(None);
        let plan = super::super::raft::plan_for(seed, 12, &look, 60, 260.0, &pool);
        RaftLive::for_owner(plan, seed, None, look.theme, pool, false)
    }

    fn ship(length: f32, width: f32) -> Footprint {
        Footprint { half: Vec2::new(length, width) * 0.5, offset: Vec2::ZERO }
    }

    /// A ship parked in a berth sits inside its outline, and its way out
    /// runs clear of everything else on the station.
    #[test]
    fn a_parked_ship_fits_its_berth_and_its_way_out_is_clear() {
        let mut seen = 0;
        for seed in 1..12 {
            let live = station(seed);
            let solid = solids(&live);
            for ship in [ship(1_800.0, 900.0), ship(3_000.0, 1_400.0), ship(5_000.0, 2_200.0)] {
                for b in free_berths(&live, &ship) {
                    seen += 1;
                    let me = Rect::from_center_half_size(b.park + ship.offset, ship.half);
                    let spare = live.plan.spares.iter().find(|m| m.slot == b.slot).unwrap();
                    let room = outline(spare, 1.0).unwrap();
                    assert!(room.contains(me.min) && room.contains(me.max), "seed {seed}: berth {:?} too small for {:?}", b.slot, ship.half * 2.0);
                    for (s, r) in &solid {
                        if *s != b.slot {
                            assert!(r.intersect(me).is_empty(), "seed {seed}: parked in berth {:?} across {s:?}", b.slot);
                        }
                    }
                    // Out along the lane, nothing in the way.
                    for k in 1..40 {
                        let at = Rect::from_center_half_size(b.park + ship.offset + b.lane * (k as f32 * 1_000.0), ship.half);
                        let hit = solid.iter().find(|(s, r)| *s != b.slot && !r.intersect(at).is_empty());
                        assert!(hit.is_none(), "seed {seed}: berth {:?} leaves through {:?}", b.slot, hit.map(|h| h.0));
                    }
                }
            }
        }
        assert!(seen > 20, "only {seen} berths found in 11 stations");
    }

    /// The bigger the ship, the fewer berths it fits: a big one can't take
    /// a small berth, and some ships fit only the east arm's.
    #[test]
    fn big_ships_fit_fewer_berths() {
        let live = station(3);
        let counts: Vec<usize> = [1_000.0, 2_000.0, 3_500.0, 6_000.0, 12_000.0]
            .iter()
            .map(|l| free_berths(&live, &ship(*l, *l * 0.45)).len())
            .collect();
        assert!(counts.windows(2).all(|w| w[0] >= w[1]), "{counts:?}");
        assert!(counts[0] > counts[4], "{counts:?}");
        assert_eq!(counts[4], 0, "a 12 km ship fit a berth: {counts:?}");
        for b in free_berths(&live, &ship(3_500.0, 1_500.0)) {
            assert!(b.size >= BerthSize::of_long(3_500.0), "a 3.5 km ship called to a {} berth", b.size.label());
        }
    }

    /// Length and width both count: a long thin ship and a short wide one.
    #[test]
    fn length_and_width_both_count() {
        let spare = Mooring { design: "", at: Vec2::ZERO, quarter: 0, level: 0.0, street: None, slot: Some(0), dock: Vec2::new(-3_000.0, 0.0) };
        // No design, no outline: nothing fits a berth of nothing.
        assert!(as_berth(&spare, &ship(100.0, 100.0), &[], 10_000.0).is_none());
        let live = station(5);
        let any = live.plan.spares.iter().filter_map(|m| outline(m, 0.0).map(|r| (m, r))).next().unwrap();
        let (m, r) = any;
        let solid: Vec<(Option<usize>, Rect)> = Vec::new();
        let s = r.size();
        assert!(as_berth(m, &ship(s.x - 10.0, s.y - 10.0), &solid, 0.0).is_some());
        assert!(as_berth(m, &ship(s.x + 10.0, s.y - 10.0), &solid, 0.0).is_none(), "too long");
        assert!(as_berth(m, &ship(s.x - 10.0, s.y + 10.0), &solid, 0.0).is_none(), "too wide");
    }

    /// The smallest size that fits first, then the nearest; a bigger one
    /// when the smaller is a long way round; the east arm's when nothing
    /// else fits.
    #[test]
    fn the_smallest_fitting_size_unless_it_is_a_long_way_round() {
        let b = |slot, park: Vec2, lane, size| Berth { slot: Some(slot), park, lane, tip: park, ship_edge: 0.0, lane_half: 0.0, size };
        let east = east_lane(19_000.0, 1_200.0);
        let (extent, ship) = (20_000.0, 1_200.0);
        let north = Vec2::new(0.0, 60_000.0);
        let free = vec![
            b(1, Vec2::new(0.0, 22_000.0), Vec2::Y, BerthSize::Large),
            b(2, Vec2::new(0.0, -22_000.0), Vec2::NEG_Y, BerthSize::Medium),
            b(3, Vec2::new(4_000.0, 22_000.0), Vec2::Y, BerthSize::Medium),
            b(4, Vec2::new(-4_000.0, 23_000.0), Vec2::Y, BerthSize::Small),
        ];
        let (got, count) = choose(free.clone(), east.clone(), north, extent, ship);
        assert_eq!(got.slot, Some(4), "the small one on this side");
        assert_eq!(count, 5);
        // Only the far side's medium and this side's large: the large.
        let (got, _) = choose(vec![free[0].clone(), free[1].clone()], east.clone(), north, extent, ship);
        assert_eq!(got.slot, Some(1), "went the long way round for a medium");
        let (got, count) = choose(Vec::new(), east.clone(), north, extent, ship);
        assert_eq!(got, east);
        assert_eq!(count, 1);
    }

    /// A berth taken by a trader, or with one on its way in, isn't offered;
    /// nor is the one the player holds, to a trader.
    #[test]
    fn taken_berths_are_not_offered() {
        let mut live = station(7);
        let ship = ship(1_500.0, 800.0);
        let free = free_berths(&live, &ship);
        let first = free[0].slot.unwrap();
        live.visitors.insert(first, 9);
        assert!(free_berths(&live, &ship).iter().all(|b| b.slot != Some(first)));
        live.visitors.clear();
        live.busy.insert(first);
        assert!(free_berths(&live, &ship).iter().all(|b| b.slot != Some(first)));
        live.busy.clear();
        live.player = Some(first);
        let trader = super::super::raft_life::berth_for(&live, crate::ai_ship::components::AiShipType::TerranHegemony, None);
        assert!(trader.is_some_and(|(_, m)| m.slot != Some(first)));
    }

    /// After a load the ship is where it was; the berth is found from that.
    #[test]
    fn the_berth_is_found_from_where_the_ship_is() {
        let live = station(4);
        let ship = ship(1_500.0, 800.0);
        let east = east_lane(17_000.0, 1_200.0);
        for b in free_berths(&live, &ship) {
            assert_eq!(berth_at(&live, &ship, east.clone(), b.park + Vec2::splat(50.0)).map(|f| f.slot), Some(b.slot));
        }
        assert_eq!(berth_at(&live, &ship, east.clone(), east.park), Some(east));
    }
}
