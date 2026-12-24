"""Find where each frame was taken with COLMAP, and report how well that went.

    python cameras.py find COLMAP.exe IMAGES WORK --features aliked --mapper global
    python cameras.py report WORK/sparse --images IMAGES

IMAGES holds frames whose names sort in the order they were filmed. WORK gets
the database, the logs, the timings and one model per connected piece.
"""

import argparse
import json
import math
import pathlib
import sqlite3
import statistics
import struct
import sys

import numpy as np

import measure

FEATURES = {
    "sift": ("SIFT", "SIFT_BRUTEFORCE"),
    "sift-lightglue": ("SIFT", "SIFT_LIGHTGLUE"),
    "aliked": ("ALIKED_N16ROT", "ALIKED_LIGHTGLUE"),
    "aliked32": ("ALIKED_N32", "ALIKED_LIGHTGLUE"),
}


def read_frames(model):
    """Names, positions and seen-point counts from a COLMAP images.bin."""
    data = (model / "images.bin").read_bytes()
    count, = struct.unpack_from("<Q", data, 0)
    at, frames = 8, []
    for _ in range(count):
        values = struct.unpack_from("<I7dI", data, at)
        at += struct.calcsize("<I7dI")
        end = data.index(b"\0", at)
        name = data[at:end].decode()
        at = end + 1
        points, = struct.unpack_from("<Q", data, at)
        at += 8
        ids = struct.unpack_from("<" + "2dq" * points, data, at)[2::3]
        at += 24 * points
        w, x, y, z = values[1:5]
        t = values[5:8]
        turn = ((1 - 2 * (y * y + z * z), 2 * (x * y - z * w), 2 * (x * z + y * w)),
                (2 * (x * y + z * w), 1 - 2 * (x * x + z * z), 2 * (y * z - x * w)),
                (2 * (x * z - y * w), 2 * (y * z + x * w), 1 - 2 * (x * x + y * y)))
        position = tuple(-sum(turn[row][axis] * t[row] for row in range(3)) for axis in range(3))
        frames.append({"name": name, "position": position, "turn": turn, "points": sum(i != -1 for i in ids)})
    return sorted(frames, key=lambda frame: frame["name"])


def models_in(folder):
    folder = pathlib.Path(folder)
    found = [folder] if (folder / "images.bin").exists() else []
    found += [path.parent for path in folder.glob("*/images.bin")]
    return sorted(found, key=lambda path: -len(read_frames(path)))


def misplaced(frames):
    """Frames that lie far away from where the frames around them are, or saw almost nothing."""
    places = np.array([frame["position"] for frame in frames])
    middle = np.array([np.median(places[max(0, i - 4):i + 5], axis=0) for i in range(len(places))])
    off = np.linalg.norm(places - middle, axis=1)
    return [frame["name"] for frame, far in zip(frames, off > 4 * np.percentile(off, 90)) if far or frame["points"] < 30]


def path_check(frames):
    """How far and how much the camera moved between frames that follow each other.

    A step many times longer than usual means a frame was put in the wrong place.
    A phone held upright hardly leans sideways, so if many frames lean, parts of
    the room were joined at a wrong angle. That is easy to miss: each part still
    looks right on its own. Pictures filmed sideways or at an angle also count.
    If one stretch moves many times faster than the rest, it got the wrong size.
    """
    steps, turns = [], []
    for one, two in zip(frames, frames[1:]):
        steps.append(math.dist(one["position"], two["position"]))
        same = sum(one["turn"][row][axis] * two["turn"][row][axis] for row in range(3) for axis in range(3))
        turns.append(math.degrees(math.acos(max(-1, min(1, (same - 1) / 2)))))
    usual = statistics.median(steps) or 1e-9
    stretches = [statistics.median(steps[i:i + 12]) for i in range(max(1, len(steps) - 11))]
    sideways = np.array([frame["turn"][0] for frame in frames])
    weight = np.ones(len(frames))
    for _ in range(30):
        up = np.linalg.svd(sideways * weight[:, None])[2][2]
        weight = 1 / np.sqrt(np.abs(sideways @ up) + 0.02)
    lean = np.degrees(np.arcsin(np.clip(np.abs(sideways @ up), 0, 1)))
    return {"misplaced": len(misplaced(frames)), "jumps": sum(step > 10 * usual for step in steps),
            "fastest_stretch": round(max(stretches) / usual, 1), "leaning_share": round(float((lean > 12).mean()), 3),
            "median_turn_degrees": round(statistics.median(turns), 1),
            "weak_frames": sum(frame["points"] < 50 for frame in frames)}


def broken_links(database):
    """Neighbouring frames that share no confirmed points: where the walk falls apart."""
    connection = sqlite3.connect(database)
    names = dict(connection.execute("SELECT image_id, name FROM images"))
    rows = dict(connection.execute("SELECT pair_id, rows FROM two_view_geometries"))
    connection.close()
    order = sorted(names, key=names.get)
    # COLMAP numbers a pair as smaller id * 2147483647 + larger id.
    return [names[one] for one, two in zip(order, order[1:])
            if not rows.get(min(one, two) * 2147483647 + max(one, two))]


