"""Check a finished camera path against the points that pairs of frames share.

    python links.py WORK/database.db WORK/sparse-incremental/0

A mapper can place every frame and still put half the room in the wrong spot.
For each pair of frames that shares many points, this asks whether those points
fit the places the mapper chose. A good path explains nearly all pairs. The
seconds with unexplained pairs show which parts are joined wrongly.
"""

import collections
import json
import pathlib
import sqlite3
import struct
import sys

import cv2
import numpy as np

import cameras

FITS = 4.0  # pixels, for the middle one of a pair's points
STRONG = 50  # shared points; weaker pairs are often false themselves
BIG = 2147483647
PARAMETERS = {0: 3, 1: 4, 2: 4, 3: 5, 4: 8}  # by COLMAP camera model number


def lenses(model):
    """Lens matrix and distortion for each camera of a COLMAP model."""
    data = (model / "cameras.bin").read_bytes()
    count, = struct.unpack_from("<Q", data, 0)
    at, found = 8, {}
    for _ in range(count):
        camera, kind, _, _ = struct.unpack_from("<IiQQ", data, at)
        if kind not in PARAMETERS:
            sys.exit(f"Camera model number {kind} is not supported")
        values = struct.unpack_from(f"<{PARAMETERS[kind]}d", data, at + 24)
        at += 24 + 8 * PARAMETERS[kind]
        if kind in (0, 2, 3):  # one focal length for both directions
            values = (values[0], *values)
        bend = [*values[4:], 0, 0, 0, 0][:4]
        found[camera] = np.array([[values[0], 0, values[2]], [0, values[1], values[3]], [0, 0, 1]]), np.array(bend)
    return found


def explained(database, model, strong=STRONG):
    frames = {frame["name"]: frame for frame in cameras.read_frames(model)}
    lens = lenses(model)
    connection = sqlite3.connect(database)
    names = dict(connection.execute("SELECT image_id, name FROM images"))
    rays, focal = {}, {}
    for image, camera, rows, cols, data in connection.execute(
            "SELECT i.image_id, i.camera_id, k.rows, k.cols, k.data FROM images i JOIN keypoints k USING (image_id) "
            "WHERE k.rows > 0"):
        if names[image] not in frames or camera not in lens:
            continue
        matrix, bend = lens[camera]
        points = np.frombuffer(data, np.float32).reshape(rows, cols)[:, :2].astype(np.float64)
        flat = cv2.undistortPoints(points[:, None], matrix, bend).reshape(-1, 2)
        flat = np.column_stack([flat, np.ones(len(flat))])
        rays[image] = flat / np.linalg.norm(flat, axis=1, keepdims=True) @ np.array(frames[names[image]]["turn"])
        focal[image] = matrix[0, 0]
    good, wrong = 0, collections.Counter()
    for pair, rows, data in connection.execute(
            "SELECT pair_id, rows, data FROM two_view_geometries WHERE rows >= ?", (strong,)):
        two = pair % BIG
        one = (pair - two) // BIG
        if one not in rays or two not in rays:
            continue
        match = np.frombuffer(data, np.uint32).reshape(rows, 2)
        first, second = rays[one][match[:, 0]], rays[two][match[:, 1]]
        way = np.array(frames[names[two]]["position"]) - np.array(frames[names[one]]["position"])
        across = np.cross(way / max(np.linalg.norm(way), 1e-12), first)
        off = np.abs(np.sum(across * second, axis=1)) / np.maximum(np.linalg.norm(across, axis=1), 0.05)
        if np.median(off) * focal[one] <= FITS:
            good += 1
        else:
            wrong[names[one]] += 1
            wrong[names[two]] += 1
    connection.close()
    total = good + sum(wrong.values()) // 2
    return {"strong_pairs": total, "explained_share": round(good / max(total, 1), 3)}, wrong


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    summary, wrong = explained(*map(pathlib.Path, sys.argv[1:]))
    print(json.dumps(summary))
    if wrong:
        print("most unexplained pairs:", ", ".join(f"{name} ({count})" for name, count in wrong.most_common(12)))


if __name__ == "__main__":
    main()
