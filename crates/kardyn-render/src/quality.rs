//! Desktop native graphics quality presets, anti-aliasing, and internal resolution scaling.
//!
//! By default, desktop rendering uses [`QualityPreset::High`] (`4x` MSAA, `1.0x` render scale,
//! `2048` shadow maps, SSAO, contact shadows, and 2-pass HDR bloom), preserving prior behavior.
//! Explicit environment overrides [`QUALITY_ENV`], [`RENDER_SCALE_ENV`], and [`MSAA_ENV`] allow
//! opting into lower or higher quality settings without changing scene or simulation state.

use std::fmt;
use std::str::FromStr;

/// Environment variable selecting the base desktop quality preset (`low`, `medium`, `high`).
pub const QUALITY_ENV: &str = "KARDYN_QUALITY";

/// Environment variable overriding linear internal render resolution scale (`0.25` to `2.0`).
pub const RENDER_SCALE_ENV: &str = "KARDYN_RENDER_SCALE";

/// Environment variable overriding hardware MSAA (`1`/`off` or `4`/`4x`).
pub const MSAA_ENV: &str = "KARDYN_MSAA";

/// Minimum supported linear internal resolution scale.
pub const MIN_RENDER_SCALE: f32 = 0.25;

/// Maximum supported linear internal resolution scale.
pub const MAX_RENDER_SCALE: f32 = 2.0;

/// Maximum separable ping-pong bloom blur iterations allowed by [`QualitySettings::sanitized`].
///
/// Each iteration encodes two render passes (`bloom_blur_h` and `bloom_blur_v`). Capping at 8
/// keeps worst-case per-frame render passes (10 non-blur plus 16 blur = 26) within
/// [`crate::profiler::MAX_TIMESTAMPED_PASSES`] (32) and guards against runaway blur loops.
pub const MAX_BLOOM_BLUR_PASSES: u32 = 8;

/// Desktop native graphics quality preset.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum QualityPreset {
    Low,
    Medium,
    #[default]
    High,
}

impl QualityPreset {
    /// Canonical lowercase preset name used by [`QUALITY_ENV`].
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Low => "low",
            Self::Medium => "medium",
            Self::High => "high",
        }
    }

    /// Resolve the default [`QualitySettings`] for this preset.
    pub const fn settings(self) -> QualitySettings {
        QualitySettings::from_preset(self)
    }
}

impl fmt::Display for QualityPreset {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for QualityPreset {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "low" => Ok(Self::Low),
            "medium" => Ok(Self::Medium),
            "high" => Ok(Self::High),
            _ => Err("expected one of: low, medium, high".to_string()),
        }
    }
}

/// Hardware anti-aliasing mode for the native renderer.
///
/// Standard WebGPU device limits guarantee `1x` and `4x` multisampled attachments
/// across desktop Vulkan, Metal, and DX12 backends without extra device features.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Default)]
pub enum AntiAliasing {
    /// Disable hardware multisampling (`sample_count = 1`).
    Off,
    /// Enable 4x hardware multisample anti-aliasing (`sample_count = 4`).
    #[default]
    Msaa4x,
}

impl AntiAliasing {
    /// Numeric sample count passed to `wgpu` textures and pipelines.
    pub const fn sample_count(self) -> u32 {
        match self {
            Self::Off => 1,
            Self::Msaa4x => 4,
        }
    }

    /// Human-readable label (`1x` or `4x`).
    pub const fn as_str(self) -> &'static str {
        match self {
            Self::Off => "1x",
            Self::Msaa4x => "4x",
        }
    }
}

impl fmt::Display for AntiAliasing {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for AntiAliasing {
    type Err = String;

