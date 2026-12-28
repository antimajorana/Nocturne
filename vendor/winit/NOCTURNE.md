# Nocturne patch

This is `winit` 0.30.13 from crates.io, by the winit contributors, distributed under
the Apache License 2.0 (see `LICENSE`). It is kept here until an upstream winit release
stops attaching normalized touch pressure to non-stylus pointers on Android.

The change: in `src/platform_impl/android/mod.rs`, `touch_force_for_tool` reports
`Some(Force::Normalized(pointer.pressure() as f64))` only when `pointer.tool_type()` is
`ToolType::Stylus` or `ToolType::Eraser`. Release 0.30.13 attached a finite force to
every Android pointer, including fingers, which caused Nocturne's stylus classifier to
treat every finger touch as a pen and disable one-finger panning, two-finger panning,
and pinch zoom.

The iOS event-loop builder can also pass an application delegate class to
`UIApplicationMain`. Nocturne uses this hook to receive incoming document and widget
URLs. Winit continues to observe UIKit lifecycle notifications directly.

When upstream winit gates Android touch force on stylus/eraser tool types and offers
an iOS application delegate hook, remove this folder and its `[patch.crates-io]` line
in the workspace `Cargo.toml`.
