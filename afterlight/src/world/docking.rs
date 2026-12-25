//! Docking and casting off, shown rather than cut.
//!
//! F near a station used to put the ship straight on its berth. Now (unless
//! Settings > Docking says Instant) it is flown in the way a real ship comes
//! alongside -- the way crewed spacecraft dock, scaled to the game:
//!
//! 1. Brake. Traffic control calls a berth and the ship burns off whatever
//!    speed it had, turning toward its way in. It doesn't stop dead.
//! 2. Transit to the gate, a hold point out along the berth's lane: turn
//!    onto the course first, burn, coast, slow down (round the station if
//!    it was on the far side, never through it).
//! 3. Hold at the gate, stopped, and turn about: the berth is backed into,
//!    so the ship can leave nose first.
//! 4. Final approach on thrusters: backing in down the lane, slower and
//!    slower the nearer it gets, to a creep for the last stretch.
//! 5. Contact: the soft capture gives a little and settles.
//! 6. Hard dock: the clamps close, the walkway swings out, the pressure is
//!    evened out, and the hatch opens. Then the old docking step runs:
//!    berth, top-ups, the station's services.
//!
//! Launching runs it backwards: walkway in, clamps off, a gentle push away on
//! thrusters, then the main engines, and the ship is handed back to you
//! moving -- not dropped dead in space. F skips either at any point.
//!
//! The motion is simulated, not keyframed: a speed and a turn rate that
//! change only as fast as the ship could change them, so nothing jumps. The
//! ship is moved by setting its transform after physics, so nothing else has
//! to know a sequence is running.

use bevy::prelude::*;

use super::home_base::SystemStations;
use crate::components::{Ship, ShipPhysics, Velocity};
use crate::states::GameState;

/// How docking is shown (Settings > Docking): 0 Full, 1 Short, 2 Instant.
pub fn style(settings: &crate::ui::menu_buttons::GameSettings) -> u8 {
    settings.docking % 3
}

/// The hold point, this far out along the lane from the berth.
pub const GATE: f32 = 9_000.0;

/// How the ship flies a docking (Full). Short flies it twice as briskly.
#[derive(Clone, Copy, Debug)]
pub struct Handling {
    /// Burning off the speed it had when docking was called.
    pub brake: f32,
    /// Transit: top speed, speeding up, slowing down.
    pub cruise: f32,
    pub accel: f32,
    pub decel: f32,
    /// Turning: angular acceleration and top turn rate.
    pub turn_accel: f32,
    pub turn_max: f32,
    /// Final approach: top speed, how fast it changes, the creep at the end,
    /// and how speed falls off with the range left (speed = range x this).
    pub final_max: f32,
    pub final_accel: f32,
    pub creep: f32,
    pub final_k: f32,
    /// Seconds: at least this long calling the berth; held at the gate once
    /// turned about; contact settling; clamps; walkway; pressure.
    pub call: f32,
    pub hold: f32,
    pub contact: f32,
    pub clamps: f32,
    pub walkway: f32,
    pub pressure: f32,
    /// Leaving: the thruster push, then the main engines.
    pub push: f32,
    pub push_accel: f32,
    pub depart: f32,
    pub depart_accel: f32,
}

impl Handling {
    pub const FULL: Handling = Handling {
        brake: 3_000.0,
        cruise: 4_200.0,
        accel: 2_000.0,
        decel: 1_600.0,
        turn_accel: 1.3,
        turn_max: 0.9,
        final_max: 1_400.0,
        final_accel: 600.0,
        creep: 200.0,
        final_k: 0.6,
        call: 1.5,
        hold: 1.2,
        contact: 1.2,
        clamps: 0.6,
        walkway: 1.8,
        pressure: 1.4,
        push: 450.0,
        push_accel: 300.0,
        depart: 3_600.0,
        depart_accel: 1_600.0,
    };