    fn from_str(s: &str) -> Result<Self, Self::Err> {
        match s.trim().to_ascii_lowercase().as_str() {
            "1" | "1x" | "off" | "none" | "0" | "false" => Ok(Self::Off),
            "4" | "4x" | "msaa4x" | "on" | "true" => Ok(Self::Msaa4x),
            _ => Err(
                "expected 1/off or 4/4x (standard desktop WebGPU supports 1x or 4x MSAA)"
                    .to_string(),
            ),
        }
    }
}

/// Resolved desktop native graphics quality configuration.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualitySettings {
    /// Base preset used to populate these settings.
    pub preset: QualityPreset,
    /// Hardware anti-aliasing sample count (`1x` or `4x`).
    pub anti_aliasing: AntiAliasing,
    /// Linear internal resolution scale in `[0.25, 2.0]`.
    pub render_scale: f32,
    /// Width and height in texels for each layer of the 3-layer shadow map array.
    pub shadow_map_size: u32,
    /// Allow scene-configured screen-space ambient occlusion to run.
    pub ssao: bool,
    /// Allow scene-configured screen-space contact shadows to run.
    pub contact_shadows: bool,
    /// Allow scene-configured HDR bloom extract and blur passes to run.
    pub bloom: bool,
    /// Number of separable ping-pong blur iterations when bloom is active (clamped to `0..=MAX_BLOOM_BLUR_PASSES`).
    pub bloom_blur_passes: u32,
}

impl Default for QualitySettings {
    fn default() -> Self {
        Self::from_preset(QualityPreset::High)
    }
}

impl QualitySettings {
    /// Build exact settings for a named desktop quality preset.
    pub const fn from_preset(preset: QualityPreset) -> Self {
        match preset {
            QualityPreset::Low => Self {
                preset,
                anti_aliasing: AntiAliasing::Off,
                render_scale: 0.5,
                shadow_map_size: 512,
                ssao: false,
                contact_shadows: false,
                bloom: false,
                bloom_blur_passes: 0,
            },
            QualityPreset::Medium => Self {
                preset,
                anti_aliasing: AntiAliasing::Off,
                render_scale: 0.75,
                shadow_map_size: 1024,
                ssao: true,
                contact_shadows: false,
                bloom: true,
                bloom_blur_passes: 1,
            },
            QualityPreset::High => Self {
                preset,
                anti_aliasing: AntiAliasing::Msaa4x,
                render_scale: 1.0,
                shadow_map_size: 2048,
                ssao: true,
                contact_shadows: true,
                bloom: true,
                bloom_blur_passes: 2,
            },
        }
    }

    /// Default settings used by `RenderCore::new` (preserves mobile targets and legacy defaults).
    pub(crate) const fn core_default() -> Self {
        if cfg!(any(target_os = "android", target_os = "ios")) {
            Self {
                preset: QualityPreset::High,
                anti_aliasing: AntiAliasing::Off,
                render_scale: 1.0,
                shadow_map_size: 1024,
                ssao: true,
                contact_shadows: true,
                bloom: true,
                bloom_blur_passes: 2,
            }
        } else {
            Self::from_preset(QualityPreset::High)
        }
    }

    /// Resolve desktop graphics settings from `KARDYN_QUALITY`, `KARDYN_RENDER_SCALE`,
    /// and `KARDYN_MSAA`. Invalid or clamped overrides log a diagnostic line to stderr.
    ///
    /// On Android and iOS targets, returns the mobile defaults unchanged.
    pub fn from_env() -> Self {
        if cfg!(any(target_os = "android", target_os = "ios")) {
            return Self::core_default();
        }
        let report = resolve_from_lookup(|name| std::env::var(name).ok());
        for warning in &report.warnings {
            eprintln!("[render] {warning}");
        }
        report.settings
    }

    /// Override the anti-aliasing mode.
    pub const fn with_anti_aliasing(mut self, anti_aliasing: AntiAliasing) -> Self {
        self.anti_aliasing = anti_aliasing;
        self
    }

    /// Override the linear internal resolution scale (clamped to `[0.25, 2.0]` when finite and positive).
    pub fn with_render_scale(mut self, render_scale: f32) -> Self {
        if render_scale.is_finite() && render_scale > 0.0 {
            self.render_scale = render_scale.clamp(MIN_RENDER_SCALE, MAX_RENDER_SCALE);
        }
        self
    }

    /// Numeric MSAA sample count (`1` or `4`).
    pub const fn sample_count(self) -> u32 {
        self.anti_aliasing.sample_count()
    }

