//! Monotonic capture time is independent of encoder startup and throughput.
use std::collections::VecDeque;
use std::time::Duration;

use image::RgbaImage;

// Even a static WGC source completes a Pending poll about every 12 ms.
// Only a missing poll (not a missing compositor frame) trips this deadline.
const WINDOW_POLL_TIMEOUT: Duration = Duration::from_secs(5);

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum Outcome {
    Completed,
    Interrupted,
    Partial,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub(super) enum WorkerExit {
    Joined,
    TeardownTimeout,
    CaptureTimeout,
}

#[derive(Debug)]
pub(super) struct End {
    pub video: Stop,
    pub outcome: Outcome,
    pub worker: WorkerExit,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) struct Stop {
    pub at: Duration,
    pub reason: &'static str,
}

impl Stop {
    pub fn first(
        now: Duration,
        ended: Option<Duration>,
        limit: Option<Duration>,
        interrupted: Option<Duration>,
    ) -> Option<Self> {
        [
            (interrupted, "interrupted"),
            (ended, "source_ended"),
            (limit, "duration"),
        ]
        .into_iter()
        .filter_map(|(at, reason)| at.filter(|&at| at <= now).map(|at| Self { at, reason }))
        .min_by_key(|s| s.at)
    }

    pub fn frames(self, fps: u32) -> i64 {
        // [0, stop) contains one frame even for a sub-tick dialog. An exact
        // boundary does not add another tick.
        ticks_ceil(self.at, fps).max(1)
    }
}

fn ticks_ceil(at: Duration, fps: u32) -> i64 {
    (at.as_nanos() * u128::from(fps)).div_ceil(1_000_000_000) as i64
}

/// No output samples belong to [start, resumed). An open interval is
/// provisional until a verified frame arrives or the take ends.
#[derive(Clone)]
struct WindowGap {
    start: Duration,
    cause: &'static str,
    resumed: Option<Duration>,
}

#[derive(Clone, Default)]
pub(super) struct WindowGaps {
    intervals: Vec<WindowGap>,
    terminal: Option<Stop>,
}

impl WindowGaps {
    pub fn active(&self) -> Option<Duration> {
        self.intervals
            .last()
            .filter(|g| g.resumed.is_none())
            .map(|g| g.start)
    }

    #[cfg(windows)]
    pub fn suspend_input(&self, seen: &mut usize) -> Option<Duration> {
        // Cancel held keys and gestures even if a full interruption happened
        // between two input samples. Never import a press from the gap.
        let missed = self.intervals.get(*seen).map(|g| g.start);
        *seen = self.intervals.len();
        missed.or_else(|| self.active())
    }

    pub fn pause(&mut self, at: Duration, cause: &'static str) {
        if self.active().is_none() {
            self.intervals.push(WindowGap {
                start: at,
                cause,
                resumed: None,
            });
        }
    }

    pub fn end(&mut self, at: Duration, reason: &'static str) {
        self.terminal = Some(Stop { at, reason });
    }

    pub fn remaining(&self, now: Duration, budget: Duration) -> Duration {
        self.active()
            .map_or(budget, |start| (start + budget).saturating_sub(now))
    }

    fn resume(&mut self, at: Duration) {
        if let Some(gap) = self.intervals.last_mut().filter(|g| g.resumed.is_none()) {
            gap.resumed = Some(at);
        }
    }

    // Skip PTS values rather than generating hold frames while the source
    // is unavailable. The live encoder and the post-startup drain agree.
    pub fn next_tick(&self, mut tick: i64, fps: u32) -> Option<i64> {
        let past = self
            .intervals
            .partition_point(|g| g.resumed.is_some_and(|end| ticks_ceil(end, fps) <= tick));
        for gap in &self.intervals[past..] {
            if tick < ticks_ceil(gap.start, fps) {
                break;
            }
            tick = ticks_ceil(gap.resumed?, fps);
        }
        Some(tick)
    }

    fn resumed_at_tick(&self, tick: i64, fps: u32) -> bool {
        self.intervals
            .iter()
            .any(|g| g.resumed.is_some_and(|end| ticks_ceil(end, fps) == tick))
    }

    pub fn video_stop(&self, mut stop: Stop) -> Stop {
        if let Some(start) = self
            .intervals
            .iter()
            .find(|g| g.start < stop.at && g.resumed.is_none_or(|end| end > stop.at))
            .map(|g| g.start)
        {
            stop.at = stop.at.min(start);
        }
        stop
    }

    pub fn report(
        &self,
        stop: Stop,
        fps: u32,
        warnings: &mut Vec<String>,
    ) -> Vec<serde_json::Value> {
        use super::ms;
        self.intervals
            .iter()
            .filter(|g| g.start < stop.at)
            .map(|g| {
                let end = g.resumed.unwrap_or(stop.at).min(stop.at);
                let restored = g.resumed.is_some_and(|at| at <= stop.at);
                let outcome = if restored { "restored" } else { stop.reason };
                warnings.push(format!(
                    "No verified window frames from {:.3} to {:.3} ms ({}). Outcome: {outcome}.",
                    ms(g.start),
                    ms(end),
                    g.cause,
                ));
                serde_json::json!({
                    "start_ms": ms(g.start),
                    "end_ms": ms(end),
                    "duration_ms": ms(end - g.start),
                    "reason": g.cause,
                    "outcome": outcome,
                    "missing_ticks": ticks_ceil(end, fps) - ticks_ceil(g.start, fps),
                    "included_in_video": restored,
                })
            })
            .collect()
    }
}

/// Keep one final slot open so that a closing dialog's last verified image
/// can be represented without appending an extra tick after the cutoff.
pub(super) fn wake_at(tick: i64, fps: u32) -> Duration {
    Duration::from_secs_f64((tick + 1) as f64 / fps as f64)
}

/// The first frame is delivered separately as PTS zero. Preserve the timing
/// of subsequent observations even if the encoder is still opening codecs.
/// Bound backlog to 32 MiB or three images for large windows. The minimum
/// covers the next tick, the open terminal slot and an incoming frame.
#[derive(Default)]
pub(super) struct FrameQueue {
    pending: VecDeque<(i64, Duration, RgbaImage)>,
    pub observed: usize,
    pub last_at: Duration,
    pub hidden_at: Option<Duration>,
    #[cfg(windows)]
    pub pending_hide: Option<super::windows::HiddenWindow>,
    pub ended_at: Option<Duration>,
    pub last_window_poll: Option<Duration>,
    // The worker has made its final queue update, before entering native Drop.
    pub sealed: bool,
    pub gaps: WindowGaps,
    pub partial_warning: Option<String>,
    pub error: Option<String>,
}

impl FrameQueue {
    pub fn poll_complete(&mut self, now: Duration) -> bool {
        if self.sealed {
            return false;
        }
        if let Some(previous) = self.last_window_poll {
            if now >= previous + WINDOW_POLL_TIMEOUT {
                return false;
            }
            self.last_window_poll = Some(now);
        }
        true
    }

    pub fn can_encode(&self, wake: Duration) -> bool {
        self.last_window_poll.is_none_or(|last| last >= wake)
    }

    pub fn finish(&self, decision: Stop, joined: bool) -> End {
        let worker = if joined {
            WorkerExit::Joined
        } else if self.sealed {
            WorkerExit::TeardownTimeout
        } else {
            WorkerExit::CaptureTimeout
        };
        let mut video = self.gaps.video_stop(decision);
        if worker == WorkerExit::CaptureTimeout || decision.reason == "window_capture_stalled" {
            // Nothing observed while blocked can justify padding out the
            // video to a duration limit or to the end of the watchdog.
            video.at = video.at.min(self.last_window_poll.unwrap_or(self.last_at));
            if decision.reason != "interrupted" {
                video.reason = if self.last_window_poll.is_some() {
                    "window_capture_stalled"
                } else {
                    "capture_worker_timeout"
                };
            }
        }
        let outcome = match video.reason {
            "interrupted" => Outcome::Interrupted,
            "duration" if self.gaps.active().is_none() => Outcome::Completed,
            "source_ended" if self.ended_at.is_some() => Outcome::Completed,
            _ => Outcome::Partial,
        };
        End {
            video,
            outcome,
            worker,
        }
    }

    // The strict hide cutoff is provisional until the pinned metadata
    // verifies destruction independently of the native capture thread.
    pub fn cutoff(&self) -> Option<Duration> {
        self.hidden_at.or(self.ended_at)
    }

    pub fn confirmed_hide_wait(&self) -> anyhow::Result<Option<Duration>> {
        let Some(hidden) = self.hidden_at else {
            return Ok(None);
        };
        self.ended_at
            .and_then(|end| end.checked_sub(hidden))
            .map(Some)
            .ok_or_else(|| anyhow::anyhow!("Hidden capture window destruction was not verified"))
    }

    pub fn ready(&self, now: Duration, limit: Option<Duration>, interrupted: bool) -> bool {
        self.error.is_none()
            && self.cutoff().is_none()
            && self.gaps.active().is_none()
            && self.gaps.terminal.is_none()
            && !interrupted
            && limit.is_none_or(|max| now < max)
    }

    pub fn stop(
        &self,
        now: Duration,
        limit: Option<Duration>,
        interrupted: Option<Duration>,
        budget: Option<Duration>,
    ) -> Option<Stop> {
        let timeout = self.gaps.active().zip(budget).map(|(start, wait)| Stop {
            at: start + wait,
            reason: "window_restore_timeout",
        });
        let stalled = self.last_window_poll.map(|last| Stop {
            at: last + WINDOW_POLL_TIMEOUT,
            reason: "window_capture_stalled",
        });
        [
            Stop::first(now, self.cutoff(), limit, interrupted),
            self.gaps.terminal,
            timeout,
            stalled,
        ]
        .into_iter()
        .flatten()
        .filter(|s| s.at <= now)
        .min_by_key(|s| s.at)
    }

    pub fn next_tick(&self, requested: i64, fps: u32) -> Option<i64> {
        let tick = self.gaps.next_tick(requested, fps)?;
        if tick == requested && !self.gaps.resumed_at_tick(tick, fps) {
            return Some(tick);
        }
        // If encoder startup overflowed the bounded queue, the first restored
        // observation may have been evicted. Never reuse a pre-gap image in
        // its place. Jump to the first retained post-gap observation.
        let retained = self.pending.iter().find(|(pts, _, _)| *pts >= tick)?.0;
        self.gaps.next_tick(retained, fps)
    }

    pub fn push(&mut self, at: Duration, fps: u32, image: RgbaImage) {
        self.gaps.resume(at);
        self.observed += 1;
        self.last_at = at;
        let tick = ticks_ceil(at, fps).max(1);
        if self
            .pending
            .back()
            .is_some_and(|(last, _, _)| *last == tick)
        {
            self.pending.pop_back();
        }
        let capacity = (32 * 1024 * 1024 / image.as_raw().len().max(1)).clamp(3, 120);
        if self.pending.len() >= capacity {
            self.pending.pop_front();
        }
        self.pending.push_back((tick, at, image));
    }

    /// Use the newest observation available at this PTS. Only the terminal
    /// slot also includes arrivals during that slot, up to the capture stop.
    pub fn take(&mut self, tick: i64, terminal: Option<Duration>) -> Option<RgbaImage> {
        let mut newest = None;
        while self
            .pending
            .front()
            .is_some_and(|(pts, at, _)| terminal.map_or(*pts <= tick, |stop| *at < stop))
        {
            newest = self.pending.pop_front().map(|(_, _, image)| image);
        }
        newest
    }
}

pub(super) struct VideoFrames {
    last: RgbaImage,
    pub points: Vec<i64>,
    pub holds: usize,
    pub changes: usize,
    pub content_encoded: bool,
}

impl VideoFrames {
    pub fn first(image: RgbaImage, check_content: bool) -> Self {
        Self {
            content_encoded: !check_content || !super::is_uniform_frame(&image),
            last: image,
            points: vec![0],
            holds: 0,
            changes: 0,
        }
    }

    pub fn next_tick(&self) -> i64 {
        self.points.last().unwrap() + 1
    }

    pub fn write_at(
        &mut self,
        tick: i64,
        fresh: Option<RgbaImage>,
        encode: impl FnOnce(&RgbaImage, i64) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        debug_assert!(tick >= self.next_tick());
        encode(fresh.as_ref().unwrap_or(&self.last), tick)?;
        if let Some(image) = fresh {
            self.changes += usize::from(image.as_raw() != self.last.as_raw());
            self.content_encoded = self.content_encoded || !super::is_uniform_frame(&image);
            self.last = image;
        } else {
            self.holds += 1;
        }
        self.points.push(tick);
        Ok(())
    }

    pub fn drain(
        &mut self,
        queue: &mut FrameQueue,
        stop: Stop,
        fps: u32,
        mut encode: impl FnMut(&RgbaImage, i64) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        // PTS 0 is already encoded immediately to signal capture readiness, so
        // takes shorter than one frame interval (count == 1) intentionally keep
        // the verified initial frame without retroactively rewriting PTS 0.
        let count = stop.frames(fps);
        while let Some(tick) = queue.next_tick(self.next_tick(), fps) {
            if tick >= count {
                // A window can resume and then close within the same frame
                // period. Use the next grid point for this last real sample
                // rather than moving it into the gap or losing the whole gap.
                if tick == count && tick > self.next_tick() {
                    if let Some(image) = queue.take(tick, Some(stop.at)) {
                        self.write_at(tick, Some(image), &mut encode)?;
                    }
                }
                break;
            }
            // Never backdate a restoration into a partial tick before the gap.
            let terminal = (tick + 1 == count).then(|| {
                queue
                    .gaps
                    .intervals
                    .iter()
                    .find(|gap| ticks_ceil(gap.start, fps) > tick)
                    .map_or(stop.at, |gap| stop.at.min(gap.start))
            });
            self.write_at(tick, queue.take(tick, terminal), &mut encode)?;
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use image::Rgba;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    fn image(value: u8) -> RgbaImage {
        let mut frame = RgbaImage::from_pixel(4, 4, Rgba([0, 0, 0, 255]));
        frame.put_pixel(0, 0, Rgba([value, 0, 0, 255]));
        frame
    }

    #[test]
    fn confirmed_source_end_before_stuck_teardown_keeps_the_exact_cutoff() {
        let mut queue = FrameQueue {
            observed: 1,
            last_window_poll: Some(ms(7000)),
            ended_at: Some(ms(7000)),
            sealed: true,
            ..Default::default()
        };
        queue.push(ms(6980), 18, image(20));
        let stop = queue
            .stop(ms(51_000), Some(ms(16_000)), None, Some(ms(12_000)))
            .unwrap();
        let end = queue.finish(stop, false);
        assert_eq!(end.worker, WorkerExit::TeardownTimeout);
        assert_eq!(end.outcome, Outcome::Completed);
        assert_eq!(
            end.video,
            Stop {
                at: ms(7000),
                reason: "source_ended"
            }
        );
        let mut video = VideoFrames::first(image(10), true);
        video
            .drain(&mut queue, end.video, 18, |_, _| Ok(()))
            .unwrap();
        assert_eq!(video.points.len(), 126);
        assert_eq!(video.last, image(20));
    }

    #[test]
    fn pending_polls_keep_a_static_window_live_but_a_blocked_read_cannot_pad_time() {
        let mut queue = FrameQueue {
            last_window_poll: Some(Duration::ZERO),
            ..Default::default()
        };
        for i in 1..=700 {
            let now = ms(i * 10);
            assert!(queue.poll_complete(now));
            assert!(queue.stop(now, None, None, None).is_none());
        }
        assert!(queue.can_encode(ms(7000)));
        assert!(!queue.can_encode(ms(7001)));
        let deadline = ms(7000) + WINDOW_POLL_TIMEOUT;
        assert!(!queue.poll_complete(deadline));
        let stop = queue.stop(deadline, None, None, None).unwrap();
        for joined in [false, true] {
            let end = queue.finish(stop, joined);
            assert_eq!(end.video.reason, "window_capture_stalled");
            assert_eq!(end.outcome, Outcome::Partial);
            assert_eq!(end.video.at, ms(7000));
        }
        assert_eq!(queue.ended_at, None);
    }

    #[test]
    fn duration_or_ctrl_during_a_blocked_read_never_claims_a_full_take() {
        let queue = FrameQueue {
            last_window_poll: Some(ms(400)),
            ..Default::default()
        };
        let limit = Some(ms(700));
        let stop = queue.stop(ms(800), limit, None, None).unwrap();
        let end = queue.finish(stop, false);
        assert_eq!(end.worker, WorkerExit::CaptureTimeout);
        assert_eq!(end.video.at, ms(400));
        assert_eq!(end.outcome, Outcome::Partial);
        assert_eq!(queue.finish(stop, true).outcome, Outcome::Completed);
        for interrupt in [ms(500), ms(700)] {
            let stop = queue.stop(ms(800), limit, Some(interrupt), None).unwrap();
            let end = queue.finish(stop, false);
            assert_eq!(end.video.reason, "interrupted");
            assert_eq!(end.outcome, Outcome::Interrupted);
            assert_eq!(end.video.at, ms(400));
        }
    }

    #[test]
    fn unresolved_restore_and_unconfirmed_close_never_count_as_completion() {
        let mut queue = FrameQueue::default();
        queue.gaps.pause(ms(500), "hidden");
        let stop = queue
            .stop(ms(800), Some(ms(750)), None, Some(ms(1000)))
            .unwrap();
        assert_eq!(queue.finish(stop, true).outcome, Outcome::Partial);
        let stop = queue.stop(ms(1800), None, None, Some(ms(1000))).unwrap();
        let end = queue.finish(stop, true);
        assert_eq!(end.video.at, ms(500));
        assert_eq!(end.video.reason, "window_restore_timeout");
        assert_eq!(end.outcome, Outcome::Partial);
        queue.gaps.end(ms(1100), "window_capture_failed");
        let stop = queue.stop(ms(1800), None, None, None).unwrap();
        assert_eq!(queue.finish(stop, true).outcome, Outcome::Partial);
        let hidden = FrameQueue {
            hidden_at: Some(ms(300)),
            ..Default::default()
        };
        let stop = hidden.stop(ms(400), None, None, None).unwrap();
        assert!(hidden.confirmed_hide_wait().is_err());
        assert_eq!(hidden.finish(stop, true).outcome, Outcome::Partial);
    }

    #[test]
    fn pauses_skip_pts_without_creating_observations_or_compressing_time() {
        let mut queue = FrameQueue {
            observed: 1,
            ..Default::default()
        };
        queue.push(ms(80), 10, image(20));
        queue.gaps.pause(ms(150), "minimized");
        queue.gaps.pause(ms(310), "hidden");
        assert!(!queue.ready(ms(320), None, false));
        assert_eq!(queue.gaps.next_tick(2, 10), None);
        queue.push(ms(550), 10, image(30));
        assert!(queue.ready(ms(551), None, false));
        queue.gaps.pause(ms(700), "hidden");
        queue.push(ms(900), 10, image(40));
        let stop = queue
            .stop(ms(1100), Some(ms(1100)), None, Some(ms(500)))
            .unwrap();
        let mut video = VideoFrames::first(image(10), true);
        let mut observed = vec![];
        video
            .drain(&mut queue, stop, 10, |frame, tick| {
                observed.push((tick, frame.get_pixel(0, 0)[0]));
                Ok(())
            })
            .unwrap();
        assert_eq!(observed, [(1, 20), (6, 30), (9, 40), (10, 40)]);
        assert_eq!(video.points, [0, 1, 6, 9, 10]);
        assert_eq!((queue.observed, video.holds), (4, 1));
        let mut warnings = vec![];
        let gaps = queue.gaps.report(stop, 10, &mut warnings);
        assert_eq!(warnings.len(), 2);
        assert_eq!(
            gaps[0],
            serde_json::json!({
                "start_ms": 150., "end_ms": 550., "duration_ms": 400.,
                "reason": "minimized", "outcome": "restored",
                "missing_ticks": 4, "included_in_video": true,
            })
        );
        assert_eq!(gaps[1]["missing_ticks"], 2);
    }

    #[test]
    fn resume_stamped_after_stop_is_not_reported_as_restored() {
        let mut queue = FrameQueue::default();
        queue.gaps.pause(ms(150), "minimized");
        queue.push(ms(550), 10, image(30));

        let stopped = Stop {
            at: ms(400),
            reason: "interrupted",
        };
        let gaps = queue.gaps.report(stopped, 10, &mut Vec::new());
        assert_eq!(gaps.len(), 1);
        assert_eq!(gaps[0]["outcome"], "interrupted");
        assert_eq!(gaps[0]["included_in_video"], false);
        assert_eq!(gaps[0]["end_ms"], 400.0);

        let later = Stop {
            at: ms(1100),
            reason: "duration",
        };
        let gaps = queue.gaps.report(later, 10, &mut Vec::new());
        assert_eq!(gaps[0]["outcome"], "restored");
        assert_eq!(gaps[0]["included_in_video"], true);
    }

    #[test]
    fn video_stop_clamps_to_gap_resumed_after_stop() {
        let mut queue = FrameQueue::default();
        queue.gaps.pause(ms(150), "minimized");
        queue.push(ms(550), 10, image(30));

        let stopped = Stop {
            at: ms(400),
            reason: "interrupted",
        };
        assert_eq!(queue.gaps.video_stop(stopped).at, ms(150));

        let later = Stop {
            at: ms(1100),
            reason: "duration",
        };
        assert_eq!(queue.gaps.video_stop(later).at, ms(1100));
    }

    #[test]
    fn same_tick_resume_still_checks_retained_post_gap_observations() {
        let mut queue = FrameQueue::default();
        queue.gaps.pause(ms(10), "minimized");
        queue.push(ms(20), 10, image(20));
        // Evict the resumed tick-1 image from a 3-slot queue (as in 4K capture).
        let big = |v: u8| {
            let mut frame = RgbaImage::from_pixel(3840, 2160, Rgba([0, 0, 0, 255]));
            frame.put_pixel(0, 0, Rgba([v, 0, 0, 255]));
            frame
        };
        queue.push(ms(200), 10, big(30));
        queue.push(ms(300), 10, big(40));
        queue.push(ms(400), 10, big(50));
        assert_eq!(queue.next_tick(1, 10), Some(2));
    }

    #[test]
    fn terminal_slot_clamps_to_earliest_gap_after_tick() {
        let mut queue = FrameQueue::default();
        let mut video = VideoFrames::first(image(10), true);
        queue.gaps.pause(ms(100), "hidden");
        queue.push(ms(501), 10, image(20));
        let tick = queue.gaps.next_tick(video.next_tick(), 10).unwrap();
        video
            .write_at(tick, queue.take(tick, None), |_, _| Ok(()))
            .unwrap();
        queue.gaps.pause(ms(810), "minimized");
        queue.push(ms(835), 10, image(30));
        queue.gaps.pause(ms(845), "hidden");
        let stop = Stop {
            at: ms(845),
            reason: "duration",
        };
        video.drain(&mut queue, stop, 10, |_, _| Ok(())).unwrap();
        assert_eq!(video.points, [0, 6, 7, 8]);
        assert_eq!(video.last, image(20));
    }

    #[test]
    fn unresolved_gap_keeps_the_verified_prefix_and_reports_the_real_stop() {
        for (limit, interrupted, terminal, expected_at, reason) in [
            (None, None, None, 650, "window_restore_timeout"),
            (Some(ms(410)), None, None, 410, "duration"),
            (Some(ms(410)), Some(ms(320)), None, 320, "interrupted"),
            (
                None,
                None,
                Some("window_capture_failed"),
                490,
                "window_capture_failed",
            ),
            (None, None, Some("source_ended"), 490, "source_ended"),
        ] {
            let mut queue = FrameQueue {
                observed: 1,
                ..Default::default()
            };
            queue.push(ms(130), 10, image(20));
            queue.gaps.pause(ms(150), "hidden");
            queue.gaps.pause(ms(250), "minimized");
            assert_eq!(queue.gaps.remaining(ms(649), ms(500)), ms(1));
            assert!(queue.gaps.remaining(ms(650), ms(500)).is_zero());
            assert!(queue
                .stop(ms(319), limit, interrupted, Some(ms(500)))
                .is_none());
            match terminal {
                Some("source_ended") => queue.ended_at = Some(ms(490)),
                Some(why) => queue.gaps.end(ms(490), why),
                None => {}
            }
            let decision = queue
                .stop(ms(800), limit, interrupted, Some(ms(500)))
                .unwrap();
            assert_eq!((decision.at, decision.reason), (ms(expected_at), reason));
            let stop = queue.gaps.video_stop(decision);
            assert_eq!(stop.at, ms(150));
            let mut video = VideoFrames::first(image(10), true);
            video.drain(&mut queue, stop, 10, |_, _| Ok(())).unwrap();
            assert_eq!(video.points, [0, 1]);
            assert_eq!(video.last, image(20));
            let gaps = queue.gaps.report(decision, 10, &mut Vec::new());
            assert_eq!(gaps[0]["outcome"], reason);
            assert_eq!(gaps[0]["end_ms"], expected_at as f64);
            assert_eq!(gaps[0]["included_in_video"], false);
        }
    }

    #[test]
    fn live_resume_does_not_backdate_frames_into_a_gap_or_touch_an_open_gap() {
        let mut queue = FrameQueue::default();
        let mut video = VideoFrames::first(image(10), true);
        queue.gaps.pause(ms(100), "hidden");
        assert_eq!(queue.gaps.next_tick(video.next_tick(), 10), None);
        queue.push(ms(501), 10, image(20));
        let tick = queue.gaps.next_tick(video.next_tick(), 10).unwrap();
        assert_eq!(tick, 6);
        video
            .write_at(tick, queue.take(tick, None), |_, _| Ok(()))
            .unwrap();
        queue.gaps.pause(ms(810), "minimized");
        queue.push(ms(835), 10, image(30));
        let stop = Stop {
            at: ms(850),
            reason: "duration",
        };
        video.drain(&mut queue, stop, 10, |_, _| Ok(())).unwrap();
        assert_eq!(video.points, [0, 6, 7, 8]);
        assert_eq!(video.last, image(20));
    }

    #[test]
    fn a_real_frame_just_before_close_cannot_collapse_a_long_gap() {
        let mut queue = FrameQueue::default();
        let mut video = VideoFrames::first(image(10), true);
        queue.gaps.pause(ms(200), "hidden");
        queue.push(ms(2010), 10, image(20));
        let stop = Stop {
            at: ms(2011),
            reason: "source_ended",
        };
        video.drain(&mut queue, stop, 10, |_, _| Ok(())).unwrap();
        assert_eq!(video.points, [0, 1, 21]);
        assert_eq!(video.last, image(20));
    }

    #[test]
    fn a_slow_encoder_waits_for_a_retained_post_gap_image() {
        let mut queue = FrameQueue::default();
        queue.gaps.pause(ms(100), "hidden");
        for n in 1..=130 {
            queue.push(ms(1000 + n * 100), 10, image(n as u8));
        }
        let tick = queue.next_tick(1, 10).unwrap();
        assert_eq!(tick, 21);
        assert_eq!(queue.take(tick, None), Some(image(11)));
    }

    #[cfg(windows)]
    #[test]
    fn input_stays_suspended_until_verified_and_notices_sub_poll_gaps() {
        let mut gaps = WindowGaps::default();
        let mut seen = 0;
        assert_eq!(gaps.suspend_input(&mut seen), None);
        gaps.pause(ms(1), "hidden");
        assert_eq!(gaps.suspend_input(&mut seen), Some(ms(1)));
        assert_eq!(gaps.suspend_input(&mut seen), Some(ms(1)));
        gaps.resume(ms(9));
        assert_eq!(gaps.suspend_input(&mut seen), None);
        gaps.pause(ms(10), "minimized");
        gaps.resume(ms(11));
        assert_eq!(gaps.suspend_input(&mut seen), Some(ms(10)));
        assert_eq!(gaps.suspend_input(&mut seen), None);
    }

    #[test]
    fn static_wgc_uses_first_frame_to_window_end_even_when_encoder_opens_late() {
        // No FrameArrived events during 3.45 s of verified static display.
        // Neither the startup before frame 0 nor the delayed drain counts.
        let mut queue = FrameQueue {
            observed: 1,
            ended_at: Some(ms(3450)),
            ..Default::default()
        };
        let stop = Stop::first(ms(4700), queue.ended_at, None, None).unwrap();
        assert_eq!(stop.reason, "source_ended");
        assert_eq!(stop.at, ms(3450));
        assert!(!queue.ready(ms(4700), None, false));
        let mut video = VideoFrames::first(image(42), true);
        video
            .drain(&mut queue, stop, 30, |img, _| {
                assert_eq!(img.get_pixel(0, 0)[0], 42);
                Ok(())
            })
            .unwrap();
        assert_eq!(video.points, (0..104).collect::<Vec<_>>());
        assert_eq!((queue.observed, video.holds, video.changes), (1, 103, 0));
    }

    #[test]
    fn six_observations_before_a_late_encoder_keep_their_original_times_and_final_frame() {
        let mut queue = FrameQueue {
            observed: 1,
            ..Default::default()
        };
        for (time, value) in [(5, 10), (7, 10), (100, 20), (101, 20), (3445, 30)] {
            queue.push(ms(time), 30, image(value));
        }
        let stop = Stop::first(ms(3550), Some(ms(3450)), None, None).unwrap();
        let mut video = VideoFrames::first(image(10), true);
        let mut pixels = vec![10];
        video
            .drain(&mut queue, stop, 30, |img, pts| {
                assert_eq!(pts, pixels.len() as i64);
                pixels.push(img.get_pixel(0, 0)[0]);
                Ok(())
            })
            .unwrap();
        assert_eq!(pixels.len(), 104);
        assert_eq!(&pixels[0..3], &[10, 10, 10]);
        assert!(pixels[3..103].iter().all(|&v| v == 20));
        assert_eq!(pixels[103], 30);
        assert_eq!((queue.observed, video.holds, video.changes), (6, 99, 2));
        assert_eq!(queue.last_at, ms(3445));
    }

    #[test]
    fn live_and_delayed_drains_agree_including_the_last_partial_tick() {
        let mut video = VideoFrames::first(image(10), true);
        let mut queue = FrameQueue::default();
        let mut seen = vec![10];
        let mut encode = |img: &RgbaImage, _: i64| {
            seen.push(img.get_pixel(0, 0)[0]);
            Ok(())
        };
        queue.push(ms(56), 30, image(20));
        assert!(wake_at(1, 30) < ms(70));
        video.write_at(1, queue.take(1, None), &mut encode).unwrap();
        queue.push(ms(96), 30, image(30));
        let stop = Stop::first(ms(150), Some(ms(99)), None, None).unwrap();
        video.drain(&mut queue, stop, 30, encode).unwrap();
        assert_eq!(seen, [10, 10, 30]);
        assert_eq!((video.holds, video.changes), (1, 1));

        let mut delayed = VideoFrames::first(image(10), true);
        let mut backlog = FrameQueue::default();
        backlog.push(ms(56), 30, image(20));
        backlog.push(ms(96), 30, image(30));
        let mut replay = vec![10];
        delayed
            .drain(&mut backlog, stop, 30, |img, _| {
                replay.push(img.get_pixel(0, 0)[0]);
                Ok(())
            })
            .unwrap();
        assert_eq!(seen, replay);
        assert_eq!(video.points, delayed.points);
    }

    #[test]
    fn capture_duration_rounds_up_once_at_all_supported_rates() {
        for fps in 1..=crate::screenplay::MAX_FPS {
            for elapsed in [ms(1), ms(100), ms(999), ms(1000), ms(3450), ms(30001)] {
                let end = Stop::first(ms(60000), Some(elapsed), None, None).unwrap();
                let output = end.frames(fps) as u128 * 1_000_000_000;
                let actual = elapsed.as_nanos() * u128::from(fps);
                assert!(output >= actual && output - actual < 1_000_000_000);
            }
        }
    }

    #[test]
    fn duration_interrupt_and_source_end_use_the_earliest_cutoff() {
        let limit = Some(ms(100));
        let ended = Some(ms(180));
        assert_eq!(Stop::first(ms(50), ended, limit, None), None);
        let stop = Stop::first(ms(900), ended, limit, Some(ms(105))).unwrap();
        assert_eq!((stop.reason, stop.frames(30)), ("duration", 3));
        let early = Stop::first(ms(900), ended, limit, Some(ms(10))).unwrap();
        assert_eq!((early.reason, early.frames(30)), ("interrupted", 1));
        let mut queue = FrameQueue::default();
        queue.push(ms(90), 30, image(20));
        queue.push(ms(101), 30, image(30));
        let mut video = VideoFrames::first(image(10), true);
        video.drain(&mut queue, stop, 30, |_, _| Ok(())).unwrap();
        assert_eq!(video.last, image(20));
        assert_eq!(video.points, [0, 1, 2]);
    }

    #[test]
    fn encoder_errors_do_not_count_a_failed_image_as_output() {
        let mut video = VideoFrames::first(image(10), true);
        let result = video.write_at(1, Some(image(20)), |_, _| anyhow::bail!("encoder failed"));
        assert!(result.is_err());
        assert_eq!(video.points, [0]);
        assert_eq!(video.last, image(10));
        assert_eq!((video.holds, video.changes), (0, 0));
    }

    #[test]
    fn hidden_window_freezes_seven_seconds_and_requires_later_proof() {
        let mut queue = FrameQueue::default();
        queue.push(ms(6998), 30, image(20));
        queue.hidden_at = Some(ms(7000));
        assert!(!queue.ready(ms(7010), None, false));
        assert!(queue.confirmed_hide_wait().is_err());
        // A duration limit during WebView cleanup cannot authorize publication.
        let limit = Some(ms(7300));
        let stop = Stop::first(ms(7500), queue.cutoff(), limit, None).unwrap();
        assert_eq!((stop.at, stop.reason), (ms(7000), "source_ended"));
        queue.ended_at = Some(ms(7750));
        assert_eq!(queue.confirmed_hide_wait().unwrap(), Some(ms(750)));
        assert_eq!(
            Stop::first(ms(9000), queue.cutoff(), limit, None),
            Some(stop)
        );
        let mut video = VideoFrames::first(image(10), true);
        video.drain(&mut queue, stop, 30, |_, _| Ok(())).unwrap();
        assert_eq!(video.points.len(), 210);
        assert_eq!(video.last, image(20));
        assert_eq!((video.holds, video.changes), (208, 1));
    }

    #[test]
    fn slow_shutdown_keeps_the_quit_sequence_and_excludes_the_hidden_interval() {
        // Encoder startup and a long WebView shutdown must not move the
        // trigger, the confirmation UI, or the last visible partial tick.
        let mut queue = FrameQueue {
            observed: 1,
            ..Default::default()
        };
        for (at, pixel) in [(7050, 20), (9440, 30), (9910, 40), (10012, 50)] {
            queue.push(ms(at), 30, image(pixel));
        }
        queue.hidden_at = Some(ms(10013));
        let cutoff = Stop::first(ms(10013), queue.cutoff(), None, None).unwrap();
        assert!(queue.confirmed_hide_wait().is_err());
        queue.ended_at = Some(ms(18488));
        assert_eq!(queue.confirmed_hide_wait().unwrap(), Some(ms(8475)));
        let stop = Stop::first(ms(19000), queue.cutoff(), Some(ms(15000)), Some(ms(16000)));
        assert_eq!(stop, Some(cutoff));
        assert_eq!((cutoff.at, cutoff.reason), (ms(10013), "source_ended"));

        let mut video = VideoFrames::first(image(10), true);
        let mut changes = vec![(0, 10)];
        video
            .drain(&mut queue, cutoff, 30, |img, pts| {
                let pixel = img.get_pixel(0, 0)[0];
                if changes.last().unwrap().1 != pixel {
                    changes.push((pts, pixel));
                }
                Ok(())
            })
            .unwrap();
        assert_eq!(
            changes,
            [(0, 10), (212, 20), (284, 30), (298, 40), (300, 50)]
        );
        assert_eq!(video.points.len(), 301);
        assert_eq!(video.points.len() - video.holds, queue.observed);
    }

    #[test]
    fn readiness_rejects_expired_interrupted_and_failed_captures() {
        let mut queue = FrameQueue::default();
        assert!(queue.ready(ms(500), Some(ms(501)), false));
        assert!(!queue.ready(ms(500), Some(ms(500)), false));
        assert!(!queue.ready(ms(500), None, true));
        queue.error = Some("capture failed".into());
        assert!(!queue.ready(ms(500), None, false));
    }

    #[test]
    fn one_frame_take_retains_initial_ready_frame() {
        let mut queue = FrameQueue {
            observed: 1,
            hidden_at: Some(ms(500)),
            ..Default::default()
        };
        queue.push(ms(200), 1, image(20));
        let stop = Stop::first(ms(600), queue.cutoff(), None, None).unwrap();
        assert_eq!(stop.frames(1), 1);

        let mut video = VideoFrames::first(image(10), true);
        let mut encoded = Vec::new();
        video
            .drain(&mut queue, stop, 1, |img, pts| {
                encoded.push((pts, img.get_pixel(0, 0)[0]));
                Ok(())
            })
            .unwrap();
        assert!(encoded.is_empty());
        assert_eq!(video.points, [0]);
        assert_eq!(video.last, image(10));
        assert_eq!((video.holds, video.changes), (0, 0));
    }

    #[test]
    fn overload_bounds_backlog_and_does_not_move_a_late_change_into_the_gap() {
        let mut queue = FrameQueue::default();
        for n in 1..=200 {
            queue.push(ms(n * 100), 10, image(n as u8));
        }
        assert_eq!(queue.pending.len(), 120);
        assert_eq!(queue.observed, 200);
        assert!(queue.take(80, None).is_none());
        assert_eq!(queue.take(81, None), Some(image(81)));
        assert_eq!(queue.take(200, None), Some(image(200)));
    }
}