    pub fn of(short: bool) -> Handling {
        let h = Self::FULL;
        if !short {
            return h;
        }
        let (fast, quick, brief) = (2.0, 1.6, 0.5);
        Handling {
            brake: h.brake * fast,
            cruise: h.cruise * fast,
            accel: h.accel * fast,
            decel: h.decel * fast,
            turn_accel: h.turn_accel * quick * quick,
            turn_max: h.turn_max * quick,
            final_max: h.final_max * fast,
            final_accel: h.final_accel * fast,
            creep: h.creep * fast,
            final_k: h.final_k * fast,
            call: h.call * brief,
            hold: h.hold * brief,
            contact: h.contact * brief,
            clamps: h.clamps * brief,
            walkway: h.walkway * brief,
            pressure: h.pressure * brief,
            push: h.push * fast,
            push_accel: h.push_accel * fast,
            depart: h.depart,
            depart_accel: h.depart_accel * fast,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Leg {
    /// Traffic control calls the berth; the ship burns off its speed.
    Brake,
    /// Flown to the gate.
    Transit,
    /// Stopped at the gate, turning about.
    Hold,
    /// Backing in down the lane.
    Final,
    /// Soft capture: it gives a little and settles.
    Contact,
    /// Clamps, walkway, pressure.
    Berth,
    /// Casting off: walkway in, clamps off.
    CastOff,
    /// Pushed off, then away on the main engines.
    Leave,
}

#[derive(Clone, Debug)]
pub struct Run {
    pub station: usize,
    /// A station that moves (a faction starport, riding its planet): the
    /// whole run is flown relative to it. Everything below is where it was
    /// when the run began (`origin`); each frame it is carried along by how
    /// far the station has gone since.
    pub anchor: Option<Entity>,
    pub origin: Vec2,
    /// Its name, for the traffic notes, where it isn't one of the system's
    /// stations.
    pub name: String,
    pub leg: Leg,
    /// Seconds into this leg, and into the whole run.
    pub t: f32,
    pub clock: f32,
    /// The ship as the sequence flies it.
    pub pos: Vec2,
    pub vel: Vec2,
    pub angle: f32,
    pub omega: f32,
    /// Speed along the way (transit, final, leaving).
    pub speed: f32,
    /// Picked the ship's own motion up yet (the first frame).
    pub started: bool,
    pub berth: Vec2,
    pub station_pos: Vec2,
    pub extent: f32,
    /// The way to the gate (a dense polyline, `transit_path`) and its
    /// length table, set at transit.
    pub path: Vec<Vec2>,
    pub lut: Vec<f32>,
    pub s: f32,
    /// Seconds turned about and holding at the gate.
    pub held: f32,
    /// Where the walkway meets the station, and the ship's near side.
    pub tip: Vec2,
    pub ship_edge: f32,
    /// Out from the berth (world::berths): the gate is out along it, and
    /// the ship comes in and leaves along it.
    pub lane: Vec2,
    /// The lane lights, this far either side.
    pub lane_half: f32,
    /// How far the ship reaches, for the way round the station.
    pub ship_radius: f32,
    /// Planets to keep clear of on the way in (centre, radius).
    pub avoid: Vec<(Vec2, f32)>,
    pub short: bool,
    /// How far the walkway is out, 0-1; the main engines' throttle shown.
    pub walk: f32,
    pub throttle: f32,
    /// A traffic note to put up, taken by the system.
    pub note: Option<(String, &'static str)>,
}

/// What a step of the sequence came to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Step {
    Going,
    /// Docked: on the berth, walkway out.
    Docked,
    /// Clear of the station: the ship is the player's again.
    Clear,
}

impl Run {
    #[allow(clippy::too_many_arguments)]
    fn new(station: usize, leg: Leg, at: Vec2, angle: f32, station_pos: Vec2, extent: f32, b: &super::berths::Berth, ship_radius: f32, short: bool) -> Self {
        Self {
            station,
            anchor: None,
            origin: Vec2::ZERO,
            name: String::new(),
            leg,
            t: 0.0,
            clock: 0.0,
            pos: at,
            vel: Vec2::ZERO,
            angle,
            omega: 0.0,
            speed: 0.0,
            started: false,
            berth: station_pos + b.park,
            station_pos,
            extent,
            path: vec![at],
            lut: Vec::new(),
            s: 0.0,
            held: 0.0,
            tip: station_pos + b.tip,
            ship_edge: b.ship_edge,
            lane: b.lane,
            lane_half: b.lane_half,
            ship_radius,
            avoid: Vec::new(),
            short,
            walk: 0.0,
            throttle: 0.0,
            note: None,
        }
    }

    pub fn gate(&self) -> Vec2 {
        self.berth + self.lane * GATE
    }

    pub fn docking_in(&self) -> bool {
        !matches!(self.leg, Leg::CastOff | Leg::Leave)
    }

    fn to(&mut self, leg: Leg) {
        self.leg = leg;
        self.t = 0.0;
    }

    /// One step of `dt` seconds.
    pub fn advance(&mut self, dt: f32) -> Step {
        let h = Handling::of(self.short);
        self.t += dt;
        self.clock += dt;
        self.throttle = 0.0;
        match self.leg {
            Leg::Brake => {
                // Burn off the speed it came in with, turning toward the way in.
                let v = self.vel.length();
                self.vel = if v <= h.brake * dt { Vec2::ZERO } else { self.vel * (1.0 - h.brake * dt / v) };
                self.pos += self.vel * dt;
                let toward = self.gate() - self.pos;
                if toward.length() > 1.0 {
                    turn(&mut self.angle, &mut self.omega, toward.to_angle(), dt, &h);
                }
                if self.vel == Vec2::ZERO && self.t >= h.call {
                    if self.pos.distance(self.gate()) < 600.0 {
                        self.pos = self.gate();
                        self.to(Leg::Hold);
                        self.note = Some(("holding at the gate  -  turning about".into(), "hands off  -  F skips"));
                    } else {
                        self.path = transit_path(self.pos, self.gate(), self.lane, self.station_pos, self.extent, self.ship_radius, &self.avoid);
                        self.lut = path_lengths(&self.path);
                        self.s = 0.0;
                        self.speed = 0.0;
                        self.to(Leg::Transit);
                        self.note = Some(("cleared to the gate".into(), "hands off  -  F skips"));
                    }
                }
            }
            Leg::Transit => {
                let total = *self.lut.last().unwrap_or(&0.0);
                // The way it runs here: looked at a little either side, so
                // the corners of the polyline don't jerk the nose.
                let tangent = point_at(&self.path, &self.lut, self.s + 200.0) - point_at(&self.path, &self.lut, self.s - 200.0);
                let heading = if tangent.length() > 1e-3 { tangent.to_angle() } else { self.angle };
                let err = turn(&mut self.angle, &mut self.omega, heading, dt, &h);
                // Turned onto the course before it burns: no crabbing along.
                let align = if err > 1.0 { 0.0 } else { err.cos().max(0.0).powi(6) };
                let left = (total - self.s).max(0.0);
                let want = (h.cruise * align).min((2.0 * h.decel * left).sqrt());
                let before = self.speed;
                self.speed = toward(self.speed, want, if want > self.speed { h.accel } else { h.decel }, dt);
                if self.speed > before + 1e-3 {
                    self.throttle = 1.0;
                }
                self.s = (self.s + self.speed * dt).min(total);
                self.pos = point_at(&self.path, &self.lut, self.s);
                if left - self.speed * dt <= 1.0 && self.speed < 120.0 {
                    self.pos = self.gate();
                    self.speed = 0.0;
                    self.to(Leg::Hold);
                    self.note = Some(("holding at the gate  -  turning about".into(), "hands off  -  F skips"));
                }
            }
            Leg::Hold => {
                // Turned about to face out along the lane: backed in, it
                // leaves nose first.
                let err = turn(&mut self.angle, &mut self.omega, 0.0, dt, &h);
                if err < 0.002 && self.omega.abs() < 0.01 {
                    self.angle = 0.0;
                    self.omega = 0.0;
                    self.held += dt;
                    if self.held >= h.hold {
                        self.speed = 0.0;
                        self.to(Leg::Final);
                        let how = if self.lane.x > 0.5 {
                            "backing in"
                        } else if self.lane.x < -0.5 {
                            "nosing in"
                        } else {
                            "in on thrusters"
                        };
                        self.note = Some((format!("cleared to approach  -  {how}"), "hands off  -  F skips"));
                    }
                }
            }
            Leg::Final => {
                let left = (self.pos - self.berth).dot(self.lane).max(0.0);
                let want = (left * h.final_k).clamp(h.creep, h.final_max);
                self.speed = toward(self.speed, want, h.final_accel, dt);
                if left <= self.speed * dt {
                    self.pos = self.berth;
                    self.to(Leg::Contact);
                    self.note = Some(("contact  -  soft capture".into(), ""));
                } else {
                    self.pos = self.berth + self.lane * (left - self.speed * dt);
                }
            }
            Leg::Contact => {
                // The capture ring gives under the ship's last creep and
                // springs it back: a small, damped sway onto the berth.
                let w = std::f32::consts::TAU / 0.9;
                let a = self.speed / w;
                let give = a * (w * self.t).sin() * (-3.5 * self.t).exp();
                self.pos = self.berth - self.lane * give;
                if self.t >= h.contact {
                    self.pos = self.berth;
                    self.speed = 0.0;
                    self.to(Leg::Berth);
                    self.note = Some(("hard dock  -  clamps on, walkway out".into(), ""));
                }
            }
            Leg::Berth => {
                self.pos = self.berth;
                self.walk = ease((self.t - h.clamps) / h.walkway);
                let out = h.clamps + h.walkway;
                if self.t >= out && self.t - dt < out {
                    self.note = Some(("pressure equal  -  hatch open".into(), ""));
                }
                if self.t >= out + h.pressure {
                    self.walk = 1.0;
                    return Step::Docked;
                }
            }
            Leg::CastOff => {
                self.pos = self.berth;
                self.walk = 1.0 - ease(self.t / h.walkway);
                if self.t >= h.walkway + h.clamps {
                    self.walk = 0.0;
                    self.speed = 0.0;
                    self.to(Leg::Leave);
                    self.note = Some(("clamps off  -  pushing clear".into(), ""));
                }
            }
            Leg::Leave => {
                // A gentle push on thrusters until clear of the berth, then
                // the main engines.
                // Out of a berth that doesn't face east, it turns onto the
                // lane once clear before the main engines light.
                let out = (self.pos - self.berth).dot(self.lane);
                let clear = out > 1_500.0;
                let heading = self.lane.to_angle();
                let off = if clear { turn(&mut self.angle, &mut self.omega, heading, dt, &h) } else { wrap(heading - self.angle).abs() };
                let burn = clear && off < 0.05;
                let (want, acc) = if burn { (h.depart, h.depart_accel) } else { (h.push, h.push_accel) };
                self.speed = toward(self.speed, want, acc, dt);
                if burn {
                    self.throttle = 1.0;
                }
                self.pos = self.berth + self.lane * (out + self.speed * dt);
                if out >= GATE + 3_000.0 {
                    return Step::Clear;
                }
            }
        }
        Step::Going
    }
}

/// The sequence under way, if any; and the station the ship is moored at.
#[derive(Resource, Default)]
pub struct Docking {
    pub run: Option<Run>,
    /// Arrived: home_base::station_docking finishes docking at this station.
    pub arrived: Option<usize>,
    /// Moored here (set on docking, taken on launch).
    pub moored_at: Option<usize>,
    /// Arrived at a faction starport: diplomacy::stations finishes docking.
    pub arrived_starport: bool,
    /// The berth called or parked in, and the station (its Raft) it's on.
    pub berth: Option<(Entity, super::berths::Berth)>,
}

impl Docking {
    pub fn busy(&self) -> bool {
        self.run.is_some()
    }

    /// The station is bringing the ship in, or has it held outside: no
    /// leaving by the drive. On the way out there is (`warp_cuts_loose`).
    pub fn bringing_in(&self) -> bool {
        self.run.as_ref().is_some_and(Run::docking_in)
    }
}

/// A point on a cubic.
pub fn bezier(p: &[Vec2; 4], t: f32) -> Vec2 {
    let u = 1.0 - t;
    p[0] * u * u * u + p[1] * 3.0 * u * u * t + p[2] * 3.0 * u * t * t + p[3] * t * t * t
}

/// A polyline's length from its start at each of its points.
fn path_lengths(p: &[Vec2]) -> Vec<f32> {
    let mut out = Vec::with_capacity(p.len());
    let mut sum = 0.0;
    for (i, at) in p.iter().enumerate() {
        if i > 0 {
            sum += at.distance(p[i - 1]);
        }
        out.push(sum);
    }
    out
}

/// The point `s` along a polyline with lengths `lut`, held to its ends.
fn point_at(p: &[Vec2], lut: &[f32], s: f32) -> Vec2 {
    if p.len() < 2 || lut.len() != p.len() {
        return p.last().copied().unwrap_or(Vec2::ZERO);
    }
    let s = s.clamp(0.0, *lut.last().unwrap());
    let i = lut.partition_point(|l| *l < s).clamp(1, p.len() - 1);
    let (a, b) = (lut[i - 1], lut[i]);
    let f = if b > a { ((s - a) / (b - a)).clamp(0.0, 1.0) } else { 0.0 };
    p[i - 1].lerp(p[i], f)
}

fn ease(t: f32) -> f32 {
    let t = t.clamp(0.0, 1.0);
    t * t * (3.0 - 2.0 * t)
}

fn wrap(a: f32) -> f32 {
    (a + std::f32::consts::PI).rem_euclid(std::f32::consts::TAU) - std::f32::consts::PI
}

/// `v` toward `want`, by no more than `rate * dt`.
fn toward(v: f32, want: f32, rate: f32, dt: f32) -> f32 {
    v + (want - v).clamp(-rate * dt, rate * dt)
}

/// Turn toward `target` the way a ship does: the turn rate builds up and
/// eases off again, never more than it could. Returns how far off it still is.
fn turn(angle: &mut f32, omega: &mut f32, target: f32, dt: f32, h: &Handling) -> f32 {
    let diff = wrap(target - *angle);
    if diff.abs() < 0.002 && omega.abs() < 0.02 {
        *angle = target;
        *omega = 0.0;
        return 0.0;
    }
    // The fastest turn rate it can still stop from in time.
    let want = diff.signum() * (2.0 * h.turn_accel * diff.abs()).sqrt().min(h.turn_max);
    *omega = toward(*omega, want, h.turn_accel, dt);
    let step = *omega * dt;
    if step.abs() > diff.abs() && step.signum() == diff.signum() {
        *angle = target;
        *omega = 0.0;
    } else {
        *angle = wrap(*angle + step);
    }
    wrap(target - *angle).abs()
}

/// Room the way in keeps past the station's furthest reach (platforms
/// included) and the ship's own.
const ROUND_CLEAR: f32 = 3_000.0;
/// Out past the gate, where the way in turns onto the lane.
const OUTSIDE: f32 = 7_000.0;
/// Room the way in keeps from a planet's surface, past the ship's own reach.
pub const PLANET_ROOM: f32 = 1_500.0;

/// The way to the gate at `gate` (out along the lane from the berth) for a
/// station at `station` reaching `extent` from its centre, flown by a ship
/// reaching `ship_radius`: round the station, never across it, and in along
/// the lane at the end. A dense polyline (a point every km or less).
///
/// It used to be one cubic that only knew "east of the berth or not": from
/// the west or close in at the side, the curve cut straight over the
/// station's arms. Now the station is a circle of its whole reach and the
/// way goes round it: off on a tangent, along the circle, and away on a
/// tangent to a point out past the gate, then in. Started inside the circle,
/// it first backs straight out.
pub fn transit_path(from: Vec2, gate: Vec2, lane: Vec2, station: Vec2, extent: f32, ship_radius: f32, avoid: &[(Vec2, f32)]) -> Vec<Vec2> {
    let r = extent + ship_radius + ROUND_CLEAR;
    // Out past the gate on the lane, and outside the circle.
    let mut outside = gate + lane * OUTSIDE;
    if outside.distance(station) < r + 1_000.0 {
        // Where the lane leaves the circle: |gate + lane t - station| = R.
        let d = gate - station;
        let (b, c) = (d.dot(lane), d.length_squared() - (r + 1_000.0).powi(2));
        let t = -b + (b * b - c).max(0.0).sqrt();
        outside = gate + lane * t.max(OUTSIDE);
    }
    let mut points = vec![from];
    // Inside the circle: straight out first, the way it is from the middle;
    // but not toward a planet (a starport's world is just beyond it): turned
    // aside, a step at a time, until going out doesn't bring it nearer one.
    let mut start = from;
    if from.distance(station) < r {
        let gap = |p: Vec2| avoid.iter().map(|(c, rb)| p.distance(*c) - rb).fold(f32::MAX, f32::min);
        let out = (from - station).normalize_or(Vec2::X);
        let room = gap(from).min(ship_radius + PLANET_ROOM);
        start = station + out * r;
        'turn: for step in 1..=8 {
            if gap(start) >= room {
                break;
            }
            for sign in [1.0, -1.0] {
                let tried = station + Vec2::from_angle(out.to_angle() + sign * step as f32 * 15f32.to_radians()) * r;
                if gap(tried) >= room {
                    start = tried;
                    break 'turn;
                }
            }
        }
        points.push(start);
    }
    let blocked = segment_distance(station, start, outside) < r - 1.0;
    if blocked {
        let (ds, dq) = (start - station, outside - station);
        let (phi_s, phi_q) = (ds.to_angle(), dq.to_angle());
        let alpha_s = (r / ds.length().max(r)).clamp(-1.0, 1.0).acos();
        let alpha_q = (r / dq.length().max(r)).clamp(-1.0, 1.0).acos();
        let tau = std::f32::consts::TAU;
        // Anticlockwise: off at phi_s + alpha_s, on to phi_q - alpha_q;
        // clockwise the other way. The shorter way round.
        let ccw = ((phi_q - alpha_q) - (phi_s + alpha_s)).rem_euclid(tau);
        let cw = ((phi_s - alpha_s) - (phi_q + alpha_q)).rem_euclid(tau);
        let arc = |a0: f32, span: f32| -> Vec<Vec2> {
            let steps = ((span.abs() / 6.0_f32.to_radians()).ceil() as usize).max(1);
            (0..=steps).map(|i| station + Vec2::from_angle(a0 + span * i as f32 / steps as f32) * r).collect()
        };
        // A planet beside the station (a starport sits just off its world):
        // the way round on the side away from it, even if it's the longer.
        let clearance = |pts: &[Vec2]| -> f32 {
            avoid.iter().flat_map(|(c, rb)| pts.iter().map(move |p| p.distance(*c) - rb)).fold(f32::MAX, f32::min)
        };
        let short = if ccw <= cw { arc(phi_s + alpha_s, ccw) } else { arc(phi_s - alpha_s, -cw) };
        let long = if ccw <= cw { arc(phi_s - alpha_s, -cw) } else { arc(phi_s + alpha_s, ccw) };
        let room = ship_radius + PLANET_ROOM;
        let pick = if clearance(&short) >= room || clearance(&long) <= clearance(&short) { short } else { long };
        points.extend(pick);
    }
    // Away to the point out past the gate and in along the lane: a cubic
    // that leaves the way it was going and comes in heading west.
    let leave = *points.last().unwrap();
    let going = if points.len() >= 2 { (leave - points[points.len() - 2]).normalize_or(outside - leave) } else { (outside - leave).normalize_or(-lane) };
    let reach = leave.distance(outside) * 0.5;
    let tail = [leave, leave + going * reach, outside, gate];
    for i in 1..=24 {
        points.push(bezier(&tail, i as f32 / 24.0));
    }
    densify(&points, 1_000.0)
}

/// The nearest a segment `a`-`b` comes to `c`.
fn segment_distance(c: Vec2, a: Vec2, b: Vec2) -> f32 {
    let ab = b - a;
    let t = if ab.length_squared() > 0.0 { ((c - a).dot(ab) / ab.length_squared()).clamp(0.0, 1.0) } else { 0.0 };
    (a + ab * t).distance(c)
}

/// A polyline with no step longer than `step`.
fn densify(points: &[Vec2], step: f32) -> Vec<Vec2> {
    let mut out: Vec<Vec2> = Vec::with_capacity(points.len() * 2);
    for (i, p) in points.iter().enumerate() {
        if i > 0 {
            let a = points[i - 1];
            let n = (a.distance(*p) / step).ceil() as usize;
            for k in 1..n {
                out.push(a.lerp(*p, k as f32 / n as f32));
            }
        }
        if out.last() != Some(p) {
            out.push(*p);
        }
    }
    out
}

/// Fly the ship in to `berth` at a faction starport. The starport rides its
/// planet, so the run is flown relative to `anchor` (the starport), from
/// where it is now (`station_pos`). `extent` is how far all of it, gun
/// platforms included, reaches. `note` is what traffic control says first.
/// False if docking is set to Instant.
#[allow(clippy::too_many_arguments)]
pub fn begin_docking_at(
    docking: &mut Docking,
    settings: &crate::ui::menu_buttons::GameSettings,
    anchor: Entity,
    name: String,
    station_pos: Vec2,
    berth: &super::berths::Berth,
    extent: f32,
    from: Vec2,
    from_angle: f32,
    ship_radius: f32,
    note: String,
    avoid: &[(Vec2, f32)],
) -> bool {
    if style(settings) == 2 || docking.busy() {
        return false;
    }
    let mut run = Run::new(usize::MAX, Leg::Brake, from, from_angle, station_pos, extent, berth, ship_radius, style(settings) == 1);
    run.anchor = Some(anchor);
    run.avoid = avoid.to_vec();
    run.origin = station_pos;
    run.name = name;
    run.note = Some((note, "hands off  -  F skips"));
    docking.run = Some(run);
    true
}

/// Whether the way in to `berth` at a starport is clear of the planet it
/// sits by: its lane, and the swing round to it from `from`. The starport
/// sits on its planet's night side, so for part of every orbit the planet is
/// across a lane, and the ship would be flown through it.
pub fn starport_lane_clear(from: Vec2, station_pos: Vec2, berth: &super::berths::Berth, extent: f32, ship_radius: f32, planets: &[(Vec2, f32)]) -> bool {
    let at = station_pos + berth.park;
    let gate = at + berth.lane * GATE;
    let mut points = transit_path(from, gate, berth.lane, station_pos, extent, ship_radius, planets);
    points.extend((0..=24).map(|i| at.lerp(gate + berth.lane * 7_000.0, i as f32 / 24.0)));
    // Never nearer a planet than room for the ship; or, started nearer than
    // that (the jump drops you in the lane, and a starport's world is just
    // off it), never nearer than it started.
    let gap = |p: &Vec2| planets.iter().map(|(c, r)| p.distance(*c) - r).fold(f32::MAX, f32::min);
    let room = (ship_radius + PLANET_ROOM).min(gap(&from) - 500.0);
    points.iter().all(|p| gap(p) > room)
}

/// Start docking at `berth` of the system station `station`. False if it's
/// Instant.
#[allow(clippy::too_many_arguments)]
pub fn begin_docking(
    docking: &mut Docking,
    settings: &crate::ui::menu_buttons::GameSettings,
    station: usize,
    station_pos: Vec2,
    berth: &super::berths::Berth,
    extent: f32,
    from: Vec2,
    from_angle: f32,
    ship_radius: f32,
    note: String,
) -> bool {
    if style(settings) == 2 || docking.busy() {
        return false;
    }
    let mut run = Run::new(station, Leg::Brake, from, from_angle, station_pos, extent, berth, ship_radius, style(settings) == 1);
    run.note = Some((note, "hands off  -  F skips"));
    docking.run = Some(run);
    true
}

/// The lane's lights and the player's walkway.
#[derive(Component)]
pub struct LaneLight {
    pub order: usize,
    /// Which side of the lane: +1 north, -1 south.
    pub side: f32,
}

#[derive(Component)]
pub struct PlayerWalkway;

/// The traffic note on screen.
#[derive(Component)]
pub struct TrafficNote;

/// Fly the ship along the sequence, after physics so nothing undoes it.
#[allow(clippy::too_many_arguments)]
pub fn run_docking(
    tutorial: Option<Res<crate::tutorial::Tutorial>>,
    mut commands: Commands,
    time: Res<Time>,
    keyboard: Res<ButtonInput<KeyCode>>,
    mut docking: ResMut<Docking>,
    stations: Res<SystemStations>,
    art: Option<Res<super::raft_art::RaftArt>>,
    mut ship: Query<(&mut Transform, &mut Velocity, &mut ShipPhysics), With<Ship>>,
    mut lane: Query<(Entity, &LaneLight, &mut Sprite, &mut Transform), (Without<PlayerWalkway>, Without<Ship>)>,
    mut walkway: Query<(Entity, &mut Sprite, &mut Transform), (With<PlayerWalkway>, Without<Ship>, Without<LaneLight>)>,
    notes: Query<Entity, With<TrafficNote>>,
    anchors: Query<&Transform, (With<crate::diplomacy::stations::StationAnchor>, Without<Ship>, Without<LaneLight>, Without<PlayerWalkway>)>,
    spooling: Query<(), (With<Ship>, Or<(With<crate::celestial::components::WarpCharging>, With<crate::ui::MapWarpCharging>)>)>,
) {
    let Some(run) = docking.run.as_mut() else { return };
    let Ok((mut tf, mut vel, mut physics)) = ship.single_mut() else { return };
    // A starport: where it is now, against where it was when the run began.
    let anchored = run.anchor.map(|a| anchors.get(a).ok().map(|t| t.translation.truncate()));
    let shift = match anchored {
        Some(Some(now)) => now - run.origin,
        _ => Vec2::ZERO,
    };
    let site_name = match anchored {
        Some(Some(_)) => Some(run.name.clone()),
        Some(None) => None,
        None => stations.sites.iter().find(|s| s.index == run.station).map(|s| s.name.clone()),
    };
    let Some(site_name) = site_name else {
        // The station's gone (a jump mid-sequence): drop the sequence and
        // everything it put up, so nothing is left hanging on screen.
        docking.run = None;
        docking.berth = None;
        for (e, ..) in &lane {
            commands.entity(e).despawn();
        }
        for (e, ..) in &walkway {
            commands.entity(e).despawn();
        }
        for e in &notes {
            commands.entity(e).despawn();
        }
        return;
    };
    // The ship's own motion, picked up where it was.
    if !run.started {
        run.started = true;
        run.pos = tf.translation.truncate() - shift;
        run.angle = physics.rotation;
        run.vel = if run.docking_in() { vel.0 } else { Vec2::ZERO };
    }
    // F skips the rest, and so does the drive spooling up on the way out:
    // the station lets go of a ship that is about to jump.
    let skip = (keyboard.just_pressed(KeyCode::KeyF) && run.clock > 0.1) || (!run.docking_in() && !spooling.is_empty());
    let step = if skip {
        if run.docking_in() { Step::Docked } else { Step::Clear }
    } else {
        run.advance(time.delta_secs().min(0.1))
    };

    // The lane lights, for the way in.
    if lane.is_empty() && matches!(run.leg, Leg::Brake | Leg::Transit | Leg::Hold | Leg::Final) && step == Step::Going {
        if let Some(art) = &art {
            for i in 0..8 {
                for side in [-1.0f32, 1.0] {
                    let at = lane_light(run, i, side) + shift;
                    commands.spawn((
                        Sprite { image: art.glow.clone(), color: Color::srgba(1.0, 0.85, 0.45, 0.0), custom_size: Some(Vec2::splat(700.0)), ..default() },
                        Transform::from_xyz(at.x, at.y, 0.2),
                        LaneLight { order: i, side },
                    ));
                }
            }
        }
    }
    if walkway.is_empty() {
        if let Some(art) = &art {
            commands.spawn((
                Sprite { image: art.tube.clone(), custom_size: Some(Vec2::new(1.0, 260.0)), color: Color::NONE, ..default() },
                Transform::from_xyz(run.tip.x + shift.x, run.tip.y + shift.y, 0.25).with_rotation(Quat::from_rotation_z(run.lane.to_angle())),
                PlayerWalkway,
            ));
        }
    }
    if let Some((line, keys)) = run.note.take() {
        for e in &notes {
            commands.entity(e).despawn();
        }
        spawn_note(&mut commands, &site_name, &line, keys);
    }

    tf.translation.x = run.pos.x + shift.x;
    tf.translation.y = run.pos.y + shift.y;
    tf.rotation = Quat::from_rotation_z(run.angle);
    physics.rotation = run.angle;
    physics.angular_velocity = 0.0;
    // The main engines' glow while it burns.
    physics.throttle = run.throttle;
    vel.0 = Vec2::ZERO;

    // The lane lights chase in toward the berth while it comes in.
    let lit = matches!(run.leg, Leg::Brake | Leg::Transit | Leg::Hold | Leg::Final);
    for (_, light, mut sprite, mut ltf) in &mut lane {
        let on = if lit { (((run.clock * 6.0 - light.order as f32) * 0.7).sin() * 0.5 + 0.5).powi(2) } else { 0.0 };
        sprite.color = Color::srgba(1.0, 0.85, 0.45, 0.25 + on * 0.75);
        // Carried along with a station that moves.
        let at = lane_light(run, light.order, light.side) + shift;
        ltf.translation.x = at.x;
        ltf.translation.y = at.y;
    }
    // The walkway reaches from the berth tip to the ship's near side.
    let berth = run.berth;
    let (lane_dir, tip) = (run.lane, run.tip);
    let reach = ((berth - tip).dot(lane_dir) - run.ship_edge).max(1.0);
    for (_, mut sprite, mut wtf) in &mut walkway {
        let l = (reach * run.walk).max(1.0);
        sprite.custom_size = Some(Vec2::new(l, 260.0));
        sprite.color = if run.walk > 0.0 { Color::WHITE } else { Color::NONE };
        let at = tip + lane_dir * (l * 0.5) + shift;
        wtf.translation.x = at.x;
        wtf.translation.y = at.y;
    }

    if step == Step::Going {
        return;
    }
    let station = run.station;
    let speed = run.speed;
    if step == Step::Docked {
        // Put it on the berth exactly, walkway out.
        tf.translation.x = berth.x + shift.x;
        tf.translation.y = berth.y + shift.y;
        tf.rotation = Quat::IDENTITY;
        physics.rotation = 0.0;
        physics.throttle = 0.0;
        for (_, mut sprite, mut wtf) in &mut walkway {
            sprite.custom_size = Some(Vec2::new(reach, 260.0));
            sprite.color = Color::WHITE;
            let at = tip + lane_dir * (reach * 0.5) + shift;
            wtf.translation.x = at.x;
            wtf.translation.y = at.y;
        }
        if run.anchor.is_some() {
            docking.arrived_starport = true;
        } else {
            docking.arrived = Some(station);
        }
    } else {
        // Clear: the walkway's gone, and the ship is handed back moving.
        for (e, ..) in &walkway {
            commands.entity(e).despawn();
        }
        // Let a first-time pilot read the instruments without coasting away.
        vel.0 = lane_dir * if skip || tutorial.is_some_and(|t| t.active) { 0.0 } else { speed };
        physics.throttle = 0.0;
        // Clear of the berth: anyone may have it now.
        docking.berth = None;
    }
    for (e, ..) in &lane {
        commands.entity(e).despawn();
    }
    for e in &notes {
        commands.entity(e).despawn();
    }
    docking.run = None;
}

/// The ship has jumped to another system: whatever station was handling it is
/// behind it. The sequence used to carry on -- every system numbers its
/// stations the same, so it found "its" station in the new one -- and put the
/// ship back at the old berth's coordinates, 1,700 km from anything, with the
/// jump's fuel gone.
pub fn left_behind(
    mut commands: Commands,
    mut jumped: MessageReader<crate::celestial::events::WarpJumpCompleted>,
    mut docking: ResMut<Docking>,
    put_up: Query<Entity, Or<(With<LaneLight>, With<PlayerWalkway>, With<TrafficNote>)>>,
) {
    if jumped.read().count() == 0 {
        return;
    }
    *docking = Docking::default();
    for e in &put_up {
        commands.entity(e).despawn();
    }
}

/// A lane light: `order` 0 at the gate, in toward the berth; `side` +1 or -1.
fn lane_light(run: &Run, order: usize, side: f32) -> Vec2 {
    run.berth + run.lane * (GATE * (1.0 - order as f32 / 8.0)) + run.lane.perp() * (side * run.lane_half)
}

fn spawn_note(commands: &mut Commands, station: &str, line: &str, keys: &str) {
    use crate::ui::theme::{Sheet, ThemeFonts};
    commands
        .spawn((
            Node {
                position_type: PositionType::Absolute,
                // Low, over nothing: near the top it lay across whatever card
                // was up to be read.
                bottom: Val::Px(110.0),
                left: Val::Percent(50.0),
                margin: UiRect::left(Val::Px(-150.0)),
                width: Val::Px(300.0),
                flex_direction: FlexDirection::Column,
                row_gap: Val::Px(3.0),
                padding: UiRect::axes(Val::Px(12.0), Val::Px(8.0)),
                border: UiRect::all(Val::Px(1.0)),
                ..default()
            },
            BackgroundColor(Sheet::BG),
            BorderColor::all(Sheet::EDGE),
            GlobalZIndex(60),
            TrafficNote,
        ))
        .with_children(|n| {
            n.spawn((Text::new(format!("{} TRAFFIC", station.to_uppercase())), TextFont { font_size: FontSize::Px(ThemeFonts::CAPTION), ..default() }, TextColor(Sheet::TITLE)));
            n.spawn((Text::new(line), TextFont { font_size: FontSize::Px(12.0), ..default() }, TextColor(Color::srgb(0.86, 0.88, 0.92))));
            if !keys.is_empty() {
                n.spawn((Text::new(keys), TextFont { font_size: FontSize::Px(ThemeFonts::TINY), ..default() }, TextColor(Sheet::LABEL)));
            }
        });
}

/// Moored: remember where, so launching knows to cast off. Every frame
/// docked until it knows: a new game opens docked a frame or two before the
/// station list is filled.
pub fn note_moored(
    mut docking: ResMut<Docking>,
    stations: Res<SystemStations>,
    ship: Query<(&Transform, Option<&crate::ship::collision::Collider>), With<Ship>>,
    rafts: Query<(Entity, &super::raft_life::RaftLive, &GlobalTransform)>,
) {
    if docking.moored_at.is_some() {
        return;
    }
    let Ok((tf, collider)) = ship.single() else { return };
    let at = tf.translation.truncate();
    // Loaded in a berth on the far side of a station, out past its docking
    // range: still that station's.
    let Some(site) = stations.nearest_in_range(at).or_else(|| stations.closest(at).filter(|s| s.berths_reach(at))) else { return };
    docking.moored_at = Some(site.index);
    // Opened docked (a load, a new game): which berth it's in, so it's held.
    if docking.berth.is_none() {
        let ship_radius = collider.map(|c| c.bound_center.length() + c.bound_radius).unwrap_or(1_200.0);
        let footprint = collider.map_or(super::berths::Footprint::round(ship_radius), |c| super::berths::Footprint::of(&c.circles));
        let east = super::berths::east_lane(site.radius(), ship_radius);
        docking.berth = raft_at(rafts.iter(), site.pos).and_then(|(e, live)| Some((e, super::berths::berth_at(live, &footprint, east, at - site.pos)?)));        if let Some((_, b)) = &docking.berth {
            info!("DOCK moored at {}: {}", site.name, b.called());
        }
    }
}

/// The station list knows where the ship is moored (SystemStations::moored).
pub fn note_mooring(docking: Res<Docking>, mut stations: ResMut<SystemStations>) {
    if stations.moored != docking.moored_at {
        stations.moored = docking.moored_at;
    }
}

/// The Raft of the system station at `pos`: the one standing there.
pub(crate) fn raft_at<'a>(rafts: impl Iterator<Item = (Entity, &'a super::raft_life::RaftLive, &'a GlobalTransform)>, pos: Vec2) -> Option<(Entity, &'a super::raft_life::RaftLive)> {
    rafts.filter(|(_, _, tf)| tf.translation().truncate().distance(pos) < 2_000.0).map(|(e, l, _)| (e, l)).next()
}

/// Launching: cast off and be drawn out, unless docking is Instant. Out
/// along the lane of the berth it's in: the one it was called to, or after a
/// load, the one it's sitting in.
pub fn begin_cast_off(
    mut commands: Commands,
    mut docking: ResMut<Docking>,
    settings: Res<crate::ui::menu_buttons::GameSettings>,
    stations: Res<SystemStations>,
    ship: Query<(&Transform, Option<&crate::ship::collision::Collider>), With<Ship>>,
    walkways: Query<Entity, With<PlayerWalkway>>,
    rafts: Query<(Entity, &super::raft_life::RaftLive, &GlobalTransform)>,
) {
    let held = docking.berth.take();
    let Some(station) = docking.moored_at.take() else { return };
    if style(&settings) == 2 || docking.busy() {
        for e in &walkways {
            commands.entity(e).despawn();
        }
        return;
    }
    let Ok((tf, collider)) = ship.single() else { return };
    let Some(site) = stations.sites.iter().find(|s| s.index == station) else { return };
    let ship_radius = collider.map(|c| c.bound_center.length() + c.bound_radius).unwrap_or(1_200.0);
    let footprint = collider.map_or(super::berths::Footprint::round(ship_radius), |c| super::berths::Footprint::of(&c.circles));
    let at = tf.translation.truncate();
    let east = super::berths::east_lane(site.radius(), ship_radius);
    let found = held.or_else(|| {
        let (e, live) = raft_at(rafts.iter(), site.pos)?;
        super::berths::berth_at(live, &footprint, east.clone(), at - site.pos).map(|b| (e, b))
    });
    // Where it actually is: the berth's lane, from here.
    let mut berth = found.as_ref().map_or(east, |(_, b)| b.clone());
    berth.park = at - site.pos;
    let mut run = Run::new(station, Leg::CastOff, at, 0.0, site.pos, super::home_base::station_extent(site.index), &berth, ship_radius, style(&settings) == 1);
    run.walk = 1.0;
    run.note = Some(("hatch shut  -  walkway in".into(), "F skips"));
    info!("DOCK casting off from {}: out to the {}", site.name, berth.side());
    docking.run = Some(run);
    docking.berth = found;
}

/// The berth the player has called or sits in is theirs: no trader is
/// given it. Every other station's is free.
pub fn hold_player_berth(docking: Res<Docking>, mut rafts: Query<(Entity, &mut super::raft_life::RaftLive)>) {
    let held = docking.berth.as_ref().and_then(|(e, b)| Some((*e, b.slot?)));
    for (e, mut live) in &mut rafts {
        let want = held.filter(|(r, _)| *r == e).map(|(_, s)| s);
        if live.player != want {
            live.player = want;
        }
    }
}

pub struct DockingPlugin;

impl Plugin for DockingPlugin {
    fn build(&self, app: &mut App) {
        app.init_resource::<Docking>()
            .add_systems(PreUpdate, note_mooring)
            .add_systems(Update, note_moored.run_if(in_state(GameState::StationDocked)))
            .add_systems(OnEnter(GameState::Exploring), begin_cast_off)
            .add_systems(Update, hold_player_berth)
            .add_systems(
                PostUpdate,
                (left_behind, run_docking)
                    .chain()
                    .before(bevy::transform::TransformSystems::Propagate)
                    // A starport has been moved with its planet first.
                    .after(crate::diplomacy::stations::hold_anchored)
                    .run_if(in_state(GameState::Exploring)),
            );
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn casting_off() -> Docking {
        let mut docking = Docking::default();
        let east = crate::world::berths::east_lane(14_000.0, 1_200.0);
        let settings = crate::ui::menu_buttons::GameSettings::default();
        assert!(begin_docking(&mut docking, &settings, 0, Vec2::ZERO, &east, 22_000.0, Vec2::new(30_000.0, 0.0), 0.0, 1_200.0, String::new()));
        docking.run.as_mut().unwrap().leg = Leg::CastOff;
        docking
    }

    /// The ship jumps with the station still pushing it out: it stays where
    /// the jump put it. The next system has a station of the same number, and
    /// the run went on from the old one's berth: the ship was put back at
    /// that spot, 1,700 km from anything, with no fuel left.
    #[test]
    fn a_jump_leaves_the_station_behind() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(casting_off())
            .insert_resource(SystemStations {
                sites: vec![super::super::home_base::StationSite { index: 0, system_id: 0, pos: Vec2::ZERO, name: "Haven".into(), kind: crate::world::station_types::StationType::TradeHub }],
                ..default()
            })
            .add_message::<crate::celestial::events::WarpJumpCompleted>()
            .add_systems(Update, (left_behind, run_docking).chain());
        let landed = Vec3::new(900_000.0, 50_000.0, 0.0);
        let ship = app.world_mut().spawn((Ship, Transform::from_translation(landed), Velocity(Vec2::ZERO), ShipPhysics::default())).id();
        app.world_mut().write_message(crate::celestial::events::WarpJumpCompleted { system_id: Some(4) });
        for _ in 0..5 {
            app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(16));
            app.update();
        }
        assert!(!app.world().resource::<Docking>().busy());
        assert_eq!(app.world().get::<Transform>(ship).unwrap().translation, landed, "dragged back to the old berth");
    }

