# GPUI, patched for Helio

`vendor/gpui`, `gpui_apple`, `gpui_linux`, `gpui_wgpu` and `gpui_windows`
are those crates of Zed at the revision the workspace `Cargo.toml` pins
(Apache-2.0, `LICENSE-APACHE` in each), copied by `tools/vendor-gpui`, with
the patches below. The workspace's `[patch]` section builds them in place of
Zed's; GPUI's other crates still come from Zed's repository at that revision.
They are not members of the workspace: `cargo clippy --workspace` and
`cargo test --workspace` leave them out, as they leave out every dependency.

## The patches

Comments name Helio where a patch decides something; the lines that only
follow on (masks made with `ContentMask::new`, shaders reading the new
fields) are not marked.

- **What scrolls fades toward its edges** (`gpui`: `window.rs`, `style.rs`,
  `styled.rs`, `elements/div.rs`, `elements/list.rs`; the shaders of
  `gpui_apple`, `gpui_wgpu` and `gpui_windows`). `Styled::fade_y(length)`
  makes a scroll area's content fade out toward its top and bottom edges,
  each over as far as it goes on past that edge, up to `length`: none at
  the start, all of it once there is that much more. A `ContentMask`
  carries an `EdgeFade` (its edges and lengths) beside its bounds, worked
  out as the area paints, from where it is scrolled to; every primitive's
  fragment shader multiplies its alpha by it (Metal, WGSL with its WebGL
  record reader, HLSL; surfaces, the video, do not fade). A mask that
  fades nothing keeps the fade of the one it is in. GPUI clips content at
  the mask's edge, and Helio's scroll areas sit on glass: a gradient
  drawn over the content would tint it.
- **A Wayland touchpad's scrolling** (`gpui_linux`:
  `linux/wayland/client.rs`, `linux/wayland/window.rs`). It follows the
  fingers: GPUI scrolled three times as far as they moved, which GTK's apps
  do not. As they leave the touchpad moving (`axis_stop`), it scrolls on
  (`Fling`: the speed falls by e^-4 a second, as in GTK), a step at each
  frame, until a scroll, a wheel or a click stops it: on Wayland momentum
  is each app's to do, and GPUI stopped dead. Upstream has neither (Zed's
  `main`, December 2026).

## Moving to another revision

1. Keep the patches: `tools/vendor-gpui && git diff -R -- vendor > gpui.patch`
   (the copies as the pinned revision has them, against the patched ones).
2. Pin the new revision (`gpui` and `gpui_platform` in the workspace
   `Cargo.toml`), `cargo update -p gpui`, then `tools/vendor-gpui`.
3. `git apply -3 gpui.patch`, settle what does not apply, and change this
   page where a patch changed. A crate that holds no patch any more can go:
   take it out of `tools/vendor-gpui`, `vendor/` and the `[patch]` section.
