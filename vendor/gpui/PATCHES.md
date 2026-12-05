# GPUI, patched for Helio

`vendor/gpui`, `gpui_apple`, `gpui_linux`, `gpui_wgpu` and `gpui_windows`
are those crates of Zed at the revision the workspace `Cargo.toml` pins
(Apache-2.0, `LICENSE-APACHE` in each), copied by `tools/vendor-gpui`, with
the patches below. The workspace's `[patch]` section builds them in place of
Zed's; GPUI's other crates still come from Zed's repository at that revision.
They are not members of the workspace: `cargo clippy --workspace` and
`cargo test --workspace` leave them out, as they leave out every dependency.

## The patches

None yet.

## Moving to another revision

1. Keep the patches: `tools/vendor-gpui && git diff -R -- vendor > gpui.patch`
   (the copies as the pinned revision has them, against the patched ones).
2. Pin the new revision (`gpui` and `gpui_platform` in the workspace
   `Cargo.toml`), `cargo update -p gpui`, then `tools/vendor-gpui`.
3. `git apply -3 gpui.patch`, settle what does not apply, and change this
   page where a patch changed. A crate that holds no patch any more can go:
   take it out of `tools/vendor-gpui`, `vendor/` and the `[patch]` section.
