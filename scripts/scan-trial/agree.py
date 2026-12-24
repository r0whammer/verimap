"""Drop picture pairs that contradict the directions found by the global mapper.

    python agree.py database.db sparse-global/0 filtered.db

The global mapper finds good directions for a shaky walk but bad positions. The
incremental mapper finds good positions, but one false pair makes it join two
parts of a room at a wrong angle. This keeps only the pairs whose points fit
the global directions, so the incremental mapper can start from clean pairs.
Frames the global mapper did not place are left out.
"""

import pathlib
import shutil
import sqlite3
import struct
import sys

import cv2
import numpy as np

import cameras

LARGEST_ERROR = 3.0  # pixels, for the middle one of a pair's points
BIG = 2147483647


def lens(connection):
    model, params = connection.execute("SELECT model, params FROM cameras").fetchone()
    values = struct.unpack(f"<{len(params) // 8}d", params)
    if model == 1:  # PINHOLE
        values = (*values, 0, 0, 0, 0)
    elif model != 4:  # OPENCV
        sys.exit("Only the PINHOLE and OPENCV camera models are supported")
    fx, fy, cx, cy, *bend = values
    return np.array([[fx, 0, cx], [0, fy, cy], [0, 0, 1]]), np.array(bend)


def main():
    if len(sys.argv) != 4:
        sys.exit(__doc__)
    source, model, target = map(pathlib.Path, sys.argv[1:])
    shutil.copy(source, target)
    connection = sqlite3.connect(target)
    turns = {frame["name"]: np.array(frame["turn"]) for frame in cameras.read_frames(model)}
    names = dict(connection.execute("SELECT image_id, name FROM images"))
    matrix, bend = lens(connection)
    rays = {}
    for image, rows, cols, data in connection.execute(
            "SELECT image_id, rows, cols, data FROM keypoints WHERE rows > 0"):
        points = np.frombuffer(data, np.float32).reshape(rows, cols)[:, :2].astype(np.float64)
        flat = cv2.undistortPoints(points[:, None], matrix, bend).reshape(-1, 2)
        flat = np.column_stack([flat, np.ones(len(flat))])
        rays[image] = flat / np.linalg.norm(flat, axis=1, keepdims=True)
    drop, kept = [], 0
    pairs = connection.execute("SELECT pair_id, rows, data FROM two_view_geometries WHERE rows > 0").fetchall()
    for pair, rows, data in pairs:
        two = pair % BIG
        one = (pair - two) // BIG
        if names[one] not in turns or names[two] not in turns:
            drop.append((pair,))
            continue
        match = np.frombuffer(data, np.uint32).reshape(rows, 2)
        first = rays[one][match[:, 0]] @ turns[names[one]]
        second = rays[two][match[:, 1]] @ turns[names[two]]
        # With the right directions, one line of travel is square to all of these.
        across = np.cross(first, second)
        travel = np.linalg.svd(across, full_matrices=False)[2][2]
        error = np.abs(across @ travel) / np.maximum(np.linalg.norm(np.cross(second, travel), axis=1), 0.05)
        if np.median(error) * matrix[0, 0] > LARGEST_ERROR:
            drop.append((pair,))
        else:
            kept += 1
    connection.executemany("DELETE FROM two_view_geometries WHERE pair_id = ?", drop)
    connection.executemany("DELETE FROM matches WHERE pair_id = ?", drop)
    connection.commit()
    connection.close()
    print(f"kept {kept} pairs, dropped {len(drop)}")


if __name__ == "__main__":
    main()
