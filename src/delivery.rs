//! Delivery recommendations. The policy layer has no dependency on CLI or FFmpeg.
use anyhow::{bail, Result};
use serde::Serialize;
use serde_json::{json, Value};

const YOUTUBE: &str = "https://support.google.com/youtube/answer/1722171?hl=en";
const LIVE: &str = "https://support.google.com/youtube/answer/2853702?hl=en";
const TIKTOK: &str =
    "https://developers.tiktok.com/docs/en/content-posting-api-media-transfer-guide";

#[derive(Serialize)]
pub struct Target {
    pub id: &'static str,
    aliases: &'static [&'static str],
    canvas: [u32; 2],
    recommended_fps: u32,
    video_kbps: [u32; 2],
    audio_kbps: u32,
    reference: Option<&'static str>,
}

const fn target(
    id: &'static str,
    aliases: &'static [&'static str],
    canvas: [u32; 2],
    recommended_fps: u32,
    video_kbps: [u32; 2],
    audio_kbps: u32,
    reference: Option<&'static str>,
) -> Target {
    Target {
        id,
        aliases,
        canvas,
        recommended_fps,
        video_kbps,
        audio_kbps,
        reference,
    }
}

// Video rates are design targets for standard and high frame rates, respectively.
// The presence of a reference does not make the whole row an upload limit.
pub const TARGETS: &[Target] = &[
    target(
        "youtube",
        &["yt", "油管"],
        [3840, 2160],
        60,
        [45000, 60000],
        384,
        Some(YOUTUBE),
    ),
    target(
        "youtube-live",
        &["youtube_live"],
        [3840, 2160],
        60,
        [30000, 50000],
        128,
        Some(LIVE),
    ),
    target("live", &["直播"], [1920, 1080], 60, [4500, 6000], 160, None),
    target(
        "tiktok",
        &["tik-tok"],
        [1080, 1920],
        60,
        [10000, 16000],
        192,
        Some(TIKTOK),
    ),
    target(
        "douyin",
        &["抖音"],
        [1080, 1920],
        60,
        [10000, 16000],
        192,
        None,
    ),
    target(
        "shorts",
        &["youtube-shorts"],
        [1080, 1920],
        60,
        [8000, 12000],
        192,
        Some(YOUTUBE),
    ),
    target(
        "reels",
        &["instagram"],
        [1080, 1920],
        60,
        [8000, 12000],
        192,
        None,
    ),
    target(
        "wechat",
        &["微信", "微信聊天"],
        [1280, 720],
        30,
        [3500, 3500],
        128,
        None,
    ),
    target(
        "channels",
        &["微信视频号", "视频号", "wechat-channels"],
        [1080, 1920],
        60,
        [8000, 12000],
        192,
        None,
    ),
    target(
        "xiaohongshu",
        &["小红书", "rednote", "xhs"],
        [1080, 1440],
        60,
        [8000, 12000],
        192,
        None,
    ),
    target(
        "bilibili",
        &["b站", "哔哩哔哩"],
        [3840, 2160],
        60,
        [35000, 50000],
        256,
        None,
    ),
    target(
        "web",
        &["website", "网页"],
        [1920, 1080],
        60,
        [5000, 8500],
        160,
        None,
    ),
    target(
        "master",
        &["母版"],
        [3840, 2160],
        130,
        [45000, 60000],
        320,
        None,
    ),
];

pub fn lookup(id: &str) -> Result<&'static Target> {
    let id = id.trim().to_lowercase();
    TARGETS
        .iter()
        .find(|t| t.id == id || t.aliases.contains(&id.as_str()))
        .ok_or_else(|| {
            anyhow::anyhow!("Unknown platform '{id}'. Run stagecut delivery --json to list targets")
        })
}

