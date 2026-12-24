"""Train a 3D scan with Brush or Spirula and score it on frames it did not see.

    python splat.py prepare COLMAP.exe IMAGES MODEL DATASET --size 1600
    python splat.py train BRUSH.exe DATASET OUT --hold-out 8

    python splat.py split COLMAP.exe DATASET TRAINSET --hold-out 8
    python splat.py train SPIRULA.exe TRAINSET OUT
    python splat.py render BRUSH.exe DATASET OUT/scan.ply OUT/check --hold-out 8

"prepare" leaves out misplaced frames and removes lens distortion. With
--hold-out, Brush keeps every Nth frame out of training, renders those views at
the end and scores them. Leave it away for the version people look at.

Spirula cannot hold frames out, so "split" makes a dataset without them, and
"render" lets Brush draw and score them from the finished scan.
"""

import argparse
import json
import pathlib
import shutil
import subprocess
import sys

import cv2
import numpy as np
from skimage.metrics import structural_similarity

import cameras
import measure


# Brush main options that draw a scan's views and leave the scan as it is.
FROZEN = ["--total-train-iters", 1, "--eval-every", 1, "--eval-save-to-disk", "--export-every", 1000,
          "--mean-noise-weight", 0, "--opac-decay", 0,
          *(part for name in ("mean", "mean-end", "coeffs-dc", "opac", "scale", "rotation")
            for part in (f"--lr-{name}", "1e-12"))]


def prepare(args):
    if args.dataset.exists():
        sys.exit(f"{args.dataset} already exists")
    args.dataset.mkdir(parents=True)
    bad = cameras.misplaced(cameras.read_frames(args.model))
    clean, names = args.dataset / "clean", args.dataset / "misplaced.txt"
    clean.mkdir()
    names.write_text("\n".join(bad) + "\n")
    print(f"left out {len(bad)} misplaced frames")
    log = args.dataset / "prepare.log"
    if measure.run("leave-out", args.dataset / "steps.jsonl", log, [
            args.colmap, "image_deleter", "--input_path", args.model, "--output_path", clean,
            "--image_names_path", names]):
        sys.exit(f"prepare failed; see {log}")
    code = measure.run("prepare", args.dataset / "steps.jsonl", log, [
        args.colmap, "image_undistorter", "--image_path", args.images, "--input_path", clean,
        "--output_path", args.dataset, "--output_type", "COLMAP", "--max_image_size", args.size])
    if code:
        sys.exit(f"prepare failed; see {log}")
    # The other tools look for sparse/0, and do not need the stereo folder.
    target = args.dataset / "sparse" / "0"
    target.mkdir()
    for path in list((args.dataset / "sparse").glob("*.bin")):
        path.rename(target / path.name)
    shutil.rmtree(args.dataset / "stereo", ignore_errors=True)
    shutil.rmtree(clean)


def split(args):
    """The same dataset without the frames that Brush would hold out."""
    names = sorted(frame["name"] for frame in cameras.read_frames(args.dataset / "sparse" / "0"))
    held = names[::args.hold_out]
    (args.trainset / "sparse" / "0").mkdir(parents=True)
    (args.trainset / "images").mkdir()
    (args.trainset / "held-out.txt").write_text("\n".join(held) + "\n")
    if measure.run("split", args.trainset / "steps.jsonl", args.trainset / "split.log", [
            args.colmap, "image_deleter", "--input_path", args.dataset / "sparse" / "0", "--output_path",
            args.trainset / "sparse" / "0", "--image_names_path", args.trainset / "held-out.txt"]):
        sys.exit("split failed")
    for name in set(names) - set(held):
        shutil.copy(args.dataset / "images" / name, args.trainset / "images" / name)
    left = len(cameras.read_frames(args.trainset / "sparse" / "0"))
    if left != len(names) - len(held):
        sys.exit(f"expected {len(names) - len(held)} frames after the split, found {left}")
    print(f"{left} frames to train on, {len(held)} held out")


def train_spirula(args):
    # Without the last two options it shows the scan to the whole network on port
    # 7007 and keeps running after training.
    code = measure.run("train", args.out / "steps.jsonl", args.out / "train.log", [
        args.brush, "train", "--data", args.dataset, "--output-dir-prefix", args.out, "--output-dir-name", "run",
        "--num-iterations", args.steps, "--cap-max", args.splats, "--max-resolution", args.size,
        "--scene-center", "none", "--disable-viewer", 1, "--keep-viewer-alive", 0, *args.extra])
    if code or not (args.out / "run" / "run.ply").exists():
        sys.exit(f"training failed with exit code {code}; see {args.out / 'train.log'}")
    (args.out / "run" / "run.ply").replace(args.out / "scan.ply")


def render(args):
    """Draw the held-out views of a finished scan with Brush, without training it."""
    if args.out.exists():
        sys.exit(f"{args.out} already exists")
    work = args.out / "dataset"
    shutil.copytree(args.dataset / "images", work / "images")
    shutil.copytree(args.dataset / "sparse", work / "sparse")
    shutil.copy(args.scan, work / "init.ply")
    subprocess.run([str(part) for part in [
        args.brush, work, "--eval-split-every", args.hold_out, "--max-resolution", args.size, "--export-path",
        args.out.resolve(), *FROZEN]], capture_output=True, check=True)
    shutil.rmtree(work)
    for path in args.out.glob("export_*.ply"):
        path.unlink()
    args.renders = args.out / "eval_1"
    score(args)


