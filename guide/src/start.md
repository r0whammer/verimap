# Get started

> This chapter and the next four describe the old simulated demo. It is [being removed](https://github.com/r0whammer/verimap/issues/147) and has nothing to do with scanning rooms.

If someone has already started the demo for you, open their address in a current browser with WebGL 2. You need no sensor hardware or camera permissions.

## Start a local demo

On Linux or WSL2, install Nix with flakes enabled. Check the [setup notes](https://github.com/r0whammer/verimap/blob/main/README.md#requirements) for shared Nix installations. From a terminal, run:

```sh
git clone https://github.com/r0whammer/verimap.git
cd verimap
nix develop --accept-flake-config
just dev
```

The first build downloads tools and dependencies. Leave the terminal running and open <http://127.0.0.1:5173> on the same computer. On a phone, that address points to the phone itself.

![Initial 3D view with a white anchor, zero tracks and the Play button](images/start.png)

*An empty grid at 0:00 is expected. Look for Ready under Core before starting.*

## Run the first four seconds

1. Choose **Play** at **1×**. Watch the track count increase.
2. Choose **Pause** near four seconds. **Live** means you're at the latest simulated time, even while paused.
3. Choose **Step** once. The clock advances one tick. Now [explore the map](map.md).

If the map loses its WebGL context, use **Restart map** in the renderer alert. This rebuilds the view from the session. Reloading the browser starts a fresh session.
