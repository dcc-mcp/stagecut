//! Decide emphasis separately from camera movement. A pan or an ordinary
//! pointer gesture is never, on its own, evidence for dimming the workspace.
use serde::Serialize;

use super::{Framing, Shot};
use crate::scaling::Crop;
use crate::screenplay::{Edit, Spotlight, SpotlightShape};

const MIN_HOLD_MS: i64 = 900;
const MAX_LIT_MS: i64 = 1400;
const REST_MS: i64 = 6000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum SpotlightDecision {
    Off,
    CameraKept,
    NoIsolatedDetail,
    TooBrief,
    OutsideView,
    AlreadyEmphasized,
    TooClose,
    Budget,
    Selected,
}

pub(crate) fn default_limit(duration_ms: i64) -> usize {
    ((duration_ms.max(1) - 1) / 15_000 + 1).min(4) as usize
}

fn candidate(shot: &Shot, crop: Crop, edit: &Edit) -> Result<Spotlight, SpotlightDecision> {
    use SpotlightDecision::*;
    if !matches!(shot.framing, Framing::Track | Framing::LocalResult) {
        return Err(NoIsolatedDetail);
    }
    // Start only after the camera has settled and the result has appeared.
    let start_ms = shot.result_ms.unwrap_or(shot.arrive_ms).max(shot.arrive_ms);
    let end_ms = shot.hold_until_ms.min(start_ms.saturating_add(MAX_LIT_MS));
    if end_ms - start_ms < MIN_HOLD_MS {
        return Err(TooBrief);
    }
    if edit
        .magnifiers
        .iter()
        .any(|m| m.start_ms < end_ms && start_ms < m.end_ms)
        || edit
            .highlights
            .iter()
            .any(|h| h.start_ms < end_ms && start_ms < h.end_ms)
    {
        return Err(AlreadyEmphasized);
    }
    let rect = shot.focus;
    let w = crop.width as f64 / shot.zoom;
    let h = crop.height as f64 / shot.zoom;
    let x = rect.x - shot.center.x + w * 0.5;
    let y = rect.y - shot.center.y + h * 0.5;
    if x < -0.5 || y < -0.5 || x + rect.width > w + 0.5 || y + rect.height > h + 0.5 {
        return Err(OutsideView);
    }
    if rect.width * rect.height > 0.35 * w * h {
        return Err(NoIsolatedDetail);
    }
    Ok(Spotlight {
        start_ms,
        end_ms,
        rect,
        shape: SpotlightShape::RoundedRect,
        follow_cursor: false,
        dim: 0.20,
        blur: 0.0,
        feather: 56.0,
        vignette: 0.0,
    })
}

/// Existing authored intervals consume the allowance and are never shortened.
/// Select by evidence and reading time. Stable ties favor the earlier result.
pub(super) fn select(shots: &mut [Shot], crop: Crop, edit: &Edit, limit: usize) -> Vec<Spotlight> {
    use SpotlightDecision::*;
    let existing = &edit.spotlights;
    let mut candidates = Vec::new();
    for (index, shot) in shots.iter_mut().enumerate() {
        match candidate(shot, crop, edit) {
            Ok(spot) => candidates.push((index, spot)),
            Err(reason) => shot.spotlight = reason,
        }
    }
    candidates.sort_by_key(|(index, s)| {
        std::cmp::Reverse((
            shots[*index].framing == Framing::Track,
            s.end_ms - s.start_ms,
        ))
    });
    let mut selected = Vec::new();
    for (index, spot) in candidates {
        shots[index].spotlight = if existing.iter().chain(&selected).any(|s| {
            s.start_ms < spot.end_ms.saturating_add(REST_MS)
                && spot.start_ms < s.end_ms.saturating_add(REST_MS)
        }) {
            TooClose
        } else if selected.len() >= limit.saturating_sub(existing.len()) {
            Budget
        } else {
            shots[index].spotlight_window_ms = Some([spot.start_ms, spot.end_ms]);
            selected.push(spot);
            Selected
        };
    }
    selected.sort_by_key(|s| s.start_ms);
    selected
}