    /// On the way out, the drive spooling up is the station letting go.
    #[test]
    fn charging_a_jump_ends_the_cast_off() {
        let mut app = App::new();
        app.init_resource::<Time>()
            .init_resource::<ButtonInput<KeyCode>>()
            .insert_resource(casting_off())
            .insert_resource(SystemStations {
                sites: vec![super::super::home_base::StationSite { index: 0, system_id: 0, pos: Vec2::ZERO, name: "Haven".into(), kind: crate::world::station_types::StationType::TradeHub }],
                ..default()
            })
            .add_systems(Update, run_docking);
        let ship = app.world_mut().spawn((Ship, Transform::from_xyz(16_000.0, 0.0, 0.0), Velocity(Vec2::ZERO), ShipPhysics::default())).id();
        app.world_mut().resource_mut::<Time>().advance_by(std::time::Duration::from_millis(16));
        app.update();
        assert!(app.world().resource::<Docking>().busy(), "let go for nothing");
        app.world_mut().entity_mut(ship).insert(crate::ui::MapWarpCharging { charge_timer: Timer::from_seconds(3.0, TimerMode::Once), target_pos: Vec2::ZERO, fuel_cost: 0.0 });
        app.update();
        assert!(!app.world().resource::<Docking>().busy());
    }

    /// A run at a station that moves is flown in the station's own frame:
    /// stepped the same as one at a station that stands still, and carried
    /// along by how far the station has gone. The berth stays the berth.
    #[test]
    fn a_run_at_a_moving_starport_ends_on_its_berth() {
        let tip = 14_000.0;
        let station = Vec2::new(200_000.0, -40_000.0);
        let mut docking = Docking::default();
        let settings = crate::ui::menu_buttons::GameSettings::default();
        let from = station + Vec2::new(30_000.0, 8_000.0);
        let east = crate::world::berths::east_lane(tip, 1_200.0);
        assert!(begin_docking_at(&mut docking, &settings, Entity::PLACEHOLDER, "Port".into(), station, &east, 22_000.0, from, 0.0, 1_200.0, String::new(), &[]));
        let mut run = docking.run.clone().unwrap();
        assert_eq!(run.origin, station);
        run.started = true;
        // The station goes 150 u/s north-east the whole while.
        let v = Vec2::new(106.0, 106.0);
        let dt = 1.0 / 60.0;
        let mut t = 0.0;
        let mut step = Step::Going;
        let mut last = run.pos;
        while step == Step::Going && t < 600.0 {
            step = run.advance(dt);
            t += dt;
            let shift = v * t;
            let on_screen = run.pos + shift;
            // Never through the station's middle.
            assert!(on_screen.distance(station + shift) > tip * 0.5, "flown through the starport at {t:.1} s");
            assert!(run.pos.distance(last) < 200.0, "jumped {} in one frame", run.pos.distance(last));
            last = run.pos;
        }
        assert_eq!(step, Step::Docked, "never docked in {t:.0} s");
        assert_eq!(run.berth, super::super::home_base::berth_position(station, tip, 1_200.0));
        // Where it ends up on screen is the berth, carried along.
        assert!((run.pos - run.berth).length() < 1.0);
    }