    /// Clamp manually constructed fields into safe renderer bounds.
    pub fn sanitized(mut self) -> Self {
        if self.render_scale.is_finite() && self.render_scale > 0.0 {
            self.render_scale = self.render_scale.clamp(MIN_RENDER_SCALE, MAX_RENDER_SCALE);
        } else {
            self.render_scale = Self::from_preset(self.preset).render_scale;
        }
        self.shadow_map_size = self.shadow_map_size.clamp(256, 4096);
        if self.bloom {
            self.bloom_blur_passes = self.bloom_blur_passes.min(MAX_BLOOM_BLUR_PASSES);
        } else {
            self.bloom_blur_passes = 0;
        }
        self
    }

    /// Compute the internal render-target dimensions for a target output size and GPU texture limit.
    ///
    /// Returns `(target_width, target_height)` unchanged when `render_scale == 1.0` and within limits.
    /// Otherwise scales both axes by `render_scale`, preserves aspect ratio if clamped by
    /// `max_texture_dim`, and guarantees at least `1x1`.
    pub fn scaled_dimensions(
        self,
        target_width: u32,
        target_height: u32,
        max_texture_dim: u32,
    ) -> (u32, u32) {
        let max_dim = max_texture_dim.max(1);
        let w = target_width.max(1);
        let h = target_height.max(1);
        let scale = if self.render_scale.is_finite() && self.render_scale > 0.0 {
            self.render_scale.clamp(MIN_RENDER_SCALE, MAX_RENDER_SCALE)
        } else {
            1.0
        };
        if (scale - 1.0).abs() <= 1e-6 && w <= max_dim && h <= max_dim {
            return (w, h);
        }
        let raw_w = (w as f32 * scale).round().max(1.0);
        let raw_h = (h as f32 * scale).round().max(1.0);
        let limit = max_dim as f32;
        let fit = if raw_w > limit || raw_h > limit {
            (limit / raw_w).min(limit / raw_h)
        } else {
            1.0
        };
        let rw = ((raw_w * fit).floor() as u32).clamp(1, max_dim);
        let rh = ((raw_h * fit).floor() as u32).clamp(1, max_dim);
        (rw, rh)
    }

    /// Whether the internal render dimensions differ from the target output dimensions.
    pub fn needs_resample(
        self,
        target_width: u32,
        target_height: u32,
        max_texture_dim: u32,
    ) -> bool {
        self.scaled_dimensions(target_width, target_height, max_texture_dim)
            != (target_width.max(1), target_height.max(1))
    }
}

/// Result of resolving quality settings from environment variables.
#[derive(Debug, Clone, PartialEq)]
pub struct QualityEnvReport {
    pub settings: QualitySettings,
    pub warnings: Vec<String>,
}

