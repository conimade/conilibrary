//! Adaptive quality tiers and idle render throttling.
//!
//! The 3D library exposes three user-selectable quality tiers. Each tier maps
//! to a small, deterministic profile (resolution scale, MSAA sample count,
//! spine texture atlas edge length and frame pacing) so switching tiers never
//! depends on scene contents:
//!
//! | tier        | render scale | MSAA | atlas | active fps | idle fps |
//! |-------------|--------------|------|-------|------------|----------|
//! | `Ultra`     | 1.0x         | 4x   | 2048  | 60         | 10       |
//! | `Balanced`  | 1.0x         | 2x   | 2048  | 60         | 10       |
//! | `PowerSaver`| 0.75x        | off  | 1024  | 60         | 10       |
//!
//! [`AdaptiveQuality`] additionally tracks user/camera/page activity. When
//! the camera is still and the reader is not dragging or flipping pages for
//! [`DEFAULT_IDLE_TIMEOUT`], the render loop is paced at [`IDLE_FPS`] (10 fps)
//! instead of the active rate, which cuts GPU submission and thermal load
//! without ever tearing down the swapchain (so switching back is instant and
//! never flashes a black frame).

use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

/// Active frame-rate target while the scene or reader is animating.
pub const ACTIVE_FPS: u32 = 60;
/// Idle frame-rate target when the camera/reader is static.
pub const IDLE_FPS: u32 = 10;
/// Quiet period after the last activity before idle throttling kicks in.
pub const DEFAULT_IDLE_TIMEOUT: Duration = Duration::from_millis(800);

/// Editor / default spine atlas edge length used by the full-quality tiers.
pub const DEFAULT_ATLAS_SIZE: u32 = 2048;
/// Reduced spine atlas edge length used by the power-saving tier.
pub const POWER_SAVER_ATLAS_SIZE: u32 = 1024;

/// Render scale for `Ultra` and `Balanced`. Kept at native resolution; the
/// tiers differ in anti-aliasing quality rather than sharpness.
pub const FULL_RENDER_SCALE: f32 = 1.0;
/// Render scale for `PowerSaver`: 0.75x of the logical surface size.
pub const POWER_SAVER_RENDER_SCALE: f32 = 0.75;

/// One of the three contract quality tiers.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize, Default)]
#[serde(rename_all = "SCREAMING_SNAKE_CASE")]
pub enum QualityTier {
    /// 极致档: native resolution + 4x MSAA.
    Ultra,
    /// 均衡档: native resolution + 2x MSAA.
    #[default]
    Balanced,
    /// 省电兼容档: 0.75x resolution, MSAA disabled, 1024 atlas.
    PowerSaver,
}

impl QualityTier {
    /// Stable machine-readable name used by commands, logs and serde.
    pub fn slug(self) -> &'static str {
        match self {
            Self::Ultra => "ULTRA",
            Self::Balanced => "BALANCED",
            Self::PowerSaver => "POWER_SAVER",
        }
    }

    /// Short human-readable Chinese label for settings UIs.
    pub fn label(self) -> &'static str {
        match self {
            Self::Ultra => "极致",
            Self::Balanced => "均衡",
            Self::PowerSaver => "省电兼容",
        }
    }

    /// Parses [`QualityTier::slug`] (case-insensitive, accepts `-` and spaces
    /// as underscore aliases). Returns `None` for unknown values.
    pub fn from_slug(raw: &str) -> Option<Self> {
        let normalized = raw.trim().to_ascii_uppercase().replace(['-', ' '], "_");
        match normalized.as_str() {
            "ULTRA" | "EXTREME" | "HIGH" => Some(Self::Ultra),
            "BALANCED" | "MEDIUM" | "DEFAULT" => Some(Self::Balanced),
            "POWER_SAVER" | "POWERSAVER" | "LOW" | "SAVER" => Some(Self::PowerSaver),
            _ => None,
        }
    }

    /// All tiers in descending quality order.
    pub fn all() -> [Self; 3] {
        [Self::Ultra, Self::Balanced, Self::PowerSaver]
    }
}

