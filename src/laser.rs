//! Optional physical pointer guidance. Hooks only update a short trail; the
//! HUD and video encoder render snapshots without holding the input lock.
use crate::desktop::{Observation, Rect};
use std::{
    collections::VecDeque,
    sync::{Arc, Mutex, OnceLock},
    time::{Duration, Instant},
};
use tiny_skia::{LineCap, Paint, PathBuilder, Pixmap, Stroke, Transform};

// Shared by native backends that supply absolute desktop coordinates.
pub(crate) fn pixel_delta(previous: (i32, i32), current: (i32, i32)) -> (i32, i32) {
    (
        current.0.saturating_sub(previous.0),
        current.1.saturating_sub(previous.1),
    )
}

const FADE: f32 = 0.85;
const RETAIN: Duration = Duration::from_secs(3);
#[derive(Clone, Copy)]
struct Sample {
    x: i32,
    y: i32,
    at: Instant,
}

#[derive(Default)]
struct Trail {
    pending: Option<(i32, i32, Rect)>,
    bounds: Option<Rect>,
    points: VecDeque<Sample>,
    released: Option<Instant>,
}

impl Trail {
    fn begin(&mut self, x: i32, y: i32, bounds: Rect, now: Instant) {
        if self.bounds.is_some() {
            return;
        }
        self.points.clear();
        self.bounds = Some(bounds);
        self.released = None;
        self.points.push_back(Sample { x, y, at: now });
    }
    fn motion(&mut self, dx: i32, dy: i32, now: Instant) -> bool {
        let Some(b) = self.bounds else { return false };
        let last = *self.points.back().unwrap();
        let x = last
            .x
            .saturating_add(dx)
            .clamp(b.x, b.x + b.width as i32 - 1);
        let y = last
            .y
            .saturating_add(dy)
            .clamp(b.y, b.y + b.height as i32 - 1);
        if (last.x, last.y) != (x, y) {
            if now.duration_since(last.at) > Duration::from_millis(100) {
                self.points.push_back(Sample { at: now, ..last });
            }
            self.points.push_back(Sample { x, y, at: now });
            while self.points.len() > 512 {
                self.points.pop_front();
            }
        }
        true
    }
    fn release(&mut self, now: Instant) {
        self.pending = None;
        if self.bounds.take().is_some() {
            self.released = Some(now);
        }
    }
    fn snapshot(&self, now: Instant, video: bool) -> Option<Snapshot> {
        let last = self.points.back()?;
        let age = self
            .released
            .map_or(Duration::ZERO, |t| now.saturating_duration_since(t));
        if age >= RETAIN || (!video && age.as_secs_f32() >= FADE) {
            return None;
        }
        // Preserve the release gesture for the next 1 Hz model frame.
        let time = if video {
            self.released.unwrap_or(now)
        } else {
            now
        };
        let mut points: Vec<_> = self
            .points
            .iter()
            .rev()
            .take_while(|p| time.saturating_duration_since(p.at).as_secs_f32() < FADE)
            .copied()
            .collect();
        points.reverse();
        Some(Snapshot {
            points,
            head: *last,
            time,
            alpha: if video {
                1.0
            } else {
                1.0 - age.as_secs_f32() / FADE
            },
        })
    }
}

/// Optional per-desktop capability. Only a native HUD can bind it, before
/// input monitoring starts. No pointer state is allocated in default sessions.
#[derive(Default)]
pub struct LaserPointer(OnceLock<Arc<Pointer>>);

impl LaserPointer {
    pub(crate) fn bind(&self) -> Arc<Pointer> {
        self.0.get_or_init(Arc::default).clone()
    }

    pub(crate) fn session(&self) -> Option<&Arc<Pointer>> {
        self.0.get()
    }
}

// Brain::open is synchronous. Pass the handle through that call only, then
// the live client owns its clone across awaits and connection rotations.
tokio::task_local! {
    pub(crate) static OPENING: Arc<Pointer>;
}

#[derive(Default)]
pub(crate) struct Pointer(Mutex<State>);

#[derive(Default)]
struct State {
    trail: Trail,
    revision: u64,
    suspended: usize,
    wake: Option<Arc<dyn Fn() + Send + Sync>>,
}

