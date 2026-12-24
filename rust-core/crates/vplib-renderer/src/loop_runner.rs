//! Background render thread and the graceful command/exit channel used by the
//! Android surface bridge.

use std::sync::mpsc::{self, RecvTimeoutError, Sender};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

use crate::context::RenderMode;

/// Commands delivered to the render thread from the UI / bridge layer.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RenderCommand {
    SetMode(RenderMode),
    Resize { width: u32, height: u32 },
    RequestRedraw,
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
        let frame_interval = config.frame_interval();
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
                        next_frame = Instant::now() + frame_interval;

                        while let Ok(message) = receiver.try_recv() {
                            match message {
                                LoopMessage::Command(command) => delegate.on_command(command),
                                LoopMessage::Shutdown(ack) => {
                                    shutdown_ack = Some(ack);
                                    break 'outer;
                                }
                            }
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
}