    /// The lane is shut when the planet the starport sits by lies across it.
    #[test]
    fn a_planet_across_the_lane_shuts_it() {
        let station = Vec2::ZERO;
        let (tip, extent) = (14_000.0, 22_000.0);
        let from = Vec2::new(60_000.0, 5_000.0);
        // The planet behind the station: the lane east is clear.
        assert!(starport_lane_clear(from, station, &crate::world::berths::east_lane(tip, 1_200.0), extent, 1_200.0, &[(Vec2::new(-60_000.0, 0.0), 30_000.0)]));
        // The planet east of it: the lane runs into it.
        assert!(!starport_lane_clear(from, station, &crate::world::berths::east_lane(tip, 1_200.0), extent, 1_200.0, &[(Vec2::new(55_000.0, 0.0), 25_000.0)]));
    }

    const DT: f32 = 1.0 / 60.0;

    fn test_berth(park: Vec2, lane: Vec2, tip: Vec2) -> crate::world::berths::Berth {
        crate::world::berths::Berth { slot: None, park, lane, tip, ship_edge: 1_000.0, lane_half: 2_200.0, size: crate::world::berths::BerthSize::Large }
    }

    fn docking_run(from: Vec2, angle: f32, vel: Vec2, short: bool) -> Run {
        let station = Vec2::ZERO;
        let berth = Vec2::new(20_000.0, 0.0);
        let mut run = Run::new(0, Leg::Brake, from, angle, station, 15_000.0, &test_berth(berth, Vec2::X, Vec2::new(14_000.0, 0.0)), 1_250.0, short);
        run.started = true;
        run.vel = vel;
        run
    }