/// Concrete GPU/pacing parameters for one quality tier.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct QualityProfile {
    pub tier: QualityTier,
    /// Multiplier applied to the logical surface width/height.
    pub render_scale: f32,
    /// Multisample count: 4, 2 or 1 (MSAA disabled).
    pub msaa_samples: u32,
    /// Spine text atlas edge length in pixels.
    pub atlas_size: u32,
    /// Frame-rate target while active (dragging / animating / tapping).
    pub active_fps: u32,
    /// Frame-rate target while idle.
    pub idle_fps: u32,
}

impl QualityProfile {
    /// Returns the fixed profile for `tier`.
    pub fn for_tier(tier: QualityTier) -> Self {
        match tier {
            QualityTier::Ultra => Self {
                tier,
                render_scale: FULL_RENDER_SCALE,
                msaa_samples: 4,
                atlas_size: DEFAULT_ATLAS_SIZE,
                active_fps: ACTIVE_FPS,
                idle_fps: IDLE_FPS,
            },
            QualityTier::Balanced => Self {
                tier,
                render_scale: FULL_RENDER_SCALE,
                msaa_samples: 2,
                atlas_size: DEFAULT_ATLAS_SIZE,
                active_fps: ACTIVE_FPS,
                idle_fps: IDLE_FPS,
            },
            QualityTier::PowerSaver => Self {
                tier,
                render_scale: POWER_SAVER_RENDER_SCALE,
                msaa_samples: 1,
                atlas_size: POWER_SAVER_ATLAS_SIZE,
                active_fps: ACTIVE_FPS,
                idle_fps: IDLE_FPS,
            },
        }
    }

    /// True when multisampled anti-aliasing is enabled for this tier.
    pub fn msaa_enabled(&self) -> bool {
        self.msaa_samples > 1
    }

    /// Scales a logical viewport size into the render target extent. Never
    /// returns zero dimensions; the scale is clamped to `(0, 1]` so a corrupt
    /// profile can never allocate an oversized swapchain.
    pub fn render_extent(&self, width: u32, height: u32) -> (u32, u32) {
        let width = width.max(1);
        let height = height.max(1);
        let scale = if self.render_scale.is_finite() {
            self.render_scale.clamp(0.25, 1.0)
        } else {
            1.0
        };
        let scaled_w = ((width as f32) * scale).round().max(1.0) as u32;
        let scaled_h = ((height as f32) * scale).round().max(1.0) as u32;
        (scaled_w, scaled_h)
    }

    /// Applies this profile's atlas edge length to an atlas configuration.
    pub fn apply_to_atlas_config(&self, config: &mut crate::atlas::SpineAtlasConfig) {
        config.atlas_size = self.atlas_size;
    }
}

/// Picks the highest sample count the adapter supports that does not exceed
/// `requested`, falling back to 1 (no MSAA). `requested` is clamped to valid
/// wgpu sample counts.
pub fn effective_sample_count(requested: u32, supports: impl Fn(u32) -> bool) -> u32 {
    let requested = match requested {
        4.. => 4,
        2..=3 => 2,
        _ => 1,
    };
    for count in [requested, 2, 1] {
        if count <= requested && supports(count) {
            return count;
        }
    }
    1
}

/// Describes what must be rebuilt when changing tiers. Resolution changes
/// only reconfigure the swapchain (no surface detach, so no black screen);
/// MSAA changes also rebuild the render pipeline.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct QualityChange {
    pub previous: QualityTier,
    pub current: QualityTier,
    /// True when the tier itself changed.
    pub changed: bool,
    /// True when the swapchain extent multiplier changed.
    pub resolution_changed: bool,
    /// True when the MSAA sample count changed.
    pub msaa_changed: bool,
    /// True when the text atlas edge length changed.
    pub atlas_size_changed: bool,
    /// True when color/depth attachments need to be recreated (either
    /// resolution or MSAA changed).
    pub render_targets_changed: bool,
    /// True when the L1 pipeline must be rebuilt for a new sample count.
    pub pipeline_rebuild_required: bool,
    /// True when the surface configuration must be re-applied in place.
    pub surface_reconfigure_required: bool,
}

