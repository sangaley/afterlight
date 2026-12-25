#!/usr/bin/env python3
"""The starting ship, drawn by hand as a deck plan, bow to the right.

    tools/starter/draw.py            writes designs/starter.json
    tools/starter/draw.py --check    only looks the plan over

One character is one block. It is a small salvage tug meant to be read at a
glance by someone who has never seen the inside of one: engines at the back,
reactors in front of them, bunks and air in the middle, bridge and hold
forward, one gun at each corner. Every gun's ring is set into the hull, with
hull all round it and a corridor along one side of it, so its crew can walk to
it and mend it.
"""
import collections
import json
import os
import sys

DESIGNS = os.path.join(os.path.dirname(os.path.abspath(__file__)), "..", "..", "designs")
LEFT, TOP = -16, 10  # the block at the plan's top left corner

PLAN = """\
            ######
          ::::::::::
        ::::mht_SS::::
  :TT:::_____@__..thm_::
EE.........=......_@__SS::
EE_vv__..QQ_oo__.......___::#
:::_RRR..QQ_____..HMM_ZZ___:::#
   :RRR..K____OO..__________:::#
   :bb_..K____OO..__________::l:#
   :bb.....=.......=..........V::#
   :bb.....=.......=..........V::#
   :bb_..++___OO..CC_CC_____::l:#
   :FF_..r____OO..CC_CC_____:::#
:::_FF_..r______..__MM_____:::#
EE_cc__.._______.......___::#
EE.........=......_@__SS::
  :TT:::_____@__..thm_::
        ::::mht_..::::
          ::::::AA::
           ####
""".splitlines()

PARTS = {
    "E": ("StandardEngine", "West"),
    "T": ("ManeuverThruster", None),  # faces out, see below
    "R": ("StandardReactor", "West"),
    "b": ("BatteryBank", "North"),
    "v": ("HeatVent", "East"),
    "c": ("CoolingPump", "West"),
    "F": ("FuelTank", "North"),
    "Q": ("BasicQuarters", "North"),
    "K": ("MessHall", "North"),
    "+": ("MedBay", "North"),
    "O": ("OxygenScrubber", "North"),
    "o": ("OxygenTank", "North"),
    "r": ("RepairBay", "North"),
    "H": ("HelmStation", "East"),
    "M": ("MemoryCore", "North"),
    "Z": ("RadarArray", "South"),
    "C": ("SmallCargo", "North"),
    "S": ("ShieldEmitter", "North"),
    "A": ("AirlockChamber", "East"),
    "V": ("SalvageArm", "North"),
    "l": ("Floodlight", "East"),
    "@": ("TurretRingSmall", "West"),
    "t": ("TraverseMotor", "West"),
    "h": ("AmmoHoist", "West"),
    "m": ("Magazine", "West"),
    "=": ("EmergencyBulkhead", "North"),
}
# Someone stands at these, so the crew must be able to walk there.
POSTS = "ERrHZV+@"

# The one gun it carries, four of it: the plainest the kits have.
GUN = [
    ("FiringPiece", (0, 0)),
    ("Loader", (-1, 0)),
    ("ClipRack", (-1, 1)),
    ("BreechCooler", (-1, -1)),
    ("GunBarrel", (1, 0)),
    ("GunBarrel", (2, 0)),
]
# Which way a sloped plate turns to fill a step, by the sides its hull is on.
SLOPES = {((-1, 0), (0, -1)): "North", ((-1, 0), (0, 1)): "East", ((0, 1), (1, 0)): "South", ((0, -1), (1, 0)): "West"}


def part(kind, pos, rotation, extras=None):
    return {"module_type": kind, "grid_pos": list(pos), "rotation": rotation, "custom_name": None, "subcomponents": None, "extras": extras}


def main():
    grid = {(LEFT + i, TOP - j): c for j, row in enumerate(PLAN) for i, c in enumerate(row) if c != " "}
    hull = {p for p, c in grid.items() if c != "#"}
    around = lambda p, r=1: [(p[0] + a, p[1] + b) for a in range(-r, r + 1) for b in range(-r, r + 1) if (a, b) != (0, 0)]
    beside = lambda p: [(p[0] + 1, p[1]), (p[0] - 1, p[1]), (p[0], p[1] + 1), (p[0], p[1] - 1)]

    cells, modules = [], []
    for p, c in sorted(grid.items()):
        if c == "#":
            touching = tuple(sorted((a, b) for a, b in ((-1, 0), (1, 0), (0, -1), (0, 1)) if (p[0] + a, p[1] + b) in hull))
            assert touching, f"plate at {p} touches nothing"
            # Flat along a side, sloped where the bow steps in.
            slope = SLOPES.get(touching)
            modules.append(part("AngledArmorPlate", p, slope) if slope else part("ArmorPlate", p, "North"))
            continue
        edge = any(q not in hull for q in beside(p))
        layer = "Hallway" if c in ".=" else "Outer" if c == ":" or edge else "Inner"
        cells.append({"grid_pos": list(p), "layer": layer, "material": "Steel"})
        if c in ":_.":
            assert not (c != ":" and edge), f"open side at {p}: {c}"
            continue
        kind, rotation = PARTS[c]
        modules.append(part(kind, p, rotation or ("North" if p[1] > 0 else "South")))
        if c == "@":
            assert all(q in hull for q in around(p)), f"gun at {p} isn't set into the hull"
            assert any(grid.get(q) == "." for q in beside(p)), f"no corridor along the gun at {p}"
            hoists = [q for q in beside(p) if grid[q] == "h"]
            assert hoists and any(grid[q] == "m" for q in beside(hoists[0])), f"no shells reach the gun at {p}"
            modules += [part(k, at, "East", {"turret": list(p)}) for k, at in GUN]

    # Everywhere someone has to stand, from the middle of the corridor.
    seen, todo = {(0, 0)}, [(0, 0)]
    assert grid[(0, 0)] == "."
    while todo:
        for q in beside(todo.pop()):
            if q not in seen and grid.get(q, " ") in ".=" + POSTS:
                seen.add(q)
                todo.append(q)
    lost = [(p, c) for p, c in grid.items() if c in ".=" + POSTS and p not in seen]
    assert not lost, f"no way to {lost}"

    count = collections.Counter(m["module_type"] for m in modules)
    xs, ys = [p[0] for p in hull], [p[1] for p in hull]
    print(f"{len(cells)} hull, {len(modules)} parts, {max(xs) - min(xs) + 1} x {max(ys) - min(ys) + 1}")
    print(dict(count))
    if "--check" not in sys.argv:
        out = {"name": "starter_tug", "hull_cells": cells, "modules": modules, "created_at": "tools/starter/draw.py", "version": 2}
        with open(os.path.join(DESIGNS, "starter.json"), "w") as f:
            json.dump(out, f, indent=1)


main()
