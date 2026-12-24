//! Background render thread and the graceful command/exit channel used by the
//! Android surface bridge.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::context::RenderMode;
use crate::quality::QualityTier;

/// Commands delivered to the render thread from the UI / bridge layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderCommand {
    SetMode(RenderMode),
    Resize { width: u32, height: u32 },
    RequestRedraw,
    /// Switches the adaptive quality tier without recreating the surface.
    SetQuality(QualityTier),
}

/// Returned by the delegate after each frame tick.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum LoopControl {
    Continue,
    Exit,
}

/// Logic running on the dedicated render thread.
///
/// Implementations own the wgpu context and handle lifecycle / input polling in
/// `on_frame`; the loop runner handles pacing and graceful shutdown.
pub trait RenderDelegate: Send + 'static {
    fn on_command(&mut self, command: RenderCommand);
    fn on_frame(&mut self) -> LoopControl;
    fn on_exit(&mut self) {}

    /// Optional dynamic frame-rate target. When `Some`, overrides
    /// [`RenderLoopConfig::target_fps`] for the next pacing interval, allowing
    /// idle throttling and immediate wake-up without restarting the thread.
    fn target_fps(&self) -> Option<u32> {
        None
    }
}

/// Render loop pacing and thread naming.
#[derive(Debug, Clone)]
pub struct RenderLoopConfig {
    pub target_fps: u32,
    pub thread_name: String,
}

impl Default for RenderLoopConfig {
    fn default() -> Self {
        Self {
            target_fps: 60,
            thread_name: "vplib-render".to_string(),
        }
    }
}

impl RenderLoopConfig {
    pub fn frame_interval(&self) -> Duration {
        let fps = self.target_fps.clamp(1, 240);
        Duration::from_nanos(1_000_000_000 / u64::from(fps))
    }
}

enum LoopMessage {
    Command(RenderCommand),
    Shutdown(Sender<()>),
}

/// Handle to a running render thread. Dropping the handle without calling
/// [`RenderLoopHandle::shutdown`] simply detaches the thread; callers should
/// prefer [`RenderLoopHandle::shutdown`] for deterministic teardown.
pub struct RenderLoopHandle {
    sender: Sender<LoopMessage>,
    join: Option<JoinHandle<()>>,
}

impl RenderLoopHandle {
    pub fn spawn<D>(mut delegate: D, config: RenderLoopConfig) -> Self
    where
        D: RenderDelegate,
    {
        let (sender, receiver) = mpsc::channel::<LoopMessage>();
        let default_interval = config.frame_interval();
        let thread_name = config.thread_name;
        let join = thread::Builder::new()
            .name(thread_name)
            .spawn(move || {
                let mut next_frame = Instant::now();
                let mut shutdown_ack: Option<Sender<()>> = None;

                'outer: loop {
                    let wait = next_frame.saturating_duration_since(Instant::now());
                    if wait.is_zero() {
                        match delegate.on_frame() {
                            LoopControl::Continue => {}
                            LoopControl::Exit => break 'outer,
                        }
                        let interval = delegate
                            .target_fps()
                            .map(crate::quality::frame_interval_for_fps)
                            .unwrap_or(default_interval);
                        next_frame = Instant::now() + interval;

                        let mut wake = false;
                        while let Ok(message) = receiver.try_recv() {
                            match message {
                                LoopMessage::Command(command) => {
                                    delegate.on_command(command);
                                    wake = true;
                                }
                                LoopMessage::Shutdown(ack) => {
                                    shutdown_ack = Some(ack);
                                    break 'outer;
                                }
                            }
                        }
                        if wake {
                            next_frame = Instant::now();
                        }
                        continue;
                    }

                    match receiver.recv_timeout(wait) {
                        Ok(LoopMessage::Command(command)) => {
                            delegate.on_command(command);
                            while let Ok(message) = receiver.try_recv() {
                                match message {
                                    LoopMessage::Command(command) => {
                                        delegate.on_command(command)
                                    }
                                    LoopMessage::Shutdown(ack) => {
                                        shutdown_ack = Some(ack);
                                        break 'outer;
                                    }
                                }
                            }
                            // Commands such as RequestRedraw / Resize / quality
                            // changes require an immediate frame, bypassing any
                            // active idle-throttle interval.
                            next_frame = Instant::now();
                        }
                        Ok(LoopMessage::Shutdown(ack)) => {
                            shutdown_ack = Some(ack);
                            break 'outer;
                        }
                        Err(RecvTimeoutError::Timeout) => {}
                        Err(RecvTimeoutError::Disconnected) => break 'outer,
                    }
                }

                delegate.on_exit();
                if let Some(ack) = shutdown_ack {
                    let _ = ack.send(());
                }
            })
            .expect("failed to spawn render loop thread");