def train(args):
    args.out.mkdir(parents=True, exist_ok=True)
    if "spirula" in args.brush.name:
        if args.hold_out:
            sys.exit("Spirula cannot hold frames out: use split and render")
        return train_spirula(args)
    version = subprocess.run([str(args.brush), "--help"], capture_output=True, text=True).stdout
    steps = "--total-train-iters" if "--total-train-iters" in version else "--total-steps"
    command = [args.brush, args.dataset, steps, args.steps, "--max-resolution", args.size,
               "--max-splats", args.splats, "--export-every", args.steps, "--export-path", args.out.resolve(),
               "--export-name", "scan.ply", "--seed", 42]
    if args.hold_out:
        command += ["--eval-split-every", args.hold_out, "--eval-every", args.steps, "--eval-save-to-disk"]
    code = measure.run("train", args.out / "steps.jsonl", args.out / "train.log", command + args.extra)
    if code or not (args.out / "scan.ply").exists():
        sys.exit(f"training failed with exit code {code}; see {args.out / 'train.log'}")
    with open(args.out / "scan.ply", "rb") as file:
        for line in file:
            if line.startswith(b"element vertex"):
                print(f"{int(line.split()[2])} splats, {(args.out / 'scan.ply').stat().st_size // 10**6} MB")
                break
    if args.hold_out:
        args.renders = args.out / f"eval_{args.steps}"
        score(args)


def closeness(render, truth):
    return round(float(10 * np.log10(255**2 / max(np.mean((render - truth) ** 2), 1e-9))), 2)


def same_light(render, truth):
    """The render with each color stretched and shifted to fit the real frame.

    A phone changes its exposure while filming, and some tools even that out. A
    small difference in brightness costs a lot of PSNR although nothing is wrong.
    """
    fitted = np.empty_like(render)
    for color in range(3):
        one = render[..., color].ravel()
        factor, offset = np.polyfit(one, truth[..., color].ravel(), 1) if one.std() > 1 else (1, 0)
        fitted[..., color] = render[..., color] * factor + offset
    return np.clip(fitted, 0, 255)


def score(args):
    truths = {path.stem: path for path in (args.dataset / "images").rglob("*") if path.is_file()}
    rows = []
    for path in sorted(args.renders.rglob("*.png")):
        render, truth = cv2.imread(str(path)), cv2.imread(str(truths[path.stem]))
        if render.shape != truth.shape:
            truth = cv2.resize(truth, render.shape[1::-1], interpolation=cv2.INTER_AREA)
        render, truth = render.astype(np.float64), truth.astype(np.float64)
        fitted = same_light(render, truth)
        rows.append({"frame": path.stem, "psnr": closeness(render, truth), "psnr_same_light": closeness(fitted, truth),
                     "ssim": round(float(structural_similarity(render, truth, channel_axis=2, data_range=255)), 4),
                     "ssim_same_light": round(float(structural_similarity(fitted, truth, channel_axis=2,
                                                                          data_range=255)), 4)})
    if not rows:
        sys.exit(f"No renders in {args.renders}")
    summary = {"held_out": len(rows)}
    for name in ("psnr", "psnr_same_light", "ssim", "ssim_same_light"):
        values = [row[name] for row in rows]
        summary[name] = round(float(np.mean(values)), 3)
        summary[name + "_worst_tenth"] = round(float(np.percentile(values, 10)), 3)
    (args.renders.parent / "score.json").write_text(json.dumps({"summary": summary, "frames": rows}, indent=1))
    print(json.dumps(summary), flush=True)


def main():
    parser = argparse.ArgumentParser(description=__doc__, formatter_class=argparse.RawDescriptionHelpFormatter)
    commands = parser.add_subparsers(required=True)
    sub = commands.add_parser("prepare")
    for name in ("colmap", "images", "model", "dataset"):
        sub.add_argument(name, type=pathlib.Path)
    sub.add_argument("--size", type=int, default=1600, help="longest side in pixels")
    sub.set_defaults(run=prepare)
    sub = commands.add_parser("train")
    for name in ("brush", "dataset", "out"):
        sub.add_argument(name, type=pathlib.Path, help="Brush or Spirula" if name == "brush" else None)
    sub.add_argument("--steps", type=int, default=30000)
    sub.add_argument("--size", type=int, default=1600)
    sub.add_argument("--splats", type=int, default=1500000, help="most splats; more needs more graphics memory")
    sub.add_argument("--hold-out", type=int, help="keep every Nth frame out of training")
    sub.add_argument("extra", nargs="*", help="further Brush options, after --")
    sub.set_defaults(run=train)
    sub = commands.add_parser("split")
    for name in ("colmap", "dataset", "trainset"):
        sub.add_argument(name, type=pathlib.Path)
    sub.add_argument("--hold-out", type=int, default=8)
    sub.set_defaults(run=split)
    sub = commands.add_parser("render")
    for name in ("brush", "dataset", "scan", "out"):
        sub.add_argument(name, type=pathlib.Path)
    sub.add_argument("--hold-out", type=int, default=8)
    sub.add_argument("--size", type=int, default=1600)
    sub.set_defaults(run=render)
    sub = commands.add_parser("score")
    sub.add_argument("dataset", type=pathlib.Path)
    sub.add_argument("renders", type=pathlib.Path)
    sub.set_defaults(run=score)
    args = parser.parse_args()
    args.run(args)


if __name__ == "__main__":
    main()
