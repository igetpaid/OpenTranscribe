//! Hardware-driven first-run recommendations and reusable prompt flags.
//!
//! On startup the app inspects the detected GPU and offers the best available
//! acceleration for that hardware. The user can accept the download, cancel
//! (asked again next launch), or choose "never" (persisted in
//! `settings.prompt_flags`). New recommendation kinds can be added here without
//! changing the frontend flag/command plumbing.

use crate::settings::Settings;
use crate::state::GpuInfo;
use serde_json::{json, Value};

/// Stable prompt ids stored in `Settings::prompt_flags`.
pub const CUDA_ADDON: &str = "cuda_addon";

/// Approximate CUDA wheel download size in MB (matches `provision.rs`).
const CUDA_ADDON_MB: u64 = 630;

/// Describe the best acceleration available for the detected hardware, if it
/// still needs user consent. Returns `{"show": false}` when there is nothing
/// to offer or the user chose "never".
pub fn acceleration_prompt(settings: &Settings, gpu: &GpuInfo) -> Value {
    if gpu.is_nvidia() && !crate::provision::cuda_ready() && !settings.prompt_suppressed(CUDA_ADDON)
    {
        return json!({
            "show": true,
            "kind": CUDA_ADDON,
            "gpu": gpu.label(),
            "vendor": gpu.vendor,
            "vram_mb": gpu.vram_mb,
            "size_mb": CUDA_ADDON_MB,
        });
    }
    // Future backends (e.g. AMD/ROCm or Vulkan) plug in here as additional
    // `kind` branches using the same `prompt_flags` mechanism.
    json!({ "show": false })
}