    /// Fly a whole run, checking every frame that the ship only moves and
    /// turns as fast as a ship could. Returns the seconds it took.
    fn fly(run: &mut Run, done: Step) -> f32 {
        let h = Handling::of(run.short);
        let top = h.cruise.max(h.depart).max(h.brake) * 1.05 + run.vel.length();
        let mut last = run.pos;
        let mut last_angle = run.angle;
        for frame in 0..60 * 120 {
            let step = run.advance(DT);
            let moved = run.pos.distance(last);
            assert!(moved <= top * DT + 1.0, "jumped {moved} in a frame on {:?} at {}", run.leg, run.pos);
            let turned = wrap(run.angle - last_angle).abs();
            assert!(turned <= h.turn_max * DT * 1.01 + 1e-4, "spun {turned} rad in a frame on {:?}", run.leg);
            assert!(run.pos.distance(run.station_pos) > run.extent * 0.5, "flew over the station at {}", run.pos);
            last = run.pos;
            last_angle = run.angle;
            if step != Step::Going {
                assert_eq!(step, done);
                return frame as f32 * DT;
            }
        }
        panic!("never finished: stuck on {:?} at {}", run.leg, run.pos);
    }

    #[test]
    fn a_full_docking_is_flown_in_not_teleported() {
        let mut run = docking_run(Vec2::new(45_000.0, 14_000.0), std::f32::consts::FRAC_PI_2, Vec2::new(-1_800.0, 400.0), false);
        let secs = fly(&mut run, Step::Docked);
        assert_eq!(run.pos, run.berth);
        assert_eq!(run.angle, 0.0, "it backs in, facing out along the lane");
        assert!((20.0..60.0).contains(&secs), "a full docking took {secs}s");
    }

