//! **Zirv3D v2.0** — AAA Hardware-Accelerated & iGPU-Optimized 3D Graphics Stack (`#![no_std]`).
//!
//! Built directly on ZirvOS VMOs, x86_64 SSE2 128-bit SIMD, PAT Write-Combining, VirtIO-GPU/VirGL 3D,
//! and **ZirvFlux**:
//! - Hardware SSE2 math (`sqrtss`, `rsqrtss`, 4-wide `Mat4` transforms) & 4-pixel-wide Z-buffered SIMD spans.
//! - Cook-Torrance Microfacet **PBR** (metallic/roughness/Fresnel sky reflection) + **8 Dynamic Point Lights**.
//! - **16x16 Hierarchical Early-Z (`Hi-Z`)** tile occlusion pyramid & **6-plane Frustum + Distance LOD** culling.
//! - Compact L2-cache-resident **Mipmapped Procedural Texture Atlas** (~176 KiB VMO) with 16px perspective-subdivided rasterization.
//! - **Adaptive Dynamic Resolution Scaling (Auto-DRS)** + **ZirvUpscale (FSR-style Edge-Directed CAS)** +
//!   **1/4-Res Selective HDR Bloom** + **ACES Filmic Tone Mapping**.
//! - Retained-mode VMO **GPU Command Buffer (`GpuCmdBuffer`)** with VirtIO-GPU VirGL 3D hardware offload.

#![no_std]

pub mod cmd;
pub mod math;
pub mod mesh;
pub mod pbr;
pub mod pipeline;
pub mod postfx;
pub mod scene;
pub mod simd;
pub mod texture;

pub use cmd::{GpuCmdBuffer, InstanceData, LodLevel, Vertex};
pub use math::{cos_f32, sin_f32, sqrt_f32, tan_f32, Mat4, Vec2, Vec3, Vec4, PI, TAU};
pub use pipeline::Zirv3D;
pub use scene::{
    Camera, Frustum, LightRig, Material, PointLight, QualityPreset, RenderStats, ShaderMode,
};
pub use simd::{cpu_accel_tier_label, set_cpu_caps_flags};
pub use texture::TexId;
