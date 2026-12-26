use super::{
    acquire_lock,
    activity::{self, Scene},
    lock_path, native_timeout, Result,
};
use std::{
    fs::File,
    thread,
    time::{Duration, Instant},
};

const POLL: Duration = Duration::from_millis(120);
const SETTLE: Duration = Duration::from_secs(3);
// In a real GD2 shutdown the window can linger for another 12-13 s after
// the manager exits. If GD2 exits sooner its new snapshot resets this to
// SETTLE. An editor kept open by a user must not block builds indefinitely.
const SIM_EXIT: Duration = Duration::from_secs(15);

pub(super) struct Permit {
    pub file: File,
    pub scene: Scene,
    pub waited_ms: u64,
    pub editor_wait_ms: u64,
}

#[derive(Default)]
struct Quiet {
    previous: Option<Scene>,
    until: Option<Instant>,
}

impl Quiet {
    fn conflict(&mut self, scene: &Scene, now: Instant) -> Option<&'static str> {
        if self.previous.as_ref().is_some_and(|p| p != scene) {
            let engine_exit = self
                .previous
                .as_ref()
                .is_some_and(|p| !p.simulators.is_empty())
                && scene.simulators.is_empty()
                && !scene.editors.is_empty();
            self.until = Some(now + if engine_exit { SIM_EXIT } else { SETTLE });
        }
        self.previous = Some(scene.clone());
        scene.conflict().or_else(|| {
            self.until
                .filter(|t| now < *t)
                .map(|_| "GX 进程切换后尚未稳定")
        })
    }
}

fn busy(reason: &str) -> String {
    format!("gx_runtime_busy: {reason}，未操作外部进程。请在 GX 启动完成或模拟器关闭后重试")
}

// Check before *and* after obtaining the cross-process lock. Drop it while
// waiting, so another MCP can close the simulator that we are waiting for.
pub(super) fn native() -> Result<Permit> {
    let path = lock_path()?;
    let start = Instant::now();
    let timeout = Duration::from_secs(native_timeout()?);
    let deadline = start + timeout;
    let mut quiet = Quiet::default();
    let mut observed_busy = false;
    let mut editor_wait_ms = 0;
    let mut last = "原生编译等待超时".to_owned();
    loop {
        let now = Instant::now();
        if now >= deadline {
            return Err(busy(&last));
        }
        match activity::snapshot() {
            Ok(scene) => match quiet.conflict(&scene, Instant::now()) {
                Some(reason) => last = reason.into(),
                None => {
                    let file =
                        acquire_lock(&path, deadline.saturating_duration_since(Instant::now()))?;
                    if Instant::now() >= deadline {
                        return Err(busy(&last));
                    }
                    match activity::snapshot() {
                        Ok(current) => match quiet.conflict(&current, Instant::now()) {
                            None => {
                                return Ok(Permit {
                                    file,
                                    scene: current,
                                    editor_wait_ms,
                                    waited_ms: if observed_busy {
                                        start.elapsed().as_millis() as u64
                                    } else {
                                        0
                                    },
                                })
                            }
                            Some(reason) => last = reason.into(),
                        },
                        Err(e) => last = e,
                    }
                    drop(file);
                }
            },
            Err(e) => last = e,
        }
        observed_busy = true;
        let sleep = POLL.min(deadline.saturating_duration_since(Instant::now()));
        if quiet
            .previous
            .as_ref()
            .and_then(Scene::editor_age)
            .is_some_and(|a| a < activity::EDITOR_STARTUP)
        {
            editor_wait_ms += sleep.as_millis() as u64;
        }
        thread::sleep(sleep);
    }
}