    #[test]
    fn short_docking_is_quicker_but_still_flown() {
        let mut full = docking_run(Vec2::new(45_000.0, 14_000.0), 1.0, Vec2::ZERO, false);
        let mut short = docking_run(Vec2::new(45_000.0, 14_000.0), 1.0, Vec2::ZERO, true);
        let (f, s) = (fly(&mut full, Step::Docked), fly(&mut short, Step::Docked));
        assert!(s < f * 0.7, "short {s}s vs full {f}s");
        assert!(s > 6.0, "short is still a flight, not a cut: {s}s");
    }

    #[test]
    fn it_creeps_onto_the_berth() {
        let mut run = docking_run(Vec2::new(40_000.0, -6_000.0), 3.0, Vec2::ZERO, false);
        let h = Handling::FULL;
        for _ in 0..60 * 120 {
            run.advance(DT);
            if run.leg == Leg::Contact {
                assert!(run.speed <= h.creep + 1.0, "touched at {}", run.speed);
                return;
            }
        }
        panic!("never touched");
    }

    #[test]
    fn from_the_far_side_it_goes_round_not_through() {
        let mut run = docking_run(Vec2::new(-45_000.0, 8_000.0), 0.0, Vec2::ZERO, false);
        fly(&mut run, Step::Docked);
        let mut run = docking_run(Vec2::new(-40_000.0, -12_000.0), 2.0, Vec2::new(0.0, 900.0), false);
        fly(&mut run, Step::Docked);
    }