impl Pointer {
    fn state(&self) -> std::sync::MutexGuard<'_, State> {
        self.0.lock().unwrap_or_else(|e| e.into_inner())
    }

    pub(crate) fn set_wake(&self, wake: Option<Arc<dyn Fn() + Send + Sync>>) {
        let mut state = self.state();
        state.wake = wake;
        state.trail = Trail::default();
    }

    // A physical press can precede the platform's held-key snapshot. Until
    // confirmed, neither draw a mark nor intercept motion. Backends with
    // authoritative press events can confirm immediately.
    pub(crate) fn arm(&self, x: i32, y: i32, bounds: Rect) -> bool {
        let mut state = self.state();
        if state.suspended != 0 || state.wake.is_none() || bounds.width == 0 || bounds.height == 0 {
            return false;
        }
        state.trail.pending = Some((x, y, bounds));
        true
    }

    #[cfg(test)]
    pub(crate) fn begin(&self, x: i32, y: i32, bounds: Rect) -> bool {
        self.arm(x, y, bounds) && self.confirm_hold(true)
    }

    pub(crate) fn confirm_hold(&self, held: bool) -> bool {
        let mut state = self.state();
        if !held {
            if state.trail.bounds.is_some() {
                state.trail = Trail::default();
            }
            return false;
        }
        let Some((x, y, bounds)) = state.trail.pending.take() else {
            return state.trail.bounds.is_some();
        };
        state.trail.begin(x, y, bounds, Instant::now());
        state.revision = state.revision.wrapping_add(1);
        let wake = state.wake.clone();
        drop(state);
        if let Some(wake) = wake {
            wake();
        }
        true
    }

    pub(crate) fn active(&self) -> bool {
        self.state().trail.bounds.is_some()
    }

    pub(crate) fn motion(&self, dx: i32, dy: i32) -> bool {
        let mut state = self.state();
        if !state.trail.motion(dx, dy, Instant::now()) {
            return false;
        }
        state.revision = state.revision.wrapping_add(1);
        true
    }

    pub(crate) fn release(&self) {
        self.state().trail.release(Instant::now());
    }

    pub(crate) fn cancel(&self) {
        self.state().trail = Trail::default();
    }

    pub(crate) fn suspend(self: &Arc<Self>) -> Suspension {
        let mut state = self.state();
        state.suspended += 1;
        state.trail = Trail::default();
        Suspension(self.clone())
    }

    pub(crate) fn local(&self) -> Option<Snapshot> {
        self.state().trail.snapshot(Instant::now(), false)
    }

    pub(crate) fn video(&self) -> Option<(u64, Snapshot)> {
        let state = self.state();
        Some((state.revision, state.trail.snapshot(Instant::now(), true)?))
    }
}

/// A cancelled review or click future drops the guard, too. Resuming still
/// requires a new physical key-down.
pub(crate) struct Suspension(Arc<Pointer>);
impl Drop for Suspension {
    fn drop(&mut self) {
        self.0.state().suspended -= 1;
    }
}