// A stop must never wait for its own engine to exit. Do not silently retarget a
// queued request after replacement of an editor, manager or virtual CPU.
pub(super) fn simulator(starting: bool) -> Result<File> {
    let path = lock_path()?;
    let before = activity::snapshot().map_err(|e| busy(&e))?;
    let deadline = Instant::now() + Duration::from_secs(native_timeout()?);
    loop {
        let file = acquire_lock(&path, deadline.saturating_duration_since(Instant::now()))?;
        let now = activity::snapshot().map_err(|e| busy(&e))?;
        if !same_target(&before, &now) {
            return Err(busy("等待期间编辑器或模拟器实例已变更，请重新核对当前工程"));
        }
        if !now.other_bridge
            && (!starting
                || !now.simulators.is_empty()
                || now
                    .editor_age()
                    .is_none_or(|age| age >= Duration::from_secs(4)))
        {
            return Ok(file);
        }
        drop(file);
        if Instant::now() >= deadline {
            return Err(busy("GX 组件仍在切换"));
        }
        thread::sleep(POLL);
    }
}
fn same_target(a: &Scene, b: &Scene) -> bool {
    a.editors == b.editors && a.simulators == b.simulators
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn never_admit_an_engine_or_a_different_bridge() {
        let mut q = Quiet::default();
        let start = Instant::now();
        let a = Scene {
            simulators: vec![(3, 1)],
            ..Scene::default()
        };
        assert!(q.conflict(&a, start).is_some());
        assert!(q.conflict(&a, start + SETTLE * 2).is_some());
        assert!(q.conflict(&Scene::default(), start + SETTLE * 3).is_some());
        assert!(q.conflict(&Scene::default(), start + SETTLE * 4).is_none());
        let b = Scene {
            other_bridge: true,
            ..Scene::default()
        };
        assert!(q.conflict(&b, start + SETTLE * 5).is_some());
        assert!(q.conflict(&b, start + SETTLE * 7).is_some());
    }
    #[test]
    fn slow_editor_close_after_simulation_is_not_a_new_compile_slot() {
        let mut q = Quiet::default();
        let start = Instant::now();
        let closed = Scene {
            editors: vec![(4, 1)],
            ..Scene::default()
        };
        let running = Scene {
            simulators: vec![(2, 1)],
            ..closed.clone()
        };
        assert!(q.conflict(&running, start).is_some());
        assert!(q.conflict(&closed, start + POLL).is_some());
        assert!(q.conflict(&closed, start + SETTLE + POLL).is_some());
        assert!(q
            .conflict(&closed, start + Duration::from_secs(12))
            .is_some());
        assert!(q.conflict(&closed, start + SIM_EXIT + POLL).is_none());
        assert!(!same_target(&running, &closed));
    }
    #[test]
    fn an_editor_that_has_exited_does_not_need_the_full_drain_period() {
        let mut quiet = Quiet::default();
        let t = Instant::now();
        let mut scene = Scene {
            editors: vec![(11, 1)],
            simulators: vec![(5, 2)],
            other_bridge: false,
        };
        assert!(quiet.conflict(&scene, t).is_some());
        scene.simulators.clear();
        assert!(quiet.conflict(&scene, t + POLL).is_some());
        scene.editors.clear();
        assert!(quiet.conflict(&scene, t + POLL * 2).is_some());
        assert!(quiet.conflict(&scene, t + POLL * 2 + SETTLE).is_none());
    }
    #[test]
    fn pid_reuse_and_subsequent_editor_change_restart_quiet_period() {
        let a = Scene {
            editors: vec![(10, 1)],
            ..Scene::default()
        };
        let b = Scene {
            editors: vec![(10, 2)],
            ..Scene::default()
        };
        let mut q = Quiet::default();
        let t = Instant::now();
        assert!(!same_target(&a, &b));
        assert!(q.conflict(&a, t).is_none());
        assert!(q.conflict(&b, t + POLL).is_some());
        assert!(q.conflict(&a, t + SETTLE).is_some());
        assert!(q.conflict(&a, t + SETTLE * 2).is_none());
        assert!(Scene {
            editors: vec![(15, u64::MAX)],
            ..Scene::default()
        }
        .conflict()
        .is_some());
    }
}