    #[test]
    fn the_way_to_the_gate_arrives_along_the_lane() {
        let gate = Vec2::new(29_000.0, 0.0);
        let p = transit_path(Vec2::new(60_000.0, 9_000.0), gate, Vec2::X, Vec2::ZERO, 15_000.0, 1_000.0, &[]);
        assert_eq!(*p.last().unwrap(), gate);
        // Heading in toward the station at the end.
        let n = p.len();
        assert!((p[n - 1] - p[n - 2]).x < 0.0);
    }

    /// Wherever the ship starts -- far off on any side, close in beside the
    /// arms, even inside the station's reach -- the way to the gate never
    /// crosses the station: it goes round. (From the west it used to cut
    /// straight over the arms.)
    #[test]
    fn the_way_in_goes_round_the_station_never_across_it() {
        let (station, extent, ship) = (Vec2::new(3_000.0, -2_000.0), 15_000.0, 1_000.0);
        let gate = station + Vec2::new(29_000.0, 0.0);
        for ring in [extent * 0.6, extent + 2_000.0, 30_000.0, 90_000.0] {
            for i in 0..48 {
                let from = station + Vec2::from_angle(std::f32::consts::TAU * i as f32 / 48.0) * ring;
                let p = transit_path(from, gate, Vec2::X, station, extent, ship, &[]);
                assert_eq!(*p.last().unwrap(), gate);
                for w in p.windows(2) {
                    assert!(w[0].distance(w[1]) <= 1_000.5, "a step of {:.0}", w[0].distance(w[1]));
                }
                // Started inside, the first steps are on the way out.
                let inside = from.distance(station) < extent + ship;
                let mut out_yet = !inside;
                for (k, at) in p.iter().enumerate() {
                    let d = at.distance(station);
                    if !out_yet {
                        assert!(k == 0 || d >= p[k - 1].distance(station) - 1.0, "from {from}: turned back in before it was out");
                        out_yet = d >= extent + ship;
                        continue;
                    }
                    assert!(d >= extent + ship, "from {from} (ring {ring}): {:.0} u into the station at {at}", extent + ship - d);
                }
            }
        }
    }