pub(crate) struct Snapshot {
    points: Vec<Sample>,
    head: Sample,
    time: Instant,
    alpha: f32,
}
impl Snapshot {
    pub fn layer(&self) -> Option<(Pixmap, Rect)> {
        let (mut x, mut y) = (self.head.x, self.head.y);
        let (mut right, mut bottom) = (x, y);
        for p in &self.points {
            x = x.min(p.x);
            y = y.min(p.y);
            right = right.max(p.x);
            bottom = bottom.max(p.y);
        }
        let b = Rect {
            x: x - 24,
            y: y - 24,
            width: (right - x + 49) as u32,
            height: (bottom - y + 49) as u32,
        };
        let mut pix = Pixmap::new(b.width, b.height)?;
        self.draw(&mut pix.as_mut(), b, 1.0);
        Some((pix, b))
    }
    fn draw(&self, pix: &mut tiny_skia::PixmapMut<'_>, b: Rect, min_dot_scale: f32) {
        let sx = pix.width() as f32 / b.width as f32;
        let sy = pix.height() as f32 / b.height as f32;
        let xy = |p: Sample| ((p.x - b.x) as f32 * sx, (p.y - b.y) as f32 * sy);
        let scale = sx.min(sy).max(0.65);
        let mut paint = Paint {
            anti_alias: true,
            ..Default::default()
        };
        for pair in self.points.windows(2) {
            let (x, y) = xy(pair[0]);
            let (u, v) = xy(pair[1]);
            let a = 1.0
                - self
                    .time
                    .saturating_duration_since(pair[0].at)
                    .as_secs_f32()
                    / FADE;
            let mut path = PathBuilder::new();
            path.move_to(x, y);
            path.line_to(u, v);
            paint.set_color_rgba8(255, 22, 46, (230.0 * a) as u8);
            let stroke = Stroke {
                width: (2.0 + 5.0 * a) * scale,
                line_cap: LineCap::Round,
                ..Default::default()
            };
            if let Some(path) = path.finish() {
                pix.stroke_path(&path, &paint, &stroke, Transform::identity(), None);
            }
        }
        let (x, y) = xy(self.head);
        let dot_scale = scale.max(min_dot_scale);
        for (radius, g, b, a) in [
            (19.0, 0, 30, 40.0),
            (13.0, 0, 30, 92.0),
            (9.0, 255, 255, 255.0),
            (7.0, 0, 25, 255.0),
            (2.5, 240, 245, 255.0),
        ] {
            paint.set_color_rgba8(255, g, b, (a * self.alpha) as u8);
            if let Some(path) = PathBuilder::from_circle(x, y, radius * dot_scale) {
                pix.fill_path(
                    &path,
                    &paint,
                    tiny_skia::FillRule::Winding,
                    Transform::identity(),
                    None,
                );
            }
        }
    }
    // Do not mutate the source observation shared with verification.
    pub fn composite(&self, obs: &mut Observation, video_limit: u32) {
        let frame = Arc::make_mut(&mut obs.frame);
        let (w, h) = frame.dimensions();
        if let Some(mut pix) = tiny_skia::PixmapMut::from_bytes(frame.as_mut(), w, h) {
            // Keep the dot legible after JPEG downscaling, even with no trail.
            let reduction = (w.max(h) as f32 / video_limit as f32).max(1.0);
            self.draw(&mut pix, obs.bounds, reduction);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    const SCREEN: Rect = Rect {
        x: -400,
        y: 0,
        width: 1600,
        height: 900,
    };

    #[test]
    fn only_a_confirmed_physical_hold_can_redirect_motion() {
        let p = LaserPointer::default().bind();
        p.set_wake(Some(Arc::new(|| {})));
        assert!(!p.confirm_hold(true));
        assert!(p.arm(0, 10, SCREEN));
        assert!(!p.confirm_hold(false));
        assert!(!p.motion(10, 0));
        assert!(p.local().is_none() && p.video().is_none());
        assert!(p.confirm_hold(true));
        assert!(p.motion(10, 0));
        assert!(p.confirm_hold(true));
        assert!(!p.confirm_hold(false));
        assert!(!p.confirm_hold(true));
        assert!(p.arm(0, 10, SCREEN));
        p.release();
        assert!(!p.confirm_hold(true));
        assert!(p.arm(0, 10, SCREEN));
        p.cancel();
        assert!(!p.confirm_hold(true));
        assert!(p.arm(0, 10, SCREEN));
        drop(p.suspend());
        assert!(!p.confirm_hold(true));
    }

    #[test]
    fn one_to_one_motion_does_not_accumulate_distance_from_origin() {
        let mut pen = Trail::default();
        let now = Instant::now();
        pen.begin(0, 50, SCREEN, now);
        let mut last = (0, 50);
        for x in (1..=300).chain((0..300).rev()) {
            let current = (x, 50);
            let (dx, dy) = pixel_delta(last, current);
            pen.motion(dx, dy, now);
            let head = pen.points.back().unwrap();
            assert_eq!((head.x, head.y), current);
            last = current;
        }
    }

    #[test]
    fn hold_repeat_release_and_expiration() {
        let mut pen = Trail::default();
        let t = Instant::now();
        assert!(!pen.motion(20, 20, t));
        pen.begin(-200, 20, SCREEN, t);
        pen.motion(15, 10, t);
        pen.begin(900, 200, SCREEN, t);
        let s = pen.snapshot(t, false).unwrap();
        assert_eq!((s.head.x, s.head.y), (-185, 30));
        pen.motion(3000, -100, t);
        let s = pen.snapshot(t, false).unwrap();
        assert_eq!((s.head.x, s.head.y), (1199, 0));
        pen.release(t);
        assert!(!pen.motion(1, 1, t));
        assert!(
            pen.snapshot(t + Duration::from_millis(500), false)
                .unwrap()
                .alpha
                < 0.5
        );
        assert!(pen.snapshot(t + Duration::from_secs(1), false).is_none());
        assert!(pen.snapshot(t + Duration::from_secs(1), true).is_some());
        assert!(pen.snapshot(t + RETAIN, true).is_none());
    }

    #[test]
    fn transparent_layer_and_stationary_head() {
        let mut pen = Trail::default();
        let t = Instant::now();
        pen.begin(0, 100, SCREEN, t);
        pen.motion(100, 0, t);
        let (pix, b) = pen.snapshot(t, false).unwrap().layer().unwrap();
        assert_eq!(pix.pixel(0, 0).unwrap().alpha(), 0);
        assert!(
            pix.pixel((50 - b.x) as u32, (100 - b.y) as u32)
                .unwrap()
                .red()
                > 150
        );
        let idle = pen.snapshot(t + Duration::from_secs(2), false).unwrap();
        assert!(idle.points.is_empty());
        let (pix, _) = idle.layer().unwrap();
        assert_eq!(pix.pixel(24, 24).unwrap().alpha(), 255);
    }

    #[test]
    fn session_isolation_and_nested_safety_guards_require_a_fresh_press() {
        let cap = LaserPointer::default();
        assert!(cap.session().is_none());
        let p = cap.bind();
        assert!(!p.begin(0, 10, SCREEN));
        p.set_wake(Some(Arc::new(|| {})));
        assert!(p.begin(0, 10, SCREEN));
        assert!(LaserPointer::default().bind().video().is_none());
        let confirm = p.suspend();
        let calm = p.suspend();
        assert!(!p.active() && p.video().is_none());
        assert!(!p.motion(1, 2));
        drop(confirm);
        assert!(!p.begin(0, 10, SCREEN));
        drop(calm);
        assert!(!p.active());
        assert!(p.begin(0, 10, SCREEN));
        p.set_wake(None);
        assert!(!p.active() && p.video().is_none());
        assert!(!p.begin(0, 10, SCREEN));
    }
}