/// Resolve desktop quality settings from an environment lookup function.
///
/// Precedence:
/// 1. Default to [`QualityPreset::High`] (matches existing desktop behavior).
/// 2. Apply `KARDYN_QUALITY` (`low`, `medium`, `high`) if set and non-empty.
/// 3. Apply `KARDYN_RENDER_SCALE` if set and non-empty (overrides the preset scale).
/// 4. Apply `KARDYN_MSAA` if set and non-empty (overrides the preset MSAA setting).
pub fn resolve_from_lookup<F>(mut get_var: F) -> QualityEnvReport
where
    F: FnMut(&str) -> Option<String>,
{
    let mut settings = QualitySettings::default();
    let mut warnings = Vec::new();

    if let Some(raw) = get_var(QUALITY_ENV)
        && !raw.trim().is_empty()
    {
        match QualityPreset::from_str(&raw) {
            Ok(preset) => settings = QualitySettings::from_preset(preset),
            Err(err) => warnings.push(format!("ignoring {QUALITY_ENV}={raw:?}: {err}")),
        }
    }

    if let Some(raw) = get_var(RENDER_SCALE_ENV)
        && !raw.trim().is_empty()
    {
        match raw.trim().parse::<f32>() {
            Ok(val) if val.is_finite() && val > 0.0 => {
                let clamped = val.clamp(MIN_RENDER_SCALE, MAX_RENDER_SCALE);
                if (clamped - val).abs() > 1e-6 {
                    warnings.push(format!(
                        "clamping {RENDER_SCALE_ENV}={val} to {clamped} (supported range {MIN_RENDER_SCALE}..={MAX_RENDER_SCALE})"
                    ));
                }
                settings.render_scale = clamped;
            }
            _ => warnings.push(format!(
                "ignoring {RENDER_SCALE_ENV}={raw:?}: expected a positive number in {MIN_RENDER_SCALE}..={MAX_RENDER_SCALE}"
            )),
        }
    }

    if let Some(raw) = get_var(MSAA_ENV)
        && !raw.trim().is_empty()
    {
        match AntiAliasing::from_str(&raw) {
            Ok(aa) => settings.anti_aliasing = aa,
            Err(err) => warnings.push(format!("ignoring {MSAA_ENV}={raw:?}: {err}")),
        }
    }

    QualityEnvReport {
        settings: settings.sanitized(),
        warnings,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashMap;

    fn resolve(pairs: &[(&str, &str)]) -> QualityEnvReport {
        let map: HashMap<&str, &str> = pairs.iter().copied().collect();
        resolve_from_lookup(|k| map.get(k).map(|v| (*v).to_string()))
    }

    #[test]
    fn default_matches_high_preset_and_legacy_desktop_behavior() {
        let report = resolve(&[]);
        assert!(report.warnings.is_empty());
        assert_eq!(report.settings, QualitySettings::default());
        assert_eq!(report.settings, QualityPreset::High.settings());
        assert_eq!(report.settings.preset, QualityPreset::High);
        assert_eq!(report.settings.anti_aliasing, AntiAliasing::Msaa4x);
        assert_eq!(report.settings.sample_count(), 4);
        assert_eq!(report.settings.render_scale, 1.0);
        assert_eq!(report.settings.shadow_map_size, 2048);
        assert!(report.settings.ssao);
        assert!(report.settings.contact_shadows);
        assert!(report.settings.bloom);
        assert_eq!(report.settings.bloom_blur_passes, 2);
    }

    #[test]
    fn presets_expose_expected_settings() {
        let low = QualitySettings::from_preset(QualityPreset::Low);
        assert_eq!(low.preset, QualityPreset::Low);
        assert_eq!(low.anti_aliasing, AntiAliasing::Off);
        assert_eq!(low.sample_count(), 1);
        assert_eq!(low.render_scale, 0.5);
        assert_eq!(low.shadow_map_size, 512);
        assert!(!low.ssao);
        assert!(!low.contact_shadows);
        assert!(!low.bloom);
        assert_eq!(low.bloom_blur_passes, 0);

        let med = QualitySettings::from_preset(QualityPreset::Medium);
        assert_eq!(med.preset, QualityPreset::Medium);
        assert_eq!(med.anti_aliasing, AntiAliasing::Off);
        assert_eq!(med.sample_count(), 1);
        assert_eq!(med.render_scale, 0.75);
        assert_eq!(med.shadow_map_size, 1024);
        assert!(med.ssao);
        assert!(!med.contact_shadows);
        assert!(med.bloom);
        assert_eq!(med.bloom_blur_passes, 1);
    }

    #[test]
    fn env_overrides_follow_precedence_and_preserve_legacy_msaa() {
        // Legacy KARDYN_MSAA=1 alone disables MSAA on top of High defaults.
        let legacy = resolve(&[(MSAA_ENV, "1")]);
        assert!(legacy.warnings.is_empty());
        assert_eq!(legacy.settings.preset, QualityPreset::High);
        assert_eq!(legacy.settings.anti_aliasing, AntiAliasing::Off);
        assert_eq!(legacy.settings.render_scale, 1.0);
        assert_eq!(legacy.settings.shadow_map_size, 2048);

        // Explicit scale and MSAA override the base preset values.
        let combo = resolve(&[
            (QUALITY_ENV, "LOW"),
            (RENDER_SCALE_ENV, "1.25"),
            (MSAA_ENV, "4x"),
        ]);
        assert!(combo.warnings.is_empty());
        assert_eq!(combo.settings.preset, QualityPreset::Low);
        assert_eq!(combo.settings.anti_aliasing, AntiAliasing::Msaa4x);
        assert_eq!(combo.settings.render_scale, 1.25);
        assert_eq!(combo.settings.shadow_map_size, 512);
        assert!(!combo.settings.ssao);
        assert!(!combo.settings.bloom);

        // Medium preset with explicit MSAA off aliases.
        for alias in ["1", "1x", "off", "none", "0", "false"] {
            let r = resolve(&[(QUALITY_ENV, "high"), (MSAA_ENV, alias)]);
            assert!(r.warnings.is_empty(), "alias {alias} should be valid");
            assert_eq!(r.settings.anti_aliasing, AntiAliasing::Off);
        }
        for alias in ["4", "4x", "msaa4x", "on", "true"] {
            let r = resolve(&[(QUALITY_ENV, "low"), (MSAA_ENV, alias)]);
            assert!(r.warnings.is_empty(), "alias {alias} should be valid");
            assert_eq!(r.settings.anti_aliasing, AntiAliasing::Msaa4x);
        }
    }

    #[test]
    fn invalid_and_out_of_range_env_values_warn_and_recover_safely() {
        let clamped_low = resolve(&[(RENDER_SCALE_ENV, "0.1")]);
        assert_eq!(clamped_low.settings.render_scale, MIN_RENDER_SCALE);
        assert_eq!(clamped_low.warnings.len(), 1);

        let clamped_high = resolve(&[(RENDER_SCALE_ENV, "3.5")]);
        assert_eq!(clamped_high.settings.render_scale, MAX_RENDER_SCALE);
        assert_eq!(clamped_high.warnings.len(), 1);

        let bad = resolve(&[
            (QUALITY_ENV, "ultra"),
            (RENDER_SCALE_ENV, "-2.0"),
            (MSAA_ENV, "2"),
        ]);
        assert_eq!(bad.settings, QualitySettings::default());
        assert_eq!(bad.warnings.len(), 3);

        let nan_scale = resolve(&[(QUALITY_ENV, "medium"), (RENDER_SCALE_ENV, "NaN")]);
        assert_eq!(nan_scale.settings, QualityPreset::Medium.settings());
        assert_eq!(nan_scale.warnings.len(), 1);

        let empty = resolve(&[
            (QUALITY_ENV, "   "),
            (RENDER_SCALE_ENV, ""),
            (MSAA_ENV, "\t"),
        ]);
        assert_eq!(empty.settings, QualitySettings::default());
        assert!(empty.warnings.is_empty());
    }

    #[test]
    fn scaled_dimensions_handles_downscale_supersample_and_texture_limits() {
        let high = QualityPreset::High.settings();
        assert_eq!(high.scaled_dimensions(1280, 720, 8192), (1280, 720));
        assert!(!high.needs_resample(1280, 720, 8192));

        let medium = QualityPreset::Medium.settings();
        assert_eq!(medium.scaled_dimensions(1280, 720, 8192), (960, 540));
        assert_eq!(medium.scaled_dimensions(640, 360, 8192), (480, 270));
        assert!(medium.needs_resample(1280, 720, 8192));

        let low = QualityPreset::Low.settings();
        assert_eq!(low.scaled_dimensions(1280, 720, 8192), (640, 360));
        assert_eq!(low.scaled_dimensions(1, 1, 8192), (1, 1));
        assert!(!low.needs_resample(1, 1, 8192));

        let super2x = high.with_render_scale(2.0);
        assert_eq!(super2x.scaled_dimensions(1280, 720, 8192), (2560, 1440));
        // When supersampling exceeds max_texture_dim, aspect ratio is preserved.
        assert_eq!(super2x.scaled_dimensions(4096, 2048, 4096), (4096, 2048));
        assert_eq!(super2x.scaled_dimensions(5120, 2880, 8192), (8192, 4608));
    }

    #[test]
    fn sanitized_guards_manually_constructed_settings() {
        let custom = QualitySettings {
            preset: QualityPreset::Medium,
            anti_aliasing: AntiAliasing::Msaa4x,
            render_scale: f32::NAN,
            shadow_map_size: 64,
            ssao: true,
            contact_shadows: false,
            bloom: false,
            bloom_blur_passes: 4,
        }
        .sanitized();
        assert_eq!(custom.render_scale, 0.75);
        assert_eq!(custom.shadow_map_size, 256);
        assert_eq!(custom.bloom_blur_passes, 0);

        // Supported presets and bounded manual blur counts remain unchanged.
        for preset in [
            QualityPreset::Low,
            QualityPreset::Medium,
            QualityPreset::High,
        ] {
            let s = QualitySettings::from_preset(preset);
            assert_eq!(s.sanitized(), s);
        }
        for passes in [0, 1, 2, 4, MAX_BLOOM_BLUR_PASSES] {
            let s = QualitySettings {
                bloom: true,
                bloom_blur_passes: passes,
                ..QualityPreset::High.settings()
            }
            .sanitized();
            assert_eq!(s.bloom_blur_passes, passes);
        }

        // Excessive manual bloom blur pass counts clamp to MAX_BLOOM_BLUR_PASSES.
        for excessive in [MAX_BLOOM_BLUR_PASSES + 1, 14, 64, u32::MAX] {
            let clamped = QualitySettings {
                bloom: true,
                bloom_blur_passes: excessive,
                ..QualityPreset::High.settings()
            }
            .sanitized();
            assert_eq!(clamped.bloom_blur_passes, MAX_BLOOM_BLUR_PASSES);
        }
    }

    fn test_scene(mode: kardyn_core::PhysicsMode, use_post: bool) -> kardyn_core::WorldSnapshot {
        use kardyn_core::{
            CameraDesc, EntityId, EntitySnapshot, HudItem, LightingDesc, PostProcessDesc,
            RenderPrimitive, TextAlign, WorldSnapshot,
        };
        let cam = CameraDesc {
            position: [0.0, 2.5, 6.5],
            target: [0.0, 0.6, 0.0],
            ..Default::default()
        };
        let box_entity = EntitySnapshot {
            npc: None,
            combat: None,
            id: EntityId::new(1, 1),
            name: "cube".into(),
            tags: vec![],
            position: [0.0, 0.6, 0.0],
            rotation: [0.0, 0.25, 0.0, 0.968],
            scale: [1.0; 3],
            linear_velocity: [0.0; 3],
            angular_velocity: [0.0; 3],
            heightfield: None,
            terrain: None,
            primitive: Some(RenderPrimitive::Box),
            color: [0.92, 0.48, 0.18, 1.0],
            render_size: [1.1, 1.1, 1.1],
            mesh_path: None,
            texture_path: None,
            normal_texture_path: None,
            metallic_roughness_texture_path: None,
            normal_scale: 1.0,
            emissive: if use_post { [2.2, 0.9, 0.2] } else { [0.0; 3] },
            uv_rect: [0.0, 0.0, 1.0, 1.0],
            metallic: 0.15,
            roughness: 0.45,
            camera_space: false,
            cast_shadow: true,
            alpha_mode: None,
            alpha_cutoff: 0.5,
            double_sided: false,
            animation: None,
        };
        WorldSnapshot {
            scene_name: "quality-internal".into(),
            font: None,
            mode,
            tick: 1,
            elapsed_secs: 0.016,
            background: [0.04, 0.06, 0.10, 1.0],
            camera: cam,
            lighting: LightingDesc::default(),
            post_process: if use_post {
                PostProcessDesc {
                    tonemap: true,
                    exposure: 1.0,
                    bloom_intensity: 0.75,
                    bloom_threshold: 0.85,
                    ssao_intensity: 1.0,
                    ssao_radius: 0.8,
                    contact_shadows: 0.5,
                    ..Default::default()
                }
            } else {
                PostProcessDesc::default()
            },
            point_lights: vec![],
            entities: vec![box_entity],
            tile_visuals: vec![],
            particles: vec![],
            trails: vec![],
            debug_lines: vec![],
            hud: vec![HudItem::Text {
                x: 0.04,
                y: 0.05,
                text: "HUD OK".into(),
                scale: 1.3,
                color: [0.15, 1.0, 0.25, 1.0],
                align: TextAlign::Left,
            }],
            collisions: vec![],
            audio_events: vec![],
            state: Default::default(),
            inventories: Default::default(),
            impacts: Default::default(),
            components: Default::default(),
            events: Default::default(),
            persistent_entities: Vec::new(),
            logs: vec![],
        }
    }

    #[test]
    fn gpu_presets_configure_shadow_maps_msaa_and_internal_target_sizes() {
        let snap = test_scene(kardyn_core::PhysicsMode::Mode3D, false);
        let cases = [
            (
                QualityPreset::High.settings(),
                4u32,
                2048u32,
                (320u32, 240u32),
                false,
            ),
            (QualityPreset::Medium.settings(), 1, 1024, (240, 180), true),
            (QualityPreset::Low.settings(), 1, 512, (160, 120), true),
            (
                QualityPreset::High.settings().with_render_scale(1.5),
                4,
                2048,
                (480, 360),
                true,
            ),
        ];

        for (settings, expected_samples, expected_shadow, expected_cached, expect_scaled_tex) in
            cases
        {
            let mut renderer = crate::HeadlessRenderer::with_quality(settings).unwrap();
            assert_eq!(renderer.sample_count(), expected_samples);
            assert_eq!(renderer.quality(), settings);
            assert_eq!(renderer.render_dimensions(320, 240), expected_cached);
            assert_eq!(
                renderer.core.shadow_array_view.texture().width(),
                expected_shadow
            );
            assert_eq!(
                renderer.core.shadow_array_view.texture().height(),
                expected_shadow
            );

            let pixels = renderer
                .render_to_rgba(&snap, &snap.camera, 320, 240, None)
                .unwrap();
            assert_eq!(pixels.len(), 320 * 240 * 4);
            assert_eq!(renderer.core.cached_size, expected_cached);
            assert_eq!(renderer.core.scaled_color_view.is_some(), expect_scaled_tex);
            assert_eq!(
                renderer.core.msaa_color_view.is_some(),
                expected_samples > 1
            );
            assert_eq!(renderer.core.hdr_msaa_view.is_some(), expected_samples > 1);
            let warm = pixels
                .as_chunks::<4>()
                .0
                .iter()
                .filter(|p| p[0] > 120 && p[0] > p[2].saturating_add(30))
                .count();
            assert!(
                warm > 200,
                "rendered cube should be visible for {settings:?}"
            );
        }
    }

    #[test]
    fn gpu_resize_and_tiny_target_transitions_succeed_with_scaling() {
        let mut renderer =
            crate::HeadlessRenderer::with_quality(QualityPreset::Low.settings()).unwrap();
        let ldr = test_scene(kardyn_core::PhysicsMode::Mode3D, false);
        let hdr = test_scene(kardyn_core::PhysicsMode::Mode3D, true);

        // Include 1x1 (!scaled) followed by 2x2 (scaled with identical 1x1 cached_size).
        for (idx, &(w, h)) in [(320u32, 240u32), (160, 120), (1, 1), (2, 2), (256, 192)]
            .iter()
            .enumerate()
        {
            let scene = if idx % 2 == 0 { &ldr } else { &hdr };
            let px = renderer
                .render_to_rgba(scene, &scene.camera, w, h, None)
                .unwrap();
            assert_eq!(px.len(), (w * h * 4) as usize);
        }
        assert_eq!(renderer.core.cached_size, (128, 96));
    }

    #[test]
    fn gpu_window_swapchain_format_supports_scaled_hdr_and_ldr_resampling() {
        let mut desc = crate::native_instance_descriptor();
        if cfg!(target_os = "linux") {
            desc.flags.insert(wgpu::InstanceFlags::DISCARD_HAL_LABELS);
        }
        let instance = wgpu::Instance::new(desc);
        let adapter = pollster::block_on(crate::request_best_adapter(&instance, None)).unwrap();
        let (device, queue) = pollster::block_on(adapter.request_device(&wgpu::DeviceDescriptor {
            required_features: adapter.features() & wgpu::Features::TEXTURE_COMPRESSION_BC,
            label: Some("kardyn-quality-bgra-test"),
            ..Default::default()
        }))
        .unwrap();

        let format = wgpu::TextureFormat::Bgra8UnormSrgb;
        let width = 240u32;
        let height = 160u32;
        let target = device.create_texture(&wgpu::TextureDescriptor {
            label: Some("kardyn-bgra-target"),
            size: wgpu::Extent3d {
                width,
                height,
                depth_or_array_layers: 1,
            },
            mip_level_count: 1,
            sample_count: 1,
            dimension: wgpu::TextureDimension::D2,
            format,
            usage: wgpu::TextureUsages::RENDER_ATTACHMENT | wgpu::TextureUsages::COPY_SRC,
            view_formats: &[],
            texture_binding_view_dimension: None,
        });
        let target_view = target.create_view(&wgpu::TextureViewDescriptor::default());
        let align = wgpu::COPY_BYTES_PER_ROW_ALIGNMENT;
        let padded_bpr = (width * 4).div_ceil(align) * align;
        let readback = device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("kardyn-bgra-readback"),
            size: u64::from(padded_bpr * height),
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });

        let ldr = test_scene(kardyn_core::PhysicsMode::Mode3D, false);
        let hdr = test_scene(kardyn_core::PhysicsMode::Mode3D, true);

        for settings in [
            QualityPreset::Low.settings(),
            QualityPreset::Medium
                .settings()
                .with_anti_aliasing(AntiAliasing::Msaa4x),
            QualityPreset::High.settings().with_render_scale(1.5),
        ] {
            let mut core =
                crate::RenderCore::with_quality(device.clone(), queue.clone(), format, settings);
            for snap in [&ldr, &hdr] {
                let mut encoder = device.create_command_encoder(&Default::default());
                core.render_into_view(
                    &mut encoder,
                    &target_view,
                    width,
                    height,
                    snap,
                    &snap.camera,
                    None,
                )
                .unwrap();
                encoder.copy_texture_to_buffer(
                    wgpu::TexelCopyTextureInfo {
                        texture: &target,
                        mip_level: 0,
                        origin: wgpu::Origin3d::ZERO,
                        aspect: wgpu::TextureAspect::All,
                    },
                    wgpu::TexelCopyBufferInfo {
                        buffer: &readback,
                        layout: wgpu::TexelCopyBufferLayout {
                            offset: 0,
                            bytes_per_row: Some(padded_bpr),
                            rows_per_image: Some(height),
                        },
                    },
                    wgpu::Extent3d {
                        width,
                        height,
                        depth_or_array_layers: 1,
                    },
                );
                queue.submit(Some(encoder.finish()));

                let slice = readback.slice(..);
                let (tx, rx) = std::sync::mpsc::channel();
                slice.map_async(wgpu::MapMode::Read, move |res| {
                    let _ = tx.send(res);
                });
                device.poll(wgpu::PollType::wait_indefinitely()).unwrap();
                rx.recv().unwrap().unwrap();
                let mapped = slice.get_mapped_range().unwrap();
                let mut green_hud = 0usize;
                for row in 0..height as usize {
                    let start = row * padded_bpr as usize;
                    let row_bytes = &mapped[start..start + (width * 4) as usize];
                    for px in row_bytes.as_chunks::<4>().0 {
                        // BGRA layout: channel 1 is green, channel 2 is red.
                        if px[1] > 180 && px[2] < 100 && px[0] < 110 {
                            green_hud += 1;
                        }
                    }
                }
                drop(mapped);
                readback.unmap();
                assert!(
                    green_hud > 25,
                    "BGRA target should preserve crisp green HUD for {settings:?}, got {green_hud}"
                );
            }
        }
    }
}