pub fn plan(id: &str, source_fps: Option<f64>, style: &str, uplink: Option<f64>) -> Result<Value> {
    let target = lookup(id)?;
    let live = matches!(target.id, "live" | "youtube-live");
    let mut warnings = Vec::new();
    if !live && uplink.is_some() {
        bail!("--uplink-mbps only applies to live targets");
    }
    let mut fps = target.recommended_fps;
    if let Some(rate) = source_fps {
        if !rate.is_finite() || !(1.0..=240.0).contains(&rate) {
            bail!("Source fps must be in 1..=240");
        }
        if rate.fract() != 0. {
            warnings.push("StageCut uses integer CFR. Check fractional source cadence.");
        }
        fps = rate.round() as u32;
        if fps > target.recommended_fps {
            warnings.push("Keep a separate high-frame-rate master. Delivery cadence is reduced.");
            fps = target.recommended_fps;
        }
        if target.id == "tiktok" && fps < 23 {
            warnings
                .push("TikTok API needs at least 23 fps. Repeating frames adds no motion detail.");
            fps = 24;
        }
    } else {
        warnings.push("No source cadence supplied. Inspect footage before applying this motion-graphics target.");
    }
    let (transition, ms, gain, scale) = match style {
        "launch" => ("diagonal_wipe", 250, 0.28, 1.08),
        "tutorial" => ("crossfade", 350, 0.15, 1.15),
        "minimal" => ("crossfade", 200, 0.0, 1.0),
        "energetic" => ("whip_pan", 180, 0.35, 1.12),
        _ => bail!("Choose launch, tutorial, minimal or energetic"),
    };
    let mut canvas = target.canvas;
    let mut video = target.video_kbps[usize::from(fps > 30)];
    if let Some(speed) = uplink {
        if !speed.is_finite() || speed <= 0. {
            bail!("Uplink must be positive and finite");
        }
        let budget = (speed * 800.0) as u32;
        let ladder = if target.id == "youtube-live" {
            &[
                (3840, 2160, 60, 50000),
                (3840, 2160, 30, 30000),
                (2560, 1440, 60, 24000),
                (2560, 1440, 30, 15000),
                (1920, 1080, 60, 12000),
                (1920, 1080, 30, 10000),
                (1280, 720, 60, 6000),
                (1280, 720, 30, 4000),
            ][..]
        } else {
            &[
                (1920, 1080, 60, 6000),
                (1920, 1080, 30, 4500),
                (1280, 720, 60, 4000),
                (1280, 720, 30, 2500),
            ][..]
        };
        let &(w, h, cap, kbps) = ladder
            .iter()
            .find(|&&(_, _, cap, kbps)| {
                (fps > 30 || cap <= 30) && kbps + target.audio_kbps <= budget
            })
            .ok_or_else(|| {
                anyhow::anyhow!(
                    "Insufficient uplink for this ladder including audio and 20% reserve"
                )
            })?;
        canvas = [w, h];
        fps = fps.min(cap);
        video = kbps;
    }
    if target.reference.is_none() {
        warnings.push("House target. Confirm account, client and upload route before publishing.");
    }
    let vertical = canvas[1] > canvas[0];
    let sfx = if live {
        0.0
    } else if vertical {
        gain * 0.75
    } else {
        gain
    };
    let mut result = json!({
        "platform":target.id,"purpose":if live {"encoder_handoff"} else {"file"},
        "basis":"SDR recommendations, not guaranteed upload maxima",
        "reference":target.reference,"warnings":warnings,
        "render":{"width":canvas[0],"height":canvas[1],"fps":fps,"fit":true},
        "video":{"codec":"h264","pixel_format":"yuv420p","kbps":video,"rate_control":if live {"CBR"} else {"VBR"},"gop_frames":fps*2},
        "audio":{"codec":"aac","channels":2,"sample_rate":if target.id=="youtube-live" {44100} else {48000},
        "kbps":target.audio_kbps,"target_lufs":if live || style=="tutorial" {-16} else {-14},
        "true_peak_dbtp":-1.5,"duck_db":-14,"basis":"House loudness and peak targets"},
        "edit":{"style":{"caption_scale":scale,"caption_style":if vertical {"bold_pop"}else{"pill"}},
        "sound":{"sfx":{"gain":sfx,"transitions":sfx>0.0,"clicks":style=="tutorial" && !live,"keystrokes":false}}},
        "scene_hint":{"fit_mode":if vertical {"contain"} else {"cover"},"transition_in":{"kind":transition,"duration_ms":ms}},
        "review":["Verify UI safe areas at final size","Check speech, transients and mono downmix","Measure encoded loudness and true peak"]
    });
    if live {
        result["minimum_uplink_mbps"] = json!((video + target.audio_kbps) as f64 / 800.);
    }
    if target.id == "tiktok" {
        result["api_constraints"] = json!({"fps":[23,60],"max_side_px":4096});
    }
    Ok(result)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn contracts() {
        for target in TARGETS {
            for style in ["minimal", "launch", "tutorial", "energetic"] {
                let p = plan(target.id, Some(30.), style, None).unwrap();
                let _: crate::screenplay::Render =
                    serde_json::from_value(p["render"].clone()).unwrap();
                let _: crate::screenplay::Edit = serde_json::from_value(p["edit"].clone()).unwrap();
                let _: crate::screenplay::TransitionSpec =
                    serde_json::from_value(p["scene_hint"]["transition_in"].clone()).unwrap();
            }
        }
        assert_eq!(
            plan("视频号", Some(29.97), "launch", None).unwrap()["render"]["fps"],
            30
        );
        assert_eq!(
            plan("小红书", Some(60.), "launch", None).unwrap()["render"]["height"],
            1440
        );
        assert_eq!(
            plan("TikTok", Some(130.), "launch", None).unwrap()["render"]["fps"],
            60
        );
        assert_eq!(
            plan("youtube-live", Some(60.), "launch", Some(16.)).unwrap()["video"]["kbps"],
            12000
        );
        assert!(plan("live", None, "launch", Some(1.)).is_err());
        assert!(plan("web", None, "launch", Some(42.)).is_err());
        assert!(plan("unknown", None, "launch", None).is_err());
    }
}