def report(folder, images):
    total = sum(1 for path in pathlib.Path(images).iterdir() if path.suffix.lower() in (".jpg", ".png"))
    pieces = [(path, [frame["name"] for frame in read_frames(path)]) for path in models_in(folder)]
    largest = len(pieces[0][1]) if pieces else 0
    anywhere = len({name for _, names in pieces for name in names})
    result = {"frames": total, "pieces": len(pieces), "largest": largest,
              "largest_share": round(largest / total, 3), "any_piece_share": round(anywhere / total, 3),
              "piece_sizes": [len(names) for _, names in pieces][:12],
              "best_model": str(pieces[0][0]) if pieces else None}
    if largest > 1:
        result.update(path_check(read_frames(pieces[0][0])))
    print(json.dumps(result), flush=True)
    return result


def find(args):
    work = args.work
    work.mkdir(parents=True, exist_ok=True)
    database = work / "database.db"
    results = work / "steps.jsonl"
    extract, match = FEATURES[args.features]

    def step(label, *command):
        code = measure.run(label, results, work / f"{label}.log", [args.colmap, *command])
        if code:
            sys.exit(f"{label} failed with exit code {code}; see {work / (label + '.log')}")

    if not database.exists():
        limit = ["--SiftExtraction.max_num_features", args.points] if extract == "SIFT" else \
                ["--AlikedExtraction.max_num_features", args.points]
        step("extract", "feature_extractor", "--database_path", database, "--image_path", args.images,
             "--ImageReader.single_camera", 0 if args.own_camera else 1,
             "--ImageReader.single_camera_per_image", 1 if args.own_camera else 0,
             "--ImageReader.camera_model", args.camera,
             *(["--ImageReader.camera_params", args.lens] if args.lens else []),
             "--FeatureExtraction.type", extract, "--FeatureExtraction.max_image_size", args.size, *limit)
        if args.pairs == "all":
            step("match", "exhaustive_matcher", "--database_path", database, "--FeatureMatching.type", match)
        else:
            step("match", "sequential_matcher", "--database_path", database, "--FeatureMatching.type", match,
                 "--SequentialMatching.overlap", args.overlap, "--SequentialMatching.loop_detection", 1,
                 "--SequentialMatching.loop_detection_period", args.loop_every)
    if args.mapper == "none":
        return
    sparse = work / f"sparse-{args.mapper}{args.tag}"
    sparse.mkdir(exist_ok=True)
    command = "global_mapper" if args.mapper == "global" else "mapper"
    step(command, command, "--database_path", database, "--image_path", args.images, "--output_path", sparse,
         *args.extra)
    summary = report(sparse, args.images)
    summary["broken_links"] = broken_links(database)
    print(f"{len(summary['broken_links'])} breaks between neighbouring frames", flush=True)
    if summary["best_model"]:
        import links  # it needs this file, so it cannot be imported at the top
        summary.update(links.explained(database, pathlib.Path(summary["best_model"]))[0])
        print(f"the path explains {summary['explained_share']:.1%} of {summary['strong_pairs']} strong pairs")
    summary.update(features=args.features, pairs=args.pairs, mapper=args.mapper, overlap=args.overlap)
    (work / f"report-{args.mapper}{args.tag}.json").write_text(json.dumps(summary, indent=1))


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    sub = commands.add_parser("find")
    sub.add_argument("colmap", type=pathlib.Path)
    sub.add_argument("images", type=pathlib.Path)
    sub.add_argument("work", type=pathlib.Path)
    sub.add_argument("--features", choices=FEATURES, default="aliked")
    sub.add_argument("--points", type=int, default=4096, help="most points kept per frame")
    sub.add_argument("--size", type=int, default=1600, help="longest side used to find points")
    sub.add_argument("--camera", default="OPENCV")
    sub.add_argument("--lens", help="known lens numbers in COLMAP's order for the camera model; helps the global mapper")
    sub.add_argument("--own-camera", action="store_true", help="every picture has its own lens settings")
    sub.add_argument("--pairs", choices=("video", "all"), default="video")
    sub.add_argument("--overlap", type=int, default=10)
    sub.add_argument("--loop-every", type=int, default=5,
                     help="every how many frames to look for earlier frames that show the same place")
    sub.add_argument("--mapper", choices=("incremental", "global", "none"), default="global",
                     help="none stops after matching, the part that needs the graphics card")
    sub.add_argument("--tag", default="", help="added to the output names, to keep several tries")
    sub.add_argument("extra", nargs="*", help="further COLMAP mapper options, after --")
    sub.set_defaults(run=find)
    sub = commands.add_parser("report")
    sub.add_argument("folder", type=pathlib.Path)
    sub.add_argument("--images", type=pathlib.Path, required=True)
    sub.set_defaults(run=lambda args: report(args.folder, args.images))
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