impl QualityChange {
    fn between(previous: QualityProfile, current: QualityProfile) -> Self {
        let resolution_changed = (previous.render_scale - current.render_scale).abs() > f32::EPSILON;
        let msaa_changed = previous.msaa_samples != current.msaa_samples;
        let atlas_size_changed = previous.atlas_size != current.atlas_size;
        let render_targets_changed = resolution_changed || msaa_changed;
        Self {
            previous: previous.tier,
            current: current.tier,
            changed: previous != current,
            resolution_changed,
            msaa_changed,
            atlas_size_changed,
            render_targets_changed,
            pipeline_rebuild_required: msaa_changed,
            surface_reconfigure_required: resolution_changed,
        }
    }
}

/// Tracks tier selection plus interaction state for idle throttling.
#[derive(Debug, Clone)]
pub struct AdaptiveQuality {
    profile: QualityProfile,
    idle_timeout: Duration,
    last_activity: Instant,
    camera_moving: bool,
    page_dragging: bool,
}

impl Default for AdaptiveQuality {
    fn default() -> Self {
        Self::new(QualityTier::default())
    }
}

impl AdaptiveQuality {
    /// Creates a controller for `tier` using [`DEFAULT_IDLE_TIMEOUT`].
    pub fn new(tier: QualityTier) -> Self {
        Self::with_idle_timeout(tier, DEFAULT_IDLE_TIMEOUT)
    }

    /// Creates a controller with a custom idle timeout (useful for tests and
    /// battery-saver tuning).
    pub fn with_idle_timeout(tier: QualityTier, idle_timeout: Duration) -> Self {
        Self {
            profile: QualityProfile::for_tier(tier),
            idle_timeout,
            last_activity: Instant::now(),
            camera_moving: false,
            page_dragging: false,
        }
    }

    /// Re-anchors the activity clock at `now` (for tests / deterministic
    /// startup). Does not change the active/idle derivation.
    pub fn reset_activity_clock(&mut self, now: Instant) {
        self.last_activity = now;
    }

    pub fn tier(&self) -> QualityTier {
        self.profile.tier
    }

    pub fn profile(&self) -> QualityProfile {
        self.profile
    }

    pub fn idle_timeout(&self) -> Duration {
        self.idle_timeout
    }

    /// Switches tier. Purely updates the profile; callers inspect the returned
    /// [`QualityChange`] to reconfigure swapchain/pipeline/atlas in place.
    pub fn set_tier(&mut self, tier: QualityTier) -> QualityChange {
        let previous = self.profile;
        let current = QualityProfile::for_tier(tier);
        self.profile = current;
        QualityChange::between(previous, current)
    }

    /// Marks a discrete interaction (tap, pinch, command, mode switch).
    /// Returns true when the controller woke from an idle-throttled state so
    /// the render loop can render immediately instead of waiting out the idle
    /// frame interval.
    pub fn notify_activity(&mut self, now: Instant) -> bool {
        let was_idle = self.is_idle(now);
        self.last_activity = now;
        was_idle
    }

    /// True while a continuous camera drag/pinch gesture is in progress.
    pub fn set_camera_moving(&mut self, moving: bool, now: Instant) {
        self.camera_moving = moving;
        self.last_activity = now;
    }

    /// True while the reader page is being dragged / flipped. While dragging
    /// the scene stays at the active frame rate even if the camera is static.
    pub fn set_page_dragging(&mut self, dragging: bool, now: Instant) {
        self.page_dragging = dragging;
        self.last_activity = now;
    }

    /// Convenience for a reader page flip animation tick.
    pub fn notify_page_flip(&mut self, now: Instant) -> bool {
        self.notify_activity(now)
    }

    /// A scene is idle only when neither a camera gesture nor a page drag is
    /// active and `idle_timeout` has elapsed since the last activity.
    pub fn is_idle(&self, now: Instant) -> bool {
        if self.camera_moving || self.page_dragging {
            return false;
        }
        now.saturating_duration_since(self.last_activity) >= self.idle_timeout
    }

    /// Target frames per second at `now`: 10 fps while idle, 60 fps active.
    pub fn target_fps(&self, now: Instant) -> u32 {
        if self.is_idle(now) {
            self.profile.idle_fps
        } else {
            self.profile.active_fps
        }
    }

