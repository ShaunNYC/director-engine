# lavapipe-reference/ — native reference renders for web verification

Produced by Team W2 on 2026-11-11 with the loop-11 release binary on
lavapipe (AMD EPYC 9D25, mesa-vulkan-drivers 25.2.8):

```sh
./target/release/director render scenes/orbit.toml --out renders/web-verify/lavapipe-reference/orbit --frames 48 --hash
./target/release/director render --style pbr --frames 48 --out renders/web-verify/lavapipe-reference/demo --hash
```

Results (both exit 0, 48 frames each):

- `orbit/frame_000000.png` raw-pixel SHA-256:
  `4c1a8334f28e6aed5bab6f848333dab4c562f182c3acb035931928b4bba6f515`
  — exactly the pinned value in `mechanisms.toml`
  (`pinned_orbit_pbr_frame0_raw`). No pin moved.
- `orbit/frame_000047.png`: `2c40a94b4ccf2925ca0ecb18e08288865835e00fae1639992cc18af9fb4d8cb0`
- `demo/frame_000000.png`: `e3d3bea5e0f59c6aeba877f136a9fa736d392f91fa7dc22d666576cb0d8350c7`
- Note: `demo/frame_000002.png` and `demo/frame_000047.png` share a
  hash (`2915dd19…`) — expected: the demo cube rotates 2°/frame and a
  cube has 90° rotational symmetry around Y (94° − 4° = 90°), so those
  two frames are the same picture. Not a bug.

Full per-frame `--hash` output is not stored here; re-render with `--hash` to get it.
Use these frames as the lavapipe side of the trust team's perceptual
comparison against `renders/web-verify/web-frame-*.png` (captured in a
live browser — see the parent README). Compare perceptually (SSIM /
mean-abs-diff), never by exact hash.
