//! Cross-platform capture environment & sandbox detection with user guidance.
//!
//! StageCut degrades gracefully in restricted/sandboxed environments (e.g. WARP
//! software D3D11, cached GDI fallback, or constant-frame-rate hold frames),
//! while surfacing clear guidance recommending native, unsandboxed desktop
//! capture for full framerate and visual fidelity.

use serde::Serialize;

#[derive(Debug, Clone, Serialize, PartialEq)]
pub struct CaptureEnvironment {
    pub platform: &'static str,
    pub sandboxed: bool,
    pub headless: bool,
    pub recommended_mode: &'static str,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub display_refresh_hz: Option<f64>,
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub restrictions: Vec<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub guidance: Option<String>,
}

/// Probe the current host environment for sandbox, container, headless, or
/// graphics restrictions relevant to live screen/window recording.
pub fn detect_capture_environment() -> CaptureEnvironment {
    let mut restrictions = Vec::new();
    let mut sandboxed = false;
    let mut headless = false;
    let mut display_refresh_hz = None;

    detect_common_env(&mut sandboxed, &mut restrictions);

    #[cfg(windows)]
    detect_windows_env(
        &mut sandboxed,
        &mut headless,
        &mut display_refresh_hz,
        &mut restrictions,
    );

    #[cfg(target_os = "macos")]
    detect_macos_env(&mut sandboxed, &mut headless, &mut restrictions);

    #[cfg(target_os = "linux")]
    detect_linux_env(&mut sandboxed, &mut headless, &mut restrictions);

    let mut report =
        build_environment_report(current_platform(), sandboxed, headless, restrictions);
    report.display_refresh_hz = display_refresh_hz;
    report
}

fn current_platform() -> &'static str {
    if cfg!(windows) {
        "windows"
    } else if cfg!(target_os = "macos") {
        "macos"
    } else if cfg!(target_os = "linux") {
        "linux"
    } else {
        "unknown"
    }
}

fn env_is_truthy(name: &str) -> bool {
    std::env::var(name)
        .map(|v| {
            let trimmed = v.trim();
            !trimmed.is_empty()
                && !trimmed.eq_ignore_ascii_case("0")
                && !trimmed.eq_ignore_ascii_case("false")
                && !trimmed.eq_ignore_ascii_case("off")
        })
        .unwrap_or(false)
}

fn detect_common_env(sandboxed: &mut bool, restrictions: &mut Vec<String>) {
    if env_is_truthy("CODEX_SANDBOX")
        || env_is_truthy("STAGECUT_SANDBOX")
        || env_is_truthy("SANDBOX")
    {
        *sandboxed = true;
        restrictions.push("agent_sandbox_env".to_string());
    }
    if env_is_truthy("CI") || env_is_truthy("GITHUB_ACTIONS") || env_is_truthy("CODEX_CI") {
        restrictions.push("ci_environment".to_string());
    }
    if env_is_truthy("CONTAINER") || env_is_truthy("DOCKER_CONTAINER") {
        *sandboxed = true;
        restrictions.push("container_env".to_string());
    }
}

fn push_restriction_once(restrictions: &mut Vec<String>, value: &str) {
    if !restrictions.iter().any(|r| r == value) {
        restrictions.push(value.to_string());
    }
}

fn refresh_rate_from_ratio(numerator: u32, denominator: u32) -> Option<f64> {
    if numerator == 0 || denominator == 0 {
        return None;
    }
    let hz = f64::from(numerator) / f64::from(denominator);
    if !hz.is_finite() || hz <= 0.0 || hz > 1000.0 {
        return None;
    }
    Some((hz * 100.0).round() / 100.0)
}