    /// Frame interval derived from [`AdaptiveQuality::target_fps`].
    pub fn frame_interval(&self, now: Instant) -> Duration {
        frame_interval_for_fps(self.target_fps(now))
    }

    /// True when `last_frame` is old enough for the current pacing budget.
    pub fn should_render(&self, now: Instant, last_frame: Instant) -> bool {
        now.saturating_duration_since(last_frame) >= self.frame_interval(now)
    }
}

/// Converts a target FPS to a frame interval, clamping to `1..=240` fps.
pub fn frame_interval_for_fps(fps: u32) -> Duration {
    let fps = fps.clamp(1, 240);
    Duration::from_nanos(1_000_000_000 / u64::from(fps))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn three_tiers_have_contract_profiles() {
        let ultra = QualityProfile::for_tier(QualityTier::Ultra);
        assert_eq!(ultra.render_scale, 1.0);
        assert_eq!(ultra.msaa_samples, 4);
        assert_eq!(ultra.atlas_size, 2048);
        assert!(ultra.msaa_enabled());

        let balanced = QualityProfile::for_tier(QualityTier::Balanced);
        assert_eq!(balanced.render_scale, 1.0);
        assert_eq!(balanced.msaa_samples, 2);
        assert_eq!(balanced.atlas_size, 2048);
        assert!(balanced.msaa_enabled());

        let saver = QualityProfile::for_tier(QualityTier::PowerSaver);
        assert!((saver.render_scale - 0.75).abs() < f32::EPSILON);
        assert_eq!(saver.msaa_samples, 1);
        assert_eq!(saver.atlas_size, 1024);
        assert!(!saver.msaa_enabled());

        for tier in QualityTier::all() {
            let profile = QualityProfile::for_tier(tier);
            assert_eq!(profile.tier, tier);
            assert_eq!(profile.active_fps, 60);
            assert_eq!(profile.idle_fps, 10);
        }
        assert_eq!(QualityTier::default(), QualityTier::Balanced);
        assert_eq!(QualityTier::Ultra.label(), "极致");
        assert_eq!(QualityTier::Balanced.label(), "均衡");
        assert_eq!(QualityTier::PowerSaver.label(), "省电兼容");
    }

    #[test]
    fn tier_slugs_round_trip_and_accept_aliases() {
        for tier in QualityTier::all() {
            let slug = tier.slug();
            assert_eq!(QualityTier::from_slug(slug), Some(tier));
            assert_eq!(QualityTier::from_slug(&slug.to_lowercase()), Some(tier));
        }
        assert_eq!(QualityTier::from_slug("power-saver"), Some(QualityTier::PowerSaver));
        assert_eq!(QualityTier::from_slug("medium"), Some(QualityTier::Balanced));
        assert_eq!(QualityTier::from_slug("extreme"), Some(QualityTier::Ultra));
        assert_eq!(QualityTier::from_slug("ultra-high"), None);
        assert_eq!(QualityTier::from_slug(""), None);

        let encoded = serde_json::to_string(&QualityTier::PowerSaver).unwrap();
        assert_eq!(encoded, "\"POWER_SAVER\"");
        let decoded: QualityTier = serde_json::from_str(&encoded).unwrap();
        assert_eq!(decoded, QualityTier::PowerSaver);
    }

    #[test]
    fn render_scale_computes_scaled_extent_with_safe_minimum() {
        let saver = QualityProfile::for_tier(QualityTier::PowerSaver);
        assert_eq!(saver.render_extent(2400, 1080), (1800, 810));
        assert_eq!(saver.render_extent(1080, 2400), (810, 1800));
        assert_eq!(saver.render_extent(0, 0), (1, 1));
        assert_eq!(saver.render_extent(1, 1), (1, 1));

        let balanced = QualityProfile::for_tier(QualityTier::Balanced);
        assert_eq!(balanced.render_extent(2340, 1080), (2340, 1080));

        let mut weird = balanced;
        weird.render_scale = 4.0;
        assert_eq!(weird.render_extent(100, 50), (100, 50));
        weird.render_scale = f32::NAN;
        assert_eq!(weird.render_extent(100, 50), (100, 50));
        weird.render_scale = 0.0;
        assert_eq!(weird.render_extent(100, 50), (25, 13));
    }

    #[test]
    fn effective_sample_count_falls_back_when_unsupported() {
        assert_eq!(effective_sample_count(4, |_| true), 4);
        assert_eq!(effective_sample_count(2, |_| true), 2);
        assert_eq!(effective_sample_count(1, |_| true), 1);
        // 4x unsupported -> falls back to 2x.
        assert_eq!(effective_sample_count(4, |count| count <= 2), 2);
        // Only 1x supported -> MSAA off.
        assert_eq!(effective_sample_count(4, |count| count == 1), 1);
        assert_eq!(effective_sample_count(3, |count| count <= 2), 2);
        assert_eq!(effective_sample_count(8, |_| true), 4);
    }

    #[test]
    fn switching_tiers_reports_incremental_rebuild_flags() {
        let mut quality = AdaptiveQuality::new(QualityTier::Ultra);

        let same = quality.set_tier(QualityTier::Ultra);
        assert!(!same.changed);
        assert!(!same.resolution_changed);
        assert!(!same.msaa_changed);
        assert!(!same.atlas_size_changed);
        assert!(!same.render_targets_changed);
        assert!(!same.pipeline_rebuild_required);
        assert!(!same.surface_reconfigure_required);

        // Ultra -> Balanced: same resolution/atlas, only MSAA changes.
        let to_balanced = quality.set_tier(QualityTier::Balanced);
        assert!(to_balanced.changed);
        assert_eq!(to_balanced.previous, QualityTier::Ultra);
        assert_eq!(to_balanced.current, QualityTier::Balanced);
        assert!(!to_balanced.resolution_changed);
        assert!(to_balanced.msaa_changed);
        assert!(!to_balanced.atlas_size_changed);
        assert!(to_balanced.render_targets_changed);
        assert!(to_balanced.pipeline_rebuild_required);
        assert!(!to_balanced.surface_reconfigure_required);
        assert_eq!(quality.profile().msaa_samples, 2);

        // Balanced -> PowerSaver: resolution + MSAA + atlas all change.
        let to_saver = quality.set_tier(QualityTier::PowerSaver);
        assert!(to_saver.resolution_changed);
        assert!(to_saver.msaa_changed);
        assert!(to_saver.atlas_size_changed);
        assert!(to_saver.render_targets_changed);
        assert!(to_saver.pipeline_rebuild_required);
        assert!(to_saver.surface_reconfigure_required);
        assert_eq!(quality.profile().atlas_size, 1024);

        // PowerSaver -> Balanced: resolution reconfigured in place.
        let to_balanced = quality.set_tier(QualityTier::Balanced);
        assert!(to_balanced.resolution_changed);
        assert!(to_balanced.msaa_changed);
        assert!(to_balanced.atlas_size_changed);
        assert!(to_balanced.surface_reconfigure_required);
    }

    #[test]
    fn atlas_config_helper_applies_tier_limit() {
        let mut config = crate::atlas::SpineAtlasConfig::default();
        assert_eq!(config.atlas_size, 2048);
        QualityProfile::for_tier(QualityTier::PowerSaver).apply_to_atlas_config(&mut config);
        assert_eq!(config.atlas_size, 1024);
        assert!(config.validate().is_ok());
        QualityProfile::for_tier(QualityTier::Ultra).apply_to_atlas_config(&mut config);
        assert_eq!(config.atlas_size, 2048);
    }

    #[test]
    fn idle_throttles_to_10fps_and_activity_restores_60fps() {
        let start = Instant::now();
        let mut quality =
            AdaptiveQuality::with_idle_timeout(QualityTier::Ultra, Duration::from_millis(500));
        quality.reset_activity_clock(start);

        // Active immediately after startup.
        assert!(!quality.is_idle(start));
        assert_eq!(quality.target_fps(start), 60);
        assert_eq!(quality.frame_interval(start), Duration::from_nanos(1_000_000_000 / 60));

        // Still active just before the timeout.
        let almost = start + Duration::from_millis(499);
        assert!(!quality.is_idle(almost));
        assert_eq!(quality.target_fps(almost), 60);

        // At/after timeout the loop drops to 10 fps (6x fewer frames).
        let idle_at = start + Duration::from_millis(500);
        assert!(quality.is_idle(idle_at));
        assert_eq!(quality.target_fps(idle_at), 10);
        assert_eq!(quality.frame_interval(idle_at), Duration::from_millis(100));
        assert_eq!(quality.profile().active_fps / quality.target_fps(idle_at), 6);

        // Frame pacing enforces the idle budget.
        let last = idle_at;
        assert!(!quality.should_render(last + Duration::from_millis(99), last));
        assert!(quality.should_render(last + Duration::from_millis(100), last));

        // Any interaction wakes it immediately and reports the wake-up.
        let wake_at = idle_at + Duration::from_millis(250);
        assert!(quality.notify_activity(wake_at));
        assert!(!quality.is_idle(wake_at));
        assert_eq!(quality.target_fps(wake_at), 60);

        // Activity resets the quiet-period window.
        let later = wake_at + Duration::from_millis(400);
        assert!(!quality.is_idle(later));
        let quiet = wake_at + Duration::from_millis(500);
        assert!(quality.is_idle(quiet));
    }

    #[test]
    fn dragging_camera_or_reader_page_prevents_idle_throttle() {
        let start = Instant::now();
        let mut quality =
            AdaptiveQuality::with_idle_timeout(QualityTier::Balanced, Duration::from_millis(200));
        quality.reset_activity_clock(start);

        quality.set_camera_moving(true, start);
        let far = start + Duration::from_secs(5);
        // Camera drag stays active no matter how long it lasts.
        assert!(!quality.is_idle(far));
        assert_eq!(quality.target_fps(far), 60);

        // Releasing the drag starts the idle countdown from release time.
        let released = far;
        quality.set_camera_moving(false, released);
        assert!(!quality.is_idle(released + Duration::from_millis(199)));
        assert!(quality.is_idle(released + Duration::from_millis(200)));

        // Reader page drag keeps the renderer active while flipping.
        let flip_start = released + Duration::from_secs(1);
        quality.set_page_dragging(true, flip_start);
        assert!(!quality.is_idle(flip_start + Duration::from_secs(1)));
        assert_eq!(quality.target_fps(flip_start + Duration::from_secs(1)), 60);

        // Page flip animation ticks also refresh the activity clock and can
        // wake the loop when a flip starts after a quiet period.
        let tick = flip_start + Duration::from_secs(2);
        quality.set_page_dragging(false, tick);
        let quiet = tick + Duration::from_millis(250);
        assert!(quality.is_idle(quiet));
        assert!(quality.notify_page_flip(quiet));
        assert!(!quality.is_idle(quiet + Duration::from_millis(100)));
        assert!(quality.is_idle(quiet + Duration::from_millis(200)));
    }

    #[test]
    fn power_saver_profile_also_uses_idle_throttle() {
        let start = Instant::now();
        let mut quality = AdaptiveQuality::with_idle_timeout(
            QualityTier::PowerSaver,
            Duration::from_millis(300),
        );
        quality.reset_activity_clock(start);
        assert_eq!(quality.profile().render_scale, 0.75);
        assert_eq!(quality.target_fps(start), 60);
        let idle = start + Duration::from_millis(300);
        assert!(quality.is_idle(idle));
        assert_eq!(quality.target_fps(idle), 10);
        assert_eq!(quality.frame_interval(idle), Duration::from_millis(100));
    }

    #[test]
    fn fps_to_interval_clamps_extremes() {
        assert_eq!(frame_interval_for_fps(10), Duration::from_millis(100));
        assert_eq!(
            frame_interval_for_fps(60),
            Duration::from_nanos(1_000_000_000 / 60)
        );
        assert_eq!(frame_interval_for_fps(0), Duration::from_secs(1));
        assert_eq!(frame_interval_for_fps(u32::MAX), Duration::from_nanos(1_000_000_000 / 240));
    }
}
