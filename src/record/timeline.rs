//! Monotonic capture time is independent of encoder startup and throughput.
use std::collections::VecDeque;
use std::time::Duration;

use image::RgbaImage;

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
            (ended, "source_ended"),
            (limit, "duration"),
            (interrupted, "interrupted"),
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
    pub ended_at: Option<Duration>,
    pub error: Option<String>,
}

impl FrameQueue {
    // Stop the video and input timeline at first hide. The worker must still
    // prove destruction before the recorder is allowed to publish the take.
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
            && !interrupted
            && limit.is_none_or(|max| now < max)
    }

    pub fn push(&mut self, at: Duration, fps: u32, image: RgbaImage) {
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
        self.points.len() as i64
    }

    pub fn write(
        &mut self,
        fresh: Option<RgbaImage>,
        encode: impl FnOnce(&RgbaImage, i64) -> anyhow::Result<()>,
    ) -> anyhow::Result<()> {
        let tick = self.next_tick();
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
        while self.next_tick() < count {
            let tick = self.next_tick();
            let terminal = (tick + 1 == count).then_some(stop.at);
            self.write(queue.take(tick, terminal), &mut encode)?;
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
        video.write(queue.take(1, None), &mut encode).unwrap();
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
        let result = video.write(Some(image(20)), |_, _| anyhow::bail!("encoder failed"));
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