    /// The way round is the short way: from the north-west it goes over
    /// the top, from the south-west under the bottom.
    #[test]
    fn the_way_round_is_the_short_way() {
        let gate = Vec2::new(29_000.0, 0.0);
        let north = transit_path(Vec2::new(-30_000.0, 8_000.0), gate, Vec2::X, Vec2::ZERO, 15_000.0, 1_000.0, &[]);
        assert!(north.iter().all(|p| p.y > -1_000.0 || p.x > 15_000.0), "north-west went under");
        let south = transit_path(Vec2::new(-30_000.0, -8_000.0), gate, Vec2::X, Vec2::ZERO, 15_000.0, 1_000.0, &[]);
        assert!(south.iter().all(|p| p.y < 1_000.0 || p.x > 15_000.0), "south-west went over");
    }

    #[test]
    fn casting_off_hands_the_ship_back_moving() {
        let berth = Vec2::new(20_000.0, 0.0);
        let mut run = Run::new(0, Leg::CastOff, berth, 0.0, Vec2::ZERO, 15_000.0, &test_berth(berth, Vec2::X, Vec2::new(14_000.0, 0.0)), 1_250.0, false);
        run.started = true;
        run.walk = 1.0;
        let secs = fly(&mut run, Step::Clear);
        assert!(run.speed > 1_000.0, "dropped dead at {}", run.speed);
        assert!((6.0..30.0).contains(&secs), "casting off took {secs}s");
    }

    /// A berth on the north side: in round the station, down its lane to
    /// the berth nose east, and out again the same way, turned onto the lane
    /// before the main engines light.
    #[test]
    fn a_side_berth_is_flown_in_and_out_along_its_own_lane() {
        for (park, lane) in [(Vec2::new(6_000.0, 16_000.0), Vec2::Y), (Vec2::new(-17_000.0, 3_000.0), Vec2::NEG_X), (Vec2::new(-4_000.0, -16_500.0), Vec2::NEG_Y)] {
            let tip = park - lane * 2_000.0;
            for from in [Vec2::new(60_000.0, 0.0), Vec2::new(-50_000.0, -30_000.0), Vec2::new(0.0, 70_000.0)] {
                let mut run = Run::new(0, Leg::Brake, from, 1.0, Vec2::ZERO, 15_000.0, &test_berth(park, lane, tip), 1_250.0, false);
                run.started = true;
                // On the lane for the whole final approach.
                let mut on_lane = true;
                let h = Handling::of(false);
                for _ in 0..60 * 120 {
                    let step = run.advance(DT);
                    if matches!(run.leg, Leg::Final | Leg::Contact) {
                        on_lane &= (run.pos - park).perp_dot(lane).abs() < 1.0;
                        assert!(run.angle.abs() < 1e-3, "not nose east coming in");
                    }
                    if step != Step::Going {
                        break;
                    }
                }
                let _ = h;
                assert_eq!(run.leg, Leg::Berth, "from {from} to {park}: never docked");
                assert!(on_lane, "came in off the lane to {park}");
                assert!(run.pos.distance(park) < 1.0);
            }
            let mut run = Run::new(0, Leg::CastOff, park, 0.0, Vec2::ZERO, 15_000.0, &test_berth(park, lane, tip), 1_250.0, false);
            run.started = true;
            run.walk = 1.0;
            fly(&mut run, Step::Clear);
            assert!(wrap(run.angle - lane.to_angle()).abs() < 0.06, "left {lane} facing {}", run.angle);
            assert!((run.pos - park).dot(lane) >= GATE, "didn't leave along {lane}");
            assert!((run.pos - park).perp_dot(lane).abs() < 1.0, "strayed off the lane");
        }
    }

    /// A starport just off its planet (6 km of clear water, as built): the
    /// way in from anywhere round it goes round the far side, never through
    /// the planet, and the lane is judged clear, so it's flown in, not
    /// docked at once.
    #[test]
    fn a_starport_by_its_planet_is_flown_round_the_far_side() {
        let (extent, ring, ship) = (18_000.0, 26_000.0, 3_000.0);
        let planet = (Vec2::new(-(extent + 6_000.0 + 40_000.0), 0.0), 40_000.0);
        let east = crate::world::berths::east_lane(14_000.0, ship);
        let mut flown = 0;
        for i in 0..36 {
            let dir = Vec2::from_angle(std::f32::consts::TAU * i as f32 / 36.0);
            let from = dir * (extent + 3_000.0);
            // Not from inside the planet's own shadow: nobody docks from there.
            if from.distance(planet.0) < planet.1 + ship + 4_000.0 {
                continue;
            }
            let gate = east.park + east.lane * GATE;
            let p = transit_path(from, gate, east.lane, Vec2::ZERO, ring, ship, &[planet]);
            let worst = p.iter().map(|q| q.distance(planet.0) - planet.1).fold(f32::MAX, f32::min);
            assert!(worst > ship, "from {from}: {worst:.0} u off the planet's surface");
            if starport_lane_clear(from, Vec2::ZERO, &east, ring, ship, &[planet]) {
                flown += 1;
            }
        }
        assert!(flown >= 20, "only {flown} of the ways in were clear: still docking at once");

        // The planet across the east arm's lane, the ship between the two
        // (as the jump drops it): an outer berth's way in is clear.
        let planet = (Vec2::new(extent + 6_000.0 + 25_000.0, 2_000.0), 25_000.0);
        let from = Vec2::new(extent + 2_000.0, 5_000.0);
        assert!(!starport_lane_clear(from, Vec2::ZERO, &east, ring, ship, &[planet]), "the east lane runs into the planet");
        let outer = crate::world::berths::outer_berths(ring, ship);
        let ok: Vec<_> = outer.iter().filter(|b| starport_lane_clear(from, Vec2::ZERO, b, ring, ship, &[planet])).map(|b| b.side()).collect();
        assert!(!ok.is_empty(), "no way in to any outer berth");
    }

    #[test]
    fn lengths_find_their_place_on_the_way() {
        let p = vec![Vec2::ZERO, Vec2::new(1_000.0, 0.0), Vec2::new(3_000.0, 0.0)];
        let lut = path_lengths(&p);
        assert!((lut.last().unwrap() - 3_000.0).abs() < 1.0);
        assert!((point_at(&p, &lut, 1_500.0).x - 1_500.0).abs() < 1.0);
        assert_eq!(point_at(&p, &lut, -50.0), Vec2::ZERO);
        assert_eq!(point_at(&p, &lut, 9_000.0), Vec2::new(3_000.0, 0.0));
    }
}
