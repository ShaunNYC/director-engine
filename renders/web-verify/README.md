# renders/web-verify/ — web-vs-lavapipe perceptual verification drop zone

Loop 11 (web, Team W2), director scope note 2026-11-11. Purpose: hold
everything the loop-11 trust team needs to run its perceptual
comparison (SSIM / mean-abs-diff + % differing pixels) between a scene
rendered in the **browser** (web build) and the same scene rendered on
**native lavapipe**.

## Status: NO WEB FRAMES YET

No web-rendered PNG exists in this directory yet, and none can be
produced by a headless run: capturing one needs a live browser, and the
web build is a live preview (it renders to a canvas; it has no PNG
readback path). The
frames must be captured in a **live browser** by the trust team or
the director at merge time, using the capture harness below. Do not
treat the absence of frames here as a missing deliverable of the web
loop — the harness + reference side are the deliverable.

## How to capture web frames (live browser)

1. Build + serve (from the worktree root):
   `./scripts/setup-web.sh` (or reuse the built `web/pkg/`), then
   `cd web && python3 -m http.server 8000`, open
   `http://localhost:8000/`.
2. Click **Orbit scene** (or **Demo scene**). The preview loops.
3. Click **Capture frame (PNG)**. It downloads two files:
   - `web-frame-<scene>-<nn>.png` — the canvas pixels, read inside
     `requestAnimationFrame` after Bevy's render for that frame, so
     the drawing buffer still holds the frame.
   - `web-frame-<scene>-<nn>.params.json` — scene, size, backend
     hint (`navigator.gpu` presence — a hint only; wgpu chooses the
     backend internally), user agent, capture time.
4. Move both files into this directory (`renders/web-verify/`).
   Naming is fixed by the page; do not rename (the trust tool keys
   off the names).
5. If a capture comes back blank, the drawing buffer was already
   composited — retry, or take a browser screenshot (or
   headless-Chromium `--screenshot`) instead and note that in a
   `CAPTURE-NOTES.md` here.

Caveats, stated plainly:

- The preview **loops**, so a captured frame has no recorded frame
  number. Capture the frame you want and note which loop pass / which
  visual moment it was (e.g. "cube mid-travel, camera A"). The
  perceptual comparison is tolerant of that; an exact-hash
  comparison is not the tool for web at all (`web.determinism` in `mechanisms.toml`).
- Record the browser + GPU + backend in the params file's
  `user_agent` / `navigator_gpu_present` fields; if you know which
  backend actually ran (WebGPU vs WebGL2 — check `chrome://gpu` or
  the console), add it to `CAPTURE-NOTES.md`.
- Compare **perceptually** (SSIM / mean-abs-diff), never by exact
  hash: browser pixels are not hash-deterministic across GPUs,
  drivers, or browsers.

## The lavapipe reference side

`lavapipe-reference/` holds the native reference renders for the
same scenes, produced by Team W2 with the release binary on lavapipe
(AMD EPYC 9D25, mesa-vulkan-drivers 25.2.8) — see
`lavapipe-reference/README.md` for the exact commands. The orbit
reference is the full 48-frame sequence with `--hash` output, so the
trust tool can compare any web frame against the closest lavapipe
frame by content, not by frame number.

## Files in this directory

- `README.md` — this file.
- `orbit.toml` — exact copy of `scenes/orbit.toml` used by the web
  demo (the page embeds the same file via `include_str!`).
- `orbit.params.json` — exact render parameters for the orbit scene.
- `demo.params.json` — exact render parameters for the M1 demo scene
  (built-in, no scene file).
- `lavapipe-reference/` — native lavapipe renders (see its README).
- `web-frame-*.png` + `web-frame-*.params.json` — captured in a live
  browser; absent until someone runs the capture above.

## Git note

`renders/` is gitignored repo-wide, so nothing in this directory is
committed — it lives in this worktree on this VM. If the trust
comparison needs these files elsewhere, copy the directory; do not
`git add -f` PNGs into the repo.