#[cfg(windows)]
fn detect_windows_env(
    sandboxed: &mut bool,
    headless: &mut bool,
    display_refresh_hz: &mut Option<f64>,
    restrictions: &mut Vec<String>,
) {
    use std::ffi::c_void;
    use windows::Graphics::Capture::GraphicsCaptureSession;
    use windows::Win32::Foundation::{HANDLE, HWND};
    use windows::Win32::Graphics::Dwm::{DwmGetCompositionTimingInfo, DWM_TIMING_INFO};
    use windows::Win32::System::StationsAndDesktops::{
        GetProcessWindowStation, GetUserObjectInformationW, UOI_NAME,
    };
    use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};

    if let Ok(session_name) = std::env::var("SESSIONNAME") {
        let upper = session_name.trim().to_ascii_uppercase();
        if upper.starts_with("RDP-") {
            push_restriction_once(restrictions, "rdp_session");
        } else if upper == "SERVICES" {
            *headless = true;
            *sandboxed = true;
            push_restriction_once(restrictions, "non_interactive_service_session");
        }
    }

    unsafe {
        // SESSIONNAME may be empty or report "Console" inside shells spawned
        // under an active RDP session; SM_REMOTESESSION reflects the live session.
        if GetSystemMetrics(SM_REMOTESESSION) != 0 {
            push_restriction_once(restrictions, "rdp_session");
        }

        // Win32_VideoController metadata can report 60 Hz while DWM composition
        // is actually paced lower (for example 32 Hz under RDP).
        let mut timing = DWM_TIMING_INFO {
            cbSize: std::mem::size_of::<DWM_TIMING_INFO>() as u32,
            ..Default::default()
        };
        if DwmGetCompositionTimingInfo(HWND::default(), &mut timing).is_ok() {
            *display_refresh_hz = refresh_rate_from_ratio(
                timing.rateRefresh.uiNumerator,
                timing.rateRefresh.uiDenominator,
            )
            .or_else(|| {
                refresh_rate_from_ratio(
                    timing.rateCompose.uiNumerator,
                    timing.rateCompose.uiDenominator,
                )
            });
        }

        if let Ok(winsta) = GetProcessWindowStation() {
            if !winsta.is_invalid() {
                let mut buf = [0u16; 128];
                let mut needed = 0u32;
                if GetUserObjectInformationW(
                    HANDLE(winsta.0),
                    UOI_NAME,
                    Some(buf.as_mut_ptr() as *mut c_void),
                    std::mem::size_of_val(&buf) as u32,
                    Some(&mut needed),
                )
                .is_ok()
                {
                    let len = buf.iter().position(|&c| c == 0).unwrap_or(buf.len());
                    let name = String::from_utf16_lossy(&buf[..len]);
                    if !name.is_empty() && !name.eq_ignore_ascii_case("WinSta0") {
                        *sandboxed = true;
                        *headless = true;
                        restrictions.push(format!("non_interactive_window_station:{name}"));
                    }
                }
            }
        }
    }

    if !GraphicsCaptureSession::IsSupported().unwrap_or(false) {
        restrictions.push("wgc_unavailable".to_string());
    }
}

#[cfg(target_os = "macos")]
fn detect_macos_env(sandboxed: &mut bool, headless: &mut bool, restrictions: &mut Vec<String>) {
    if env_is_truthy("APP_SANDBOX_CONTAINER_ID") {
        *sandboxed = true;
        restrictions.push("macos_app_sandbox".to_string());
    }
    if std::env::var_os("SSH_CONNECTION").is_some() || std::env::var_os("SSH_TTY").is_some() {
        *headless = true;
        restrictions.push("ssh_session".to_string());
    }
    if !super::macos::has_screen_recording_permission() {
        restrictions.push("screen_recording_permission_missing".to_string());
    }
}