        Self {
            sender,
            join: Some(join),
        }
    }

    /// Queues a command for the render thread. Returns false if the loop has
    /// already stopped.
    pub fn submit(&self, command: RenderCommand) -> bool {
        self.sender.send(LoopMessage::Command(command)).is_ok()
    }

    /// Requests graceful shutdown and waits up to `timeout` for the render
    /// thread to flush `on_exit`. Returns true when the thread acknowledged
    /// shutdown (including when it had already exited on its own).
    pub fn shutdown(mut self, timeout: Duration) -> bool {
        let (ack_tx, ack_rx) = mpsc::channel();
        let acknowledged = match self.sender.send(LoopMessage::Shutdown(ack_tx)) {
            Ok(()) => match ack_rx.recv_timeout(timeout) {
                Ok(()) => true,
                Err(_) => {
                    log::error!(
                        "render loop did not acknowledge shutdown within {:?}",
                        timeout
                    );
                    false
                }
            },
            Err(_) => true,
        };

        if acknowledged {
            if let Some(join) = self.join.take() {
                let _ = join.join();
            }
        }
        acknowledged
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::mpsc::{self as std_mpsc, Receiver};
    use std::sync::{Arc, Mutex};

    #[derive(Debug, Clone, PartialEq, Eq)]
    enum MockEvent {
        Command(RenderCommand),
        Frame,
        Exited,
    }

    struct MockDelegate {
        events: Sender<MockEvent>,
        received_commands: Arc<Mutex<Vec<RenderCommand>>>,
    }

    impl RenderDelegate for MockDelegate {
        fn on_command(&mut self, command: RenderCommand) {
            self.received_commands.lock().unwrap().push(command);
            let _ = self.events.send(MockEvent::Command(command));
        }

        fn on_frame(&mut self) -> LoopControl {
            let _ = self.events.send(MockEvent::Frame);
            LoopControl::Continue
        }

        fn on_exit(&mut self) {
            let _ = self.events.send(MockEvent::Exited);
        }
    }

    fn wait_for_commands(events: &Receiver<MockEvent>, expected: &[RenderCommand]) {
        let deadline = Instant::now() + Duration::from_secs(2);
        let mut seen = Vec::new();
        while seen.len() < expected.len() && Instant::now() < deadline {
            let remaining = deadline.saturating_duration_since(Instant::now());
            match events.recv_timeout(remaining) {
                Ok(MockEvent::Command(command)) => seen.push(command),
                Ok(_) => {}
                Err(_) => break,
            }
        }
        assert_eq!(seen, expected.iter().copied().collect::<Vec<_>>());
    }

    #[test]
    fn delivers_commands_in_order_and_shuts_down_gracefully() {
        let (event_tx, event_rx) = std_mpsc::channel();
        let received = Arc::new(Mutex::new(Vec::new()));
        let delegate = MockDelegate {
            events: event_tx,
            received_commands: Arc::clone(&received),
        };
        let handle = RenderLoopHandle::spawn(
            delegate,
            RenderLoopConfig {
                target_fps: 120,
                thread_name: "test-render".to_string(),
            },
        );

        assert!(handle.submit(RenderCommand::SetMode(RenderMode::ReaderL3)));
        assert!(handle.submit(RenderCommand::Resize {
            width: 2340,
            height: 1080,
        }));
        assert!(handle.submit(RenderCommand::RequestRedraw));

        wait_for_commands(
            &event_rx,
            &[
                RenderCommand::SetMode(RenderMode::ReaderL3),
                RenderCommand::Resize {
                    width: 2340,
                    height: 1080,
                },
                RenderCommand::RequestRedraw,
            ],
        );

        assert!(handle.shutdown(Duration::from_secs(1)));

        let mut saw_exit = false;
        while let Ok(event) = event_rx.try_recv() {
            if event == MockEvent::Exited {
                saw_exit = true;
            }
        }
        assert!(saw_exit, "on_exit must run during graceful shutdown");
        assert_eq!(
            *received.lock().unwrap(),
            vec![
                RenderCommand::SetMode(RenderMode::ReaderL3),
                RenderCommand::Resize {
                    width: 2340,
                    height: 1080,
                },
                RenderCommand::RequestRedraw,
            ]
        );
    }

    #[test]
    fn delegate_can_exit_on_its_own_and_shutdown_still_reports_success() {
        struct ExitOnFrame {
            frames: u32,
        }
        impl RenderDelegate for ExitOnFrame {
            fn on_command(&mut self, _command: RenderCommand) {}
            fn on_frame(&mut self) -> LoopControl {
                self.frames += 1;
                if self.frames >= 2 {
                    LoopControl::Exit
                } else {
                    LoopControl::Continue
                }
            }
        }

        let handle = RenderLoopHandle::spawn(
            ExitOnFrame { frames: 0 },
            RenderLoopConfig {
                target_fps: 240,
                thread_name: "test-exit".to_string(),
            },
        );
        thread::sleep(Duration::from_millis(40));
        assert!(handle.shutdown(Duration::from_secs(1)));
    }

    #[test]
    fn frame_interval_is_clamped_to_valid_range() {
        let low = RenderLoopConfig {
            target_fps: 0,
            thread_name: String::new(),
        };
        assert_eq!(low.frame_interval(), Duration::from_secs(1));
        let high = RenderLoopConfig {
            target_fps: 10_000,
            thread_name: String::new(),
        };
        assert!(high.frame_interval() <= Duration::from_nanos(1_000_000_000 / 240));
    }

    #[test]
    fn delegate_target_fps_throttles_idle_pacing() {
        struct IdleDelegate {
            frames: Sender<Instant>,
        }
        impl RenderDelegate for IdleDelegate {
            fn on_command(&mut self, _command: RenderCommand) {}
            fn on_frame(&mut self) -> LoopControl {
                let _ = self.frames.send(Instant::now());
                LoopControl::Continue
            }
            fn target_fps(&self) -> Option<u32> {
                Some(10)
            }
        }

        let (frame_tx, frame_rx) = mpsc::channel();
        let handle = RenderLoopHandle::spawn(
            IdleDelegate { frames: frame_tx },
            RenderLoopConfig {
                target_fps: 240,
                thread_name: "test-idle".to_string(),
            },
        );
        thread::sleep(Duration::from_millis(260));
        let mut times = Vec::new();
        while let Ok(time) = frame_rx.try_recv() {
            times.push(time);
        }
        assert!(handle.shutdown(Duration::from_secs(1)));
        assert!(!times.is_empty(), "render loop should produce idle frames");
        // At 10 fps only 2-4 frames fit in 260 ms; an unthrottled 240 fps loop
        // would produce roughly 60.
        assert!(
            times.len() <= 5,
            "idle loop rendered too many frames: {}",
            times.len()
        );
        if times.len() >= 2 {
            let gap = times[1].saturating_duration_since(times[0]);
            assert!(
                gap >= Duration::from_millis(60),
                "idle frame gap too short: {gap:?}"
            );
        }
    }

    #[test]
    fn request_redraw_wakes_a_throttled_loop_immediately() {
        struct SlowIdleDelegate {
            frames: Sender<Instant>,
        }
        impl RenderDelegate for SlowIdleDelegate {
            fn on_command(&mut self, _command: RenderCommand) {}
            fn on_frame(&mut self) -> LoopControl {
                let _ = self.frames.send(Instant::now());
                LoopControl::Continue
            }
            fn target_fps(&self) -> Option<u32> {
                Some(1)
            }
        }

        let (frame_tx, frame_rx) = mpsc::channel();
        let handle = RenderLoopHandle::spawn(
            SlowIdleDelegate { frames: frame_tx },
            RenderLoopConfig {
                target_fps: 60,
                thread_name: "test-wake".to_string(),
            },
        );
        frame_rx
            .recv_timeout(Duration::from_secs(1))
            .expect("first frame should render immediately");
        thread::sleep(Duration::from_millis(30));
        let sent_at = Instant::now();
        assert!(handle.submit(RenderCommand::RequestRedraw));
        let second = frame_rx
            .recv_timeout(Duration::from_millis(400))
            .expect("RequestRedraw must bypass the 1 s idle interval");
        assert!(second.saturating_duration_since(sent_at) < Duration::from_millis(350));
        assert!(handle.shutdown(Duration::from_secs(1)));
    }
}
