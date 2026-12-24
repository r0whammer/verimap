# verimap-app

One Rust app for Windows and Android that shows a 3D scan (Gaussian splats) and lets you place named pins on its surfaces. It started as the trial in [#181](https://github.com/r0whammer/verimap/issues/181).

It is a Cargo workspace of its own, with its own `Cargo.lock` and Rust version (`rust-toolchain.toml`), so its graphics dependencies stay out of the main workspace. Run all commands below in this folder. They use `rustup`, not the Nix shell.

![The app on a PC](docs/pc.jpg)

![Naming a pin on the phone, and the placed pin](docs/phone.jpg)

The pictures show the "room" scene of the [Mip-NeRF 360](https://jonbarron.info/mipnerf360/) dataset by Barron et al. (CC BY 4.0), as trained by [NerfBaselines](https://huggingface.co/nerfbaselines/nerfbaselines).

## Run it

**PC**

```powershell
cargo run --release -- C:\path\to\scans          # a folder, then choose Open
cargo run --release -- C:\path\to\scans\room.ply # one scan
```

**Android phone** with USB debugging on. `ANDROID_HOME` needs NDK 28.2.13676358, platform 37 and build tools 37.0.0. `JAVA_HOME` needs JDK 17.

```powershell
android\install.ps1 -Serial <serial> -Scans C:\path\to\scans\room.ply
```

Scans on the phone are in `/sdcard/Android/data/io.github.r0whammer.verimap/files/scans`. Uninstalling the app deletes them.

| | PC | Phone |
| --- | --- | --- |
| Look around | Drag | One finger |
| Move | W A S D, Q and E for down and up, Shift is faster. Wheel and middle button also work | Drag with two fingers, spread them to go forward |
| Turn around a point | Drag with the right button | Choose Orbit, then one finger |
| Place a pin | Add pin, then click a surface | Add pin, then tap a surface |

Pins are kept in memory only. They are gone when the app closes.

## Scans

Binary `.ply` files as written by 3D Gaussian splatting tools. An optional `room.view.json` next to `room.ply` sets where to start:

```json
{ "position": [0, 0, 0], "target": [0, 0, 1], "up": [0, -1, 0] }
```

Scans never go into git.

## Test

```powershell
cargo test
cargo clippy --all-targets
```

`tests/ui.rs` operates the real interface and compares it with the pictures in `tests/snapshots`. It prefers software drawing, so it needs no graphics card. `VERIMAP_TEST_ADAPTER=nvidia` picks one by name, and `UPDATE_SNAPSHOTS=1` accepts new pictures.

## Measure speed

```powershell
cargo run --release -- C:\path\to\scans --bench C:\path\to\scans\bench.json
```

`bench.json` holds `{"scan": "room.ply", "seconds": 30}` and may set `resolution`, `shading` and `reach`. The camera turns while every frame is timed, without waiting for the screen. The result is written to `bench.result.json` next to it. On the phone, put `bench.json` into the scan folder and start the app. It runs once.

## Structure

| File | Purpose |
| --- | --- |
| `src/app.rs` | The interface |
| `src/scan.rs` | Reads and checks scan files |
| `src/viewport.rs`, `src/splats.wgsl` | Draws the scan into a texture |
| `src/order.rs` | Sorts the splats from far to near on its own thread |
| `src/camera.rs`, `src/controls.rs` | Camera, mouse, keyboard and touch |
| `src/pick.rs`, `src/pins.rs` | Finds the surface under a tap, keeps the pins |
| `src/keyboard.rs` | Connects the phone's keyboard to text fields |
| `src/bench.rs` | Speed measurement |
| `android/native` | Starts the app on Android. Holds the only `unsafe`: exporting the start function |
| `android/app` | The Android package, with one small Kotlin class |

The renderer deliberately uses no compute shaders. The Pixel 4a's graphics driver fails on parts of them.