#[cfg(target_os = "linux")]
fn detect_linux_env(sandboxed: &mut bool, headless: &mut bool, restrictions: &mut Vec<String>) {
    if std::path::Path::new("/.dockerenv").exists()
        || std::path::Path::new("/run/.containerenv").exists()
    {
        *sandboxed = true;
        restrictions.push("linux_container".to_string());
    }
    let has_display = std::env::var("DISPLAY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    let has_wayland = std::env::var("WAYLAND_DISPLAY")
        .map(|s| !s.trim().is_empty())
        .unwrap_or(false);
    if !has_display && has_wayland {
        restrictions.push("wayland_without_x11".to_string());
    } else if !has_display {
        *headless = true;
        restrictions.push("display_unavailable".to_string());
    }
    if env_is_truthy("LIBGL_ALWAYS_SOFTWARE") {
        restrictions.push("software_gl_renderer".to_string());
    }
}

pub(crate) fn build_environment_report(
    platform: &'static str,
    sandboxed: bool,
    headless: bool,
    restrictions: Vec<String>,
) -> CaptureEnvironment {
    let recommended_mode = if headless {
        "headless_render_only"
    } else if sandboxed || !restrictions.is_empty() {
        "degraded_sandbox"
    } else {
        "native_desktop"
    };

    let guidance = if restrictions.iter().any(|r| r == "wayland_without_x11") {
        Some(
            "Wayland-only session detected without an X11 DISPLAY. Native Linux capture requires \
             an X11 session (or `xvfb-run -a` under headless CI). Run `stagecut record` in an X11 \
             desktop session outside any sandbox for live recording."
                .to_string(),
        )
    } else if headless || sandboxed {
        Some(
            "Restricted/sandboxed environment detected. StageCut will use compatible fallback \
             capture and constant-framerate pacing, which still works for previews, rendering, \
             and annotation. For full native framerate, smooth multi-monitor capture, and best \
             visual fidelity, run `stagecut record` outside the sandbox in an unlocked native \
             desktop session."
                .to_string(),
        )
    } else if !restrictions.is_empty() {
        Some(
            "Capture restrictions detected (e.g. RDP, missing hardware WGC, or screen recording \
             permission). StageCut will fall back gracefully, but recording directly on a local \
             unlocked desktop with hardware capture enabled delivers higher framerate and fidelity."
                .to_string(),
        )
    } else {
        None
    };

    CaptureEnvironment {
        platform,
        sandboxed,
        headless,
        recommended_mode,
        display_refresh_hz: None,
        restrictions,
        guidance,
    }
}

/// Build an actionable user warning when capture fell back to a degraded backend
/// or observed significantly fewer unique frames than the target cadence.
pub(crate) fn capture_degradation_warnings(
    env: &CaptureEnvironment,
    capture_mode: &str,
    fps: u32,
    effective_capture_fps: f64,
    duration_ms: f64,
) -> Vec<String> {
    let mut warnings = Vec::new();
    if env.sandboxed || env.headless {
        if let Some(ref guidance) = env.guidance {
            warnings.push(guidance.clone());
        }
    }
    if capture_mode.contains("warp") || capture_mode.contains("gdi") {
        warnings.push(format!(
            "Capture ran on fallback backend `{capture_mode}`. For best multi-monitor and \
             hardware-accelerated window framerate, run outside the sandbox on a native desktop \
             session with hardware GPU capture enabled."
        ));
    }
    let is_rdp = env.restrictions.iter().any(|r| r == "rdp_session");
    if duration_ms >= 2000.0 && fps >= 15 {
        if let Some(refresh_hz) = env.display_refresh_hz {
            if (fps as f64) > refresh_hz + 1.0 && effective_capture_fps <= refresh_hz + 1.0 {
                warnings.push(format!(
                    "Target capture rate ({fps} fps) exceeds the compositor refresh rate \
                     ({refresh_hz:.1} Hz). Unique captured frames are capped by the display \
                     compositor; record at or below {refresh_hz:.1} Hz or switch to a higher-\
                     refresh local desktop session."
                ));
            }
        }
        if effective_capture_fps < (fps as f64) * 0.4 {
            warnings.push(format!(
                "Observed source update rate was {effective_capture_fps:.1} fps (target {fps} fps); \
                 constant-framerate hold frames preserved smooth playback and exact duration. If the \
                 target was actively animating, record outside any sandbox/RDP session or ensure the \
                 target window stays visible on an unlocked display."
            ));
        } else if is_rdp && effective_capture_fps < (fps as f64) * 0.8 {
            warnings.push(format!(
                "Observed source update rate under RDP was {effective_capture_fps:.1} fps \
                 (target {fps} fps). Remote sessions may pace or throttle desktop composition; \
                 record on a local unlocked desktop for native capture cadence."
            ));
        }
    }
    warnings
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn native_desktop_report_has_no_guidance() {
        let env = build_environment_report("windows", false, false, Vec::new());
        assert_eq!(env.recommended_mode, "native_desktop");
        assert!(env.guidance.is_none());
        assert!(env.display_refresh_hz.is_none());
    }

    #[test]
    fn sandboxed_report_recommends_outside_sandbox() {
        let env = build_environment_report(
            "macos",
            true,
            false,
            vec!["macos_app_sandbox".to_string()],
        );
        assert_eq!(env.recommended_mode, "degraded_sandbox");
        let guidance = env.guidance.as_deref().unwrap_or("");
        assert!(guidance.contains("outside the sandbox"));
    }

    #[test]
    fn warp_fallback_emits_degradation_warning() {
        let env = build_environment_report("windows", false, false, Vec::new());
        let warnings = capture_degradation_warnings(&env, "wgc-warp", 30, 29.0, 5000.0);
        assert_eq!(warnings.len(), 1);
        assert!(warnings[0].contains("wgc-warp"));
    }

    #[test]
    fn refresh_rate_from_ratio_handles_valid_and_invalid_values() {
        assert_eq!(refresh_rate_from_ratio(10_000_000, 312_500), Some(32.0));
        assert_eq!(refresh_rate_from_ratio(60_000, 1_001), Some(59.94));
        assert_eq!(refresh_rate_from_ratio(0, 1), None);
        assert_eq!(refresh_rate_from_ratio(60, 0), None);
        assert_eq!(refresh_rate_from_ratio(2000, 1), None);
    }

    #[test]
    fn push_restriction_once_deduplicates() {
        let mut restrictions = Vec::new();
        push_restriction_once(&mut restrictions, "rdp_session");
        push_restriction_once(&mut restrictions, "rdp_session");
        assert_eq!(restrictions, vec!["rdp_session".to_string()]);
    }

    #[test]
    fn target_fps_above_display_refresh_warns_with_boundary() {
        let mut env = build_environment_report("windows", false, false, Vec::new());
        env.display_refresh_hz = Some(32.0);

        let over = capture_degradation_warnings(&env, "wgc-hardware", 60, 25.9, 9000.0);
        assert!(over
            .iter()
            .any(|w| w.contains("exceeds the compositor refresh rate") && w.contains("32.0 Hz")));

        let within = capture_degradation_warnings(&env, "wgc-hardware", 30, 29.0, 9000.0);
        assert!(within.is_empty());

        let mut mixed_refresh = build_environment_report("windows", false, false, Vec::new());
        mixed_refresh.display_refresh_hz = Some(60.0);
        let measured_above =
            capture_degradation_warnings(&mixed_refresh, "wgc-hardware", 120, 118.0, 9000.0);
        assert!(
            !measured_above
                .iter()
                .any(|w| w.contains("exceeds the compositor refresh rate")),
            "should not emit cap warning when measured effective_capture_fps exceeds refresh_hz"
        );
    }

    #[test]
    fn rdp_moderate_cadence_drop_warns_while_non_rdp_keeps_threshold() {
        let rdp =
            build_environment_report("windows", false, false, vec!["rdp_session".to_string()]);
        let rdp_warnings = capture_degradation_warnings(&rdp, "wgc-hardware", 60, 25.9, 9000.0);
        assert_eq!(rdp_warnings.len(), 1);
        assert!(rdp_warnings[0].contains("under RDP"));
        assert!(rdp_warnings[0].contains("25.9 fps"));

        let native = build_environment_report("windows", false, false, Vec::new());
        let native_warnings =
            capture_degradation_warnings(&native, "wgc-hardware", 60, 25.9, 9000.0);
        assert!(native_warnings.is_empty());
    }

    #[cfg(windows)]
    #[test]
    fn detect_windows_env_reports_live_session_and_refresh_consistency() {
        use windows::Win32::UI::WindowsAndMessaging::{GetSystemMetrics, SM_REMOTESESSION};
        let env = detect_capture_environment();
        let is_remote = unsafe { GetSystemMetrics(SM_REMOTESESSION) != 0 };
        if is_remote {
            assert!(
                env.restrictions.iter().any(|r| r == "rdp_session"),
                "expected rdp_session when SM_REMOTESESSION != 0"
            );
            assert_eq!(env.recommended_mode, "degraded_sandbox");
        }
    }
}
