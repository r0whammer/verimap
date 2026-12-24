"""Render a finished scan from places the camera never was.

    python views.py BRUSH.exe DATASET SCAN.ply OUT --count 6

Held-out frames sit right between training frames, so they flatter a scan.
This takes camera positions along the path and also renders each one moved
sideways, moved back, and turned around, plus one view from above. Look at the
pictures: holes and floating debris show up here first.

Brush can only render the views of a dataset, so this writes a small dataset
with the wanted views and lets Brush train one step on it that changes nothing.
"""

import argparse
import math
import pathlib
import shutil
import subprocess
import sys

import cv2
import numpy as np

import cameras
import splat


def quaternion(turn):
    """World-to-camera rotation matrix to COLMAP's w, x, y, z."""
    m = np.asarray(turn)
    values = np.array([1 + m[0, 0] + m[1, 1] + m[2, 2], 1 + m[0, 0] - m[1, 1] - m[2, 2],
                       1 - m[0, 0] + m[1, 1] - m[2, 2], 1 - m[0, 0] - m[1, 1] + m[2, 2]])
    k = int(values.argmax())
    q = {0: (values[0], m[2, 1] - m[1, 2], m[0, 2] - m[2, 0], m[1, 0] - m[0, 1]),
         1: (m[2, 1] - m[1, 2], values[1], m[0, 1] + m[1, 0], m[0, 2] + m[2, 0]),
         2: (m[0, 2] - m[2, 0], m[0, 1] + m[1, 0], values[2], m[1, 2] + m[2, 1]),
         3: (m[1, 0] - m[0, 1], m[0, 2] + m[2, 0], m[1, 2] + m[2, 1], values[3])}[k]
    return np.array(q) / np.linalg.norm(q)


def up_direction(frames):
    """A phone tips up and down far more than it leans, so its sideways directions
    are nearly level. Up is the direction that is square to all of them."""
    sideways = np.array([frame["turn"][0] for frame in frames])
    square = np.linalg.svd(sideways)[2][2]
    picture_up = -np.mean([frame["turn"][1] for frame in frames], axis=0)
    return square * np.sign(square @ picture_up)


def looking(forward, up):
    forward = forward / np.linalg.norm(forward)
    right = np.cross(forward, up)
    right /= np.linalg.norm(right)
    return np.stack([right, np.cross(forward, right), forward])


def wanted(frames, count, walk):
    up = up_direction(frames)
    for number in np.linspace(0, len(frames) - 1, count + 2).astype(int)[1:-1]:
        frame = frames[number]
        place, forward = np.array(frame["position"]), np.array(frame["turn"][2])
        level = forward - (forward @ up) * up
        if np.linalg.norm(level) < 0.2:
            continue
        level /= np.linalg.norm(level)
        side = np.cross(level, up)
        name = pathlib.Path(frame["name"]).stem
        yield f"{name}-0-level", place, looking(level, up)
        yield f"{name}-1-side", place + side * walk, looking(level, up)
        yield f"{name}-2-back", place - level * walk, looking(level, up)
        yield f"{name}-3-behind", place, looking(-level, up)
    places = np.array([frame["position"] for frame in frames])
    middle = np.median(places, axis=0)
    size = np.percentile(np.linalg.norm(places - middle, axis=1), 90)
    side = np.cross(up, [1.0, 0, 0] if abs(up[0]) < 0.9 else [0, 1.0, 0])
    yield "above", middle + up * size * 2.5, looking(-up, side)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    for name in ("brush", "dataset", "scan", "out"):
        parser.add_argument(name, type=pathlib.Path)
    parser.add_argument("--count", type=int, default=6, help="places along the path")
    parser.add_argument("--walk", type=float, help="how far to move away, in scan units; default a tenth of the path's width")
    args = parser.parse_args()
    if args.out.exists():
        sys.exit(f"{args.out} already exists")
    model = args.dataset / "sparse" / "0"
    frames = cameras.read_frames(model)
    places = np.array([frame["position"] for frame in frames])
    walk = args.walk or 0.2 * float(np.percentile(np.linalg.norm(places - np.median(places, axis=0), axis=1), 90))
    width, height, angle = 960, 720, math.radians(75)
    focal = width / 2 / math.tan(angle / 2)
    work = args.out / "dataset"
    (work / "sparse" / "0").mkdir(parents=True)
    (work / "images").mkdir()
    lines, names = [], []
    blank = np.zeros((height, width, 3), np.uint8)
    for name, place, turn in wanted(frames, args.count, walk):
        for part in ("a-render", "b-spare"):  # Brush keeps every second view for rendering.
            names.append(f"{name}-{part}.png")
            cv2.imwrite(str(work / "images" / names[-1]), blank)
            q, t = quaternion(turn), -turn @ place
            lines.append(" ".join(map(str, [len(names), *q, *t, 1, names[-1]])) + "\n\n")
    (work / "sparse/0/cameras.txt").write_text(f"1 PINHOLE {width} {height} {focal} {focal} {width / 2} {height / 2}\n")
    (work / "sparse/0/images.txt").write_text("".join(lines))
    (work / "sparse/0/points3D.txt").write_text("")
    shutil.copy(args.scan, work / "init.ply")
    done = subprocess.run([str(part) for part in [args.brush, work, "--eval-split-every", 2, "--export-path",
                                                  args.out.resolve(), *splat.FROZEN]], capture_output=True, text=True)
    renders = sorted((args.out / "eval_1").rglob("*.png"))
    if not renders:
        sys.exit(f"Brush rendered nothing: {done.stderr[-2000:]}")
    for path in renders:
        path.replace(args.out / path.name.replace("-a-render", ""))
    shutil.rmtree(work)
    shutil.rmtree(args.out / "eval_1")
    for path in args.out.glob("export_*.ply"):
        path.unlink()
    print(f"{len(renders)} views, moved {walk:.2f} units off the path")


if __name__ == "__main__":
    main()
