// SPDX-License-Identifier: MPL-2.0
//! Relative mouse. The native view supplies only contacts that began outside pad buttons.
//! Distances are screen points/dp. Viewport mapping remains with the embedded player.
use super::*;

const SLOP: f64 = 4.;
const SCROLL_STEP: f64 = 22.;
const HOLD_MS: u64 = 350;

#[derive(Default)]
struct Gesture {
    count: u32,
    peak: u32,
    started: u64,
    last_time: u64,
    last: [f64; 2],
    moving: bool,
    dragging: bool,
    scroll: f64,
}

pub(super) struct Trackpad {
    cursor: [f64; 2],
    gesture: Gesture,
    pub enabled: bool,
}

impl Default for Trackpad {
    fn default() -> Self {
        Self {
            cursor: [0.5; 2],
            gesture: Gesture::default(),
            enabled: false,
        }
    }
}

impl Trackpad {
    pub fn cancel(&mut self) {
        self.gesture = Gesture::default();
    }

    pub fn command(&mut self, q: &Value, pointer: &mut InputFrame) -> Result<Value> {
        let phase = q["phase"].as_str().context("trackpad phase required")?;
        if phase == "disable" {
            *self = Self::default();
            pointer.buttons_down = 0;
            return Ok(json!({}));
        }
        let size = |key: &str| -> Result<f64> {
            let v = q[key].as_f64().context("missing trackpad size")?;
            ensure!((1.0..=16384.0).contains(&v), "invalid trackpad size");
            Ok(v)
        };
        let view = [size("width")?, size("height")?];
        let pixels = [size("pixelWidth")?, size("pixelHeight")?];
        let mut arm = false;
        let mut pulse = 0;
        match phase {
            "sync" | "cancel" => {
                self.enabled = true;
                self.cancel();
            }
            "hold" if self.enabled => {
                let g = &mut self.gesture;
                if g.count == 1 && g.peak == 1 && !g.moving {
                    g.dragging = true;
                }
            }
            "sample" if self.enabled => {
                let n = u32::try_from(q["count"].as_u64().context("trackpad contact count")?)?;
                let time = q["ms"].as_u64().context("trackpad timestamp")?;
                let pos = [
                    q["x"].as_f64().context("trackpad x")?,
                    q["y"].as_f64().context("trackpad y")?,
                ];
                ensure!(pos.iter().all(|x| x.is_finite()), "invalid contact");
                let g = &mut self.gesture;
                if n == 0 {
                    if !g.moving && !g.dragging && time.saturating_sub(g.started) < HOLD_MS {
                        pulse = match g.peak {
                            1 => buttons::MOUSE_LEFT,
                            2 => buttons::MOUSE_RIGHT,
                            _ => 0,
                        };
                    }
                    self.cancel();
                } else if n != g.count {
                    // A new centroid must never move the cursor or scroll. After a
                    // two-finger gesture ignore the last finger until it lifts.
                    if g.count == 0 {
                        g.started = time;
                        arm = n == 1;
                    }
                    if g.dragging && n > 1 {
                        g.dragging = false;
                        g.moving = true;
                    }
                    g.peak = g.peak.max(n);
                    g.count = n;
                    g.last = pos;
                    g.last_time = time;
                } else {
                    let delta = [pos[0] - g.last[0], pos[1] - g.last[1]];
                    let distance = delta[0].hypot(delta[1]);
                    if g.moving || g.dragging || distance > SLOP {
                        let dt = time.saturating_sub(g.last_time).max(1) as f64;
                        g.last = pos;
                        g.last_time = time;
                        g.moving = true;
                        if g.peak == 1 {
                            // Slow strokes allow sub-point adjustment. Fast swipes cross a wide display.
                            let gain = 0.65 + 1.55 * (distance / dt / 1.25).min(1.);
                            for i in 0..2 {
                                self.cursor[i] =
                                    (self.cursor[i] + delta[i] * gain / view[i]).clamp(0., 1.);
                            }
                        } else if n == 2 && g.peak == 2 {
                            g.scroll += delta[1];
                            if g.scroll.abs() >= SCROLL_STEP {
                                pulse = if g.scroll < 0. {
                                    buttons::WHEEL_UP
                                } else {
                                    buttons::WHEEL_DOWN
                                };
                                g.scroll %= SCROLL_STEP;
                            }
                        }
                    }
                }
            }
            _ => anyhow::bail!("inactive or invalid trackpad request"),
        }
        let xy = [0, 1].map(|i| (self.cursor[i] * pixels[i]).min(pixels[i] - 1.) as i32);
        pointer.pointer_x = xy[0];
        pointer.pointer_y = xy[1];
        pointer.buttons_down = if self.gesture.dragging {
            buttons::MOUSE_LEFT
        } else {
            0
        };
        pointer.buttons_pressed = pulse;
        Ok(json!({"x":xy[0],"y":xy[1],"dragging":self.gesture.dragging,
            "holdMs": if arm {HOLD_MS} else {0}, "pressed":pulse}))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(m: &mut MobileInput, phase: &str, n: u32, x: f64, y: f64, t: u64) -> Output {
        m.command(
            &json!({"kind":"trackpad","phase":phase,"count":n,"x":x,"y":y,"ms":t,
            "width":800,"height":400,"pixelWidth":1600,"pixelHeight":800}),
        )
        .unwrap()
    }
    fn setup() -> MobileInput {
        let dir = tempfile::tempdir().unwrap();
        let mut m = MobileInput::load(dir.path().join("input.json")).unwrap();
        let out = send(&mut m, "sync", 0, 0., 0., 0);
        assert_eq!((out.frame.pointer_x, out.frame.pointer_y), (800, 400));
        m
    }

    #[test]
    fn relative_hover_lift_and_tap_are_distinct() {
        let mut m = setup();
        send(&mut m, "sample", 1, 10., 10., 20);
        let p = send(&mut m, "sample", 1, 110., 90., 240).frame;
        assert!(p.pointer_x > 800 && p.pointer_y > 400);
        assert_eq!(p.buttons_down | p.buttons_pressed, 0);
        let up = send(&mut m, "sample", 0, 0., 0., 270).frame;
        assert_eq!(up.buttons_pressed, 0);
        send(&mut m, "sample", 1, 500., 60., 300);
        send(&mut m, "sample", 1, 501., 61., 315);
        let click = send(&mut m, "sample", 0, 0., 0., 370);
        assert_eq!(
            (click.frame.pointer_x, click.frame.pointer_y),
            (p.pointer_x, p.pointer_y)
        );
        assert_eq!(click.frame.buttons_pressed, buttons::MOUSE_LEFT);
        assert_eq!(
            click.sources.keyboard_pointer.buttons_pressed,
            buttons::MOUSE_LEFT
        );
        assert_eq!(
            m.command(&json!({"kind":"poll"}))
                .unwrap()
                .frame
                .buttons_pressed,
            0
        );
        send(&mut m, "sample", 1, 0., 400., 401);
        let edge = send(&mut m, "sample", 1, 800., 0., 410).frame;
        assert_eq!((edge.pointer_x, edge.pointer_y), (1599, 0));
    }

    #[test]
    fn right_click_and_wheel_do_not_move_or_click_left() {
        let mut m = setup();
        send(&mut m, "sample", 1, 50., 40., 0);
        send(&mut m, "sample", 2, 200., 180., 10);
        send(&mut m, "sample", 1, 100., 100., 40);
        let tap = send(&mut m, "sample", 0, 0., 0., 60).frame;
        assert_eq!(tap.buttons_pressed, buttons::MOUSE_RIGHT);
        assert_eq!((tap.pointer_x, tap.pointer_y), (800, 400));
        send(&mut m, "sample", 2, 100., 100., 80);
        for (y, bit) in [(73., buttons::WHEEL_UP), (105., buttons::WHEEL_DOWN)] {
            let wheel = send(&mut m, "sample", 2, 100., y, 110).frame;
            assert_eq!(wheel.buttons_pressed, bit);
            assert_eq!(wheel.buttons_down, 0);
        }
        send(&mut m, "sample", 1, 180., 125., 125);
        let up = send(&mut m, "sample", 0, 0., 0., 140).frame;
        assert_eq!(
            (up.buttons_pressed, up.pointer_x, up.pointer_y),
            (0, 800, 400)
        );
    }

    #[test]
    fn drag_cancel_modal_and_direct_touch_release() {
        let mut m = setup();
        for phase in ["cancel", "show", "reset", "sample"] {
            send(&mut m, "sample", 1, 120., 80., 1);
            let down = send(&mut m, "hold", 1, 0., 0., 352);
            assert_eq!(down.frame.buttons_down, buttons::MOUSE_LEFT);
            let drag = send(&mut m, "sample", 1, 170., 90., 385).frame;
            assert_eq!(drag.buttons_down, buttons::MOUSE_LEFT);
            assert!(drag.pointer_x > 800);
            if phase == "show" || phase == "reset" {
                m.command(&json!({"kind":phase})).unwrap();
                if phase == "show" {
                    m.command(&json!({"kind":"close"})).unwrap();
                }
            } else {
                send(&mut m, phase, 0, 0., 0., 400);
            }
            let released = send(&mut m, "hold", 0, 0., 0., 455).frame;
            assert_eq!(released.buttons_down | released.buttons_pressed, 0);
        }
        send(&mut m, "disable", 0, 0., 0., 500);
        let touch = m
            .command(&json!({"kind":"pointer","x":39,"y":49,"down":buttons::MOUSE_LEFT}))
            .unwrap();
        assert_eq!(
            (
                touch.frame.pointer_x,
                touch.frame.pointer_y,
                touch.frame.buttons_down
            ),
            (39, 49, buttons::MOUSE_LEFT)
        );
    }
}
