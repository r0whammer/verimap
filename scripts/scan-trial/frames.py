"""Measure a phone video and pick the frames to build a 3D room from.

    python frames.py measure VIDEO motion.csv
    python frames.py pick VIDEO motion.csv OUT_DIR --every 0.25 --method fixed
    python frames.py pick VIDEO motion.csv OUT_DIR --every 0.25 --method sharp
    python frames.py pick VIDEO motion.csv OUT_DIR --turn 60 --method sharp

"fixed" takes a frame at a constant rate. "sharp" splits the video into equal
steps and takes the sharpest frame of each. With --every a step is a length of
time; with --turn it is an amount of picture movement in pixels (at 480 px
width), so fast parts of the walk get more frames than slow parts.

VIDEO can also be a folder of pictures filmed at 30 frames a second.
"""

import argparse
import csv
import pathlib
import sys

import cv2
import numpy as np

SMALL_WIDTH = 480


def small_gray(frame):
    height, width = frame.shape[:2]
    scale = SMALL_WIDTH / width
    small = cv2.resize(frame, (SMALL_WIDTH, round(height * scale)), interpolation=cv2.INTER_AREA)
    return cv2.cvtColor(small, cv2.COLOR_BGR2GRAY)


def frames_of(video):
    if pathlib.Path(video).is_dir():
        for index, path in enumerate(sorted(pathlib.Path(video).iterdir())):
            yield index, index / 30, cv2.imread(str(path))
        return
    capture = cv2.VideoCapture(str(video))
    if not capture.isOpened():
        sys.exit(f"Cannot open {video}")
    index = 0
    while True:
        ok, frame = capture.read()
        if not ok:
            return
        yield index, capture.get(cv2.CAP_PROP_POS_MSEC) / 1000, frame
        index += 1


def movement(before, now):
    """Median picture movement in pixels and the number of points followed."""
    corners = cv2.goodFeaturesToTrack(before, 400, 0.01, 8)
    if corners is None:
        return float("nan"), 0
    moved, found, _ = cv2.calcOpticalFlowPyrLK(before, now, corners, None, winSize=(31, 31), maxLevel=4)
    back, found_back, _ = cv2.calcOpticalFlowPyrLK(now, before, moved, None, winSize=(31, 31), maxLevel=4)
    good = (found.ravel() == 1) & (found_back.ravel() == 1)
    good &= np.linalg.norm((back - corners).reshape(-1, 2), axis=1) < 1.0
    if good.sum() < 8:
        return float("nan"), int(good.sum())
    return float(np.median(np.linalg.norm((moved - corners).reshape(-1, 2)[good], axis=1))), int(good.sum())


def measure(args):
    rows, before = [], None
    for index, seconds, frame in frames_of(args.video):
        gray = small_gray(frame)
        full = cv2.cvtColor(frame, cv2.COLOR_BGR2GRAY)
        sharp = cv2.Laplacian(cv2.GaussianBlur(full, (3, 3), 0), cv2.CV_32F).var()
        moved, points = (0.0, 0) if before is None else movement(before, gray)
        rows.append((index, f"{seconds:.4f}", f"{sharp:.3f}", f"{moved:.3f}", points, f"{gray.mean():.1f}"))
        before = gray
    with open(args.table, "w", newline="") as file:
        writer = csv.writer(file)
        writer.writerow(("frame", "seconds", "sharpness", "movement", "points", "brightness"))
        writer.writerows(rows)
    print(f"{len(rows)} frames measured")


def read_table(path):
    with open(path, newline="") as file:
        rows = list(csv.DictReader(file))
    return {key: np.array([float(row[key]) for row in rows]) for key in rows[0]}


def choose(table, every, turn, method):
    if turn:
        moved = table["movement"].copy()
        # Where the picture could not be followed, assume it moved fast.
        moved[np.isnan(moved)] = np.nanpercentile(moved, 95)
        # A small constant keeps a few frames while the phone stands still.
        step = np.floor(np.cumsum(moved + turn / 60) / turn)
    else:
        step = np.floor(table["seconds"] / every)
    picked = []
    for value in np.unique(step):
        members = np.flatnonzero(step == value)
        picked.append(members[np.argmax(table["sharpness"][members])] if method == "sharp" else members[0])
    return np.array(picked)


def pick(args):
    table = read_table(args.table)
    picked = choose(table, args.every, args.turn, args.method)
    args.out.mkdir(parents=True, exist_ok=True)
    if any(args.out.iterdir()):
        sys.exit(f"{args.out} is not empty")
    wanted = set(picked.tolist())
    for index, _, frame in frames_of(args.video):
        if index in wanted:
            if args.max_side and max(frame.shape[:2]) > args.max_side:
                scale = args.max_side / max(frame.shape[:2])
                frame = cv2.resize(frame, None, fx=scale, fy=scale, interpolation=cv2.INTER_AREA)
            cv2.imwrite(str(args.out / f"{index:06d}.jpg"), frame, [cv2.IMWRITE_JPEG_QUALITY, 95])
    gaps = np.diff(table["seconds"][picked])
    print(f"{len(picked)} frames, median sharpness {np.median(table['sharpness'][picked]):.1f}, "
          f"longest gap {gaps.max():.2f} s")


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    sub = commands.add_parser("measure")
    sub.add_argument("video", type=pathlib.Path)
    sub.add_argument("table", type=pathlib.Path)
    sub.set_defaults(run=measure)
    sub = commands.add_parser("pick")
    sub.add_argument("video", type=pathlib.Path)
    sub.add_argument("table", type=pathlib.Path)
    sub.add_argument("out", type=pathlib.Path)
    step = sub.add_mutually_exclusive_group(required=True)
    step.add_argument("--every", type=float, help="seconds per step")
    step.add_argument("--turn", type=float, help="picture movement per step, in pixels at 480 px width")
    sub.add_argument("--method", choices=("fixed", "sharp"), default="sharp")
    sub.add_argument("--max-side", type=int, default=0, help="shrink frames to this longest side")
    sub.set_defaults(run=pick)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
