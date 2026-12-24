"""Compare a camera path with measured positions from the TUM RGB-D dataset.

    python truth.py MODEL SCENE_FOLDER

SCENE_FOLDER holds rgb.txt and groundtruth.txt. The frames must be numbered by
their place in the video, as frames.py names them. The path is moved, turned
and scaled onto the measured one first, because a video alone has no size.
"""

import pathlib
import sys

import numpy as np

import cameras


def table(path):
    return [line.split() for line in path.read_text().splitlines() if line and not line.startswith("#")]


def main():
    if len(sys.argv) != 3:
        sys.exit(__doc__)
    model, scene = map(pathlib.Path, sys.argv[1:])
    times = [float(row[0]) for row in table(scene / "rgb.txt")]
    truth = np.array([[float(value) for value in row[:4]] for row in table(scene / "groundtruth.txt")])
    found, measured = [], []
    for frame in cameras.read_frames(model):
        when = times[int(pathlib.Path(frame["name"]).stem)]
        near = np.abs(truth[:, 0] - when).argmin()
        if abs(truth[near, 0] - when) < 0.02:
            found.append(frame["position"])
            measured.append(truth[near, 1:])
    found, measured = np.array(found), np.array(measured)
    a, b = found - found.mean(axis=0), measured - measured.mean(axis=0)
    u, size, v = np.linalg.svd(b.T @ a)
    flip = np.diag([1, 1, np.sign(np.linalg.det(u @ v))])
    scale = np.trace(np.diag(size) @ flip) / (a**2).sum()
    error = np.linalg.norm(b - scale * a @ (u @ flip @ v).T, axis=1)
    print(f"{len(error)} frames, error in cm: typical {np.sqrt((error**2).mean()) * 100:.1f}, "
          f"middle {np.median(error) * 100:.1f}, worst {error.max() * 100:.1f}")


if __name__ == "__main__":
    main()
