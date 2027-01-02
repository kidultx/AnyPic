//! A single, explicit login-startup setting. Native registration is the persisted truth.
//!
//! Constructors are inert; only the real runtime installs a system backend. Reads and changes
//! are single-flight, never run in a UI pass, and never unregister merely because the app exits.

use std::sync::Arc;
use std::sync::mpsc::{self, Receiver, TryRecvError};

use cpui::Waker;

#[cfg(any(target_os = "macos", test))]
mod macos;
#[cfg(any(windows, test))]
mod windows;

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Status {
    Off,
    On,
    /// Registered but not eligible to run; also returned when consent was revoked.
    #[cfg(any(target_os = "macos", test))]
    ApprovalRequired,
    Unavailable(String),
}

pub trait Backend: Send + Sync {
    fn read(&self) -> Result<Status, String>;
    fn set_enabled(&self, enabled: bool) -> Result<(), String>;
}

pub fn system_backend(app_id: &str) -> Arc<dyn Backend> {
    #[cfg(target_os = "macos")]
    {
        Arc::new(macos::SystemBackend::new(app_id))
    }
    #[cfg(windows)]
    {
        let _ = app_id;
        Arc::new(windows::SystemBackend::new())
    }
    #[cfg(not(any(target_os = "macos", windows)))]
    {
        let _ = app_id;
        struct Unsupported;
        impl Backend for Unsupported {
            fn read(&self) -> Result<Status, String> {
                Ok(Status::Unavailable("此系统暂不支持开机启动设置".to_owned()))
            }
            fn set_enabled(&self, _enabled: bool) -> Result<(), String> {
                Err("此系统暂不支持开机启动设置".to_owned())
            }
        }
        Arc::new(Unsupported)
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Operation {
    Read,
    Set(bool),
}

struct Completion {
    status: Result<Status, String>,
    error: Option<String>,
}

struct Task {
    operation: Operation,
    rx: Receiver<Completion>,
}

pub struct Controller {
    backend: Option<Arc<dyn Backend>>,
    status: Option<Status>,
    diagnostic: Option<String>,
    task: Option<Task>,
    refresh_needed: bool,
    focused: bool,
}

impl Default for Controller {
    fn default() -> Self {
        Self {
            backend: None,
            status: Some(Status::Off),
            diagnostic: None,
            task: None,
            refresh_needed: false,
            focused: false,
        }
    }
}

impl Controller {
    pub fn with_backend(backend: Arc<dyn Backend>) -> Self {
        Self {
            backend: Some(backend),
            status: None,
            refresh_needed: true,
            ..Self::default()
        }
    }

    /// The switch represents registration. Pending approval is explicitly labelled as not active,
    /// but remains checked so the same switch can cancel that registration.
    pub fn checked(&self) -> bool {
        let enabled = matches!(self.status, Some(Status::On));
        #[cfg(any(target_os = "macos", test))]
        {
            enabled || matches!(self.status, Some(Status::ApprovalRequired))
        }
        #[cfg(not(any(target_os = "macos", test)))]
        {
            enabled
        }
    }

    pub fn can_change(&self) -> bool {
        self.backend.is_some()
            && self.task.is_none()
            && (self.checked() || matches!(self.status, Some(Status::Off)))
    }

    pub fn message(&self) -> String {
        if let Some(task) = &self.task {
            return match task.operation {
                Operation::Read => "正在检查系统启动项…".to_owned(),
                Operation::Set(true) => "正在开启开机启动…".to_owned(),
                Operation::Set(false) => "正在关闭开机启动…".to_owned(),
            };
        }
        if let Some(error) = &self.diagnostic {
            let observed = match self.status {
                Some(Status::Off) => "当前已关闭",
                Some(Status::On) => "当前已登记",
                #[cfg(any(target_os = "macos", test))]
                Some(Status::ApprovalRequired) => "已登记，尚未生效",
                _ => "系统状态未确认",
            };
            return format!("{observed} · {error}");
        }
        match &self.status {
            Some(Status::Off) => "登录系统后自动打开 AnyPic；首次安装默认关闭".to_owned(),
            Some(Status::On) if cfg!(windows) => {
                "已登记为登录启动；系统的启动应用开关或策略仍可能阻止运行".to_owned()
            }
            Some(Status::On) => "已开启：登录系统后自动打开 AnyPic".to_owned(),
            #[cfg(any(target_os = "macos", test))]
            Some(Status::ApprovalRequired) => {
                "已登记，尚未生效：请在系统设置的登录项中允许；关闭开关可取消登记".to_owned()
            }
            Some(Status::Unavailable(reason)) => reason.clone(),
            None => "系统启动状态未确认".to_owned(),
        }
    }

    pub fn tooltip(&self) -> String {
        if self.backend.is_none() {
            "此运行方式未接入系统启动管理；真实应用从系统读取状态".to_owned()
        } else {
            self.message()
        }
    }

    /// Focus edges, rather than repeated passes, request a fresh read. The initial read already
    /// covers the first activation; a later edge during work queues only one extra read.
    pub fn observe_focus(&mut self, focused: bool, waker: Waker) {
        if focused && !self.focused && (self.status.is_some() || self.task.is_none()) {
            self.refresh_needed = self.backend.is_some();
        }
        self.focused = focused;
        self.pump(waker);
    }

    pub fn change(&mut self, enabled: bool, waker: Waker) -> bool {
        if !self.can_change() || self.checked() == enabled {
            return false;
        }
        self.diagnostic = None;
        self.refresh_needed = false;
        self.start(Operation::Set(enabled), waker)
    }

    pub fn pump(&mut self, waker: Waker) {
        self.drain();
        if self.task.is_none() && self.refresh_needed {
            self.refresh_needed = false;
            self.start(Operation::Read, waker);
        }
    }

    fn start(&mut self, operation: Operation, waker: Waker) -> bool {
        if self.task.is_some() {
            return false;
        }
        let Some(backend) = self.backend.clone() else {
            return false;
        };
        let (tx, rx) = mpsc::channel();
        self.task = Some(Task { operation, rx });
        let result = std::thread::Builder::new()
            .name("anypic-startup".to_owned())
            .spawn(move || {
                let error = match operation {
                    Operation::Read => None,
                    Operation::Set(enabled) => backend.set_enabled(enabled).err(),
                };
                // Read even after a failed mutation: an interrupted call may have taken effect.
                let status = backend.read();
                let _ = tx.send(Completion { status, error });
                waker.wake();
            });
        if let Err(error) = result {
            self.task = None;
            self.diagnostic = Some(format!("无法启动系统设置任务：{error}"));
            return false;
        }
        true
    }

    fn drain(&mut self) {
        let Some(task) = &self.task else {
            return;
        };
        let completion = match task.rx.try_recv() {
            Ok(completion) => completion,
            Err(TryRecvError::Empty) => return,
            Err(TryRecvError::Disconnected) => {
                self.task = None;
                self.status = None;
                self.diagnostic = Some("开机启动任务意外退出，请重新激活窗口检查".to_owned());
                return;
            }
        };
        let operation = self.task.take().expect("live startup task").operation;
        let action_error = completion.error.map(|error| match operation {
            Operation::Set(true) => format!("开启失败：{error}"),
            Operation::Set(false) => format!("关闭失败：{error}"),
            Operation::Read => error,
        });
        match completion.status {
            Ok(status) => {
                self.status = Some(status);
                self.diagnostic = action_error;
            }
            Err(error) => {
                self.status = None;
                self.diagnostic = Some(match action_error {
                    Some(action) => format!("{action}；回读失败：{error}"),
                    None => format!("读取系统启动项失败：{error}"),
                });
            }
        }
    }
}

#[cfg(test)]
pub(crate) mod test_support {
    use super::*;
    use std::sync::Mutex;
    use std::time::{Duration, Instant};

    pub struct FakeBackend {
        pub calls: Mutex<Vec<Operation>>,
        pub status: Mutex<Status>,
        pub read_error: Mutex<Option<String>>,
        pub set_error: Mutex<Option<String>>,
        pub next_status: Mutex<Option<Status>>,
        pub gate: Mutex<Option<Receiver<()>>>,
    }

    impl FakeBackend {
        pub fn new(status: Status) -> Arc<Self> {
            Arc::new(Self {
                calls: Mutex::new(Vec::new()),
                status: Mutex::new(status),
                read_error: Mutex::new(None),
                set_error: Mutex::new(None),
                next_status: Mutex::new(None),
                gate: Mutex::new(None),
            })
        }
    }

    impl Backend for FakeBackend {
        fn read(&self) -> Result<Status, String> {
            self.calls.lock().unwrap().push(Operation::Read);
            match self.read_error.lock().unwrap().clone() {
                Some(error) => Err(error),
                None => Ok(self.status.lock().unwrap().clone()),
            }
        }
        fn set_enabled(&self, enabled: bool) -> Result<(), String> {
            self.calls.lock().unwrap().push(Operation::Set(enabled));
            if let Some(gate) = self.gate.lock().unwrap().take() {
                let _ = gate.recv();
            }
            let next = self.next_status.lock().unwrap().take();
            let error = self.set_error.lock().unwrap().clone();
            if let Some(status) = next {
                *self.status.lock().unwrap() = status;
            } else if error.is_none() {
                *self.status.lock().unwrap() = if enabled { Status::On } else { Status::Off };
            }
            error.map_or(Ok(()), Err)
        }
    }

    pub fn finish(controller: &mut Controller) {
        let deadline = Instant::now() + Duration::from_secs(3);
        loop {
            controller.pump(Waker::new(|| {}));
            if controller.task.is_none() && !controller.refresh_needed {
                break;
            }
            assert!(Instant::now() < deadline, "startup task did not finish");
            std::thread::sleep(Duration::from_millis(1));
        }
    }
}

#[cfg(test)]
mod tests {
    use super::test_support::{FakeBackend, finish};
    use super::*;
    use std::sync::atomic::{AtomicUsize, Ordering};

    #[test]
    fn startup_inert_constructor_and_redraw_never_access_the_system() {
        let mut controller = Controller::default();
        for _ in 0..10 {
            controller.observe_focus(true, Waker::new(|| {}));
            controller.pump(Waker::new(|| {}));
        }
        assert!(!controller.checked() && !controller.can_change());
        assert!(!controller.change(true, Waker::new(|| {})));
        assert!(controller.task.is_none());
    }

    #[test]
    fn startup_initial_read_preserves_off_on_and_revoked_consent_without_writes() {
        for status in [Status::Off, Status::On, Status::ApprovalRequired] {
            let fake = FakeBackend::new(status.clone());
            let mut controller = Controller::with_backend(fake.clone());
            assert!(fake.calls.lock().unwrap().is_empty());
            controller.observe_focus(true, Waker::new(|| {}));
            finish(&mut controller);
            for _ in 0..10 {
                controller.observe_focus(true, Waker::new(|| {}));
            }
            assert_eq!(controller.status, Some(status));
            assert_eq!(*fake.calls.lock().unwrap(), [Operation::Read]);
        }
    }

    #[test]
    fn startup_explicit_changes_read_back_and_wake_without_optimistic_state() {
        let fake = FakeBackend::new(Status::Off);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        let wakes = Arc::new(AtomicUsize::new(0));
        let counter = wakes.clone();
        assert!(controller.change(
            true,
            Waker::new(move || {
                counter.fetch_add(1, Ordering::SeqCst);
            })
        ));
        assert!(!controller.checked());
        assert!(!controller.can_change());
        finish(&mut controller);
        assert!(controller.checked());
        let wake_deadline = std::time::Instant::now() + std::time::Duration::from_secs(1);
        while wakes.load(Ordering::SeqCst) == 0 {
            assert!(
                std::time::Instant::now() < wake_deadline,
                "completion did not wake the UI"
            );
            std::thread::yield_now();
        }
        assert_eq!(wakes.load(Ordering::SeqCst), 1);
        assert!(controller.change(false, Waker::new(|| {})));
        finish(&mut controller);
        assert!(!controller.checked());
        assert_eq!(
            *fake.calls.lock().unwrap(),
            [
                Operation::Read,
                Operation::Set(true),
                Operation::Read,
                Operation::Set(false),
                Operation::Read
            ]
        );
    }

    #[test]
    fn startup_failed_mutation_displays_the_error_and_actual_readback() {
        let fake = FakeBackend::new(Status::Off);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        *fake.set_error.lock().unwrap() = Some("访问被拒绝".to_owned());
        assert!(controller.change(true, Waker::new(|| {})));
        finish(&mut controller);
        assert!(!controller.checked());
        assert!(controller.message().contains("当前已关闭"));
        assert!(controller.message().contains("访问被拒绝"));
        *fake.next_status.lock().unwrap() = Some(Status::On);
        assert!(controller.change(true, Waker::new(|| {})));
        finish(&mut controller);
        assert!(
            controller.checked(),
            "a failed API call can still have changed native state"
        );
        assert!(controller.message().contains("开启失败"));
        *fake.read_error.lock().unwrap() = Some("回读被拒绝".to_owned());
        assert!(controller.change(false, Waker::new(|| {})));
        finish(&mut controller);
        assert_eq!(controller.status, None);
        assert!(!controller.can_change());
        assert!(controller.message().contains("关闭失败"));
        assert!(controller.message().contains("回读被拒绝"));
    }

    #[test]
    fn startup_success_without_readback_is_unknown_not_confirmed_on() {
        let fake = FakeBackend::new(Status::Off);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        *fake.read_error.lock().unwrap() = Some("读取失败".to_owned());
        assert!(controller.change(true, Waker::new(|| {})));
        finish(&mut controller);
        assert_eq!(controller.status, None);
        assert!(!controller.checked() && !controller.can_change());
        assert!(controller.message().contains("状态未确认"));
        assert_eq!(*fake.status.lock().unwrap(), Status::On);
    }

    #[test]
    fn startup_pending_approval_is_not_announced_as_enabled_and_can_be_cancelled() {
        let fake = FakeBackend::new(Status::Off);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        *fake.next_status.lock().unwrap() = Some(Status::ApprovalRequired);
        assert!(controller.change(true, Waker::new(|| {})));
        finish(&mut controller);
        assert!(controller.checked() && controller.can_change());
        assert!(controller.message().contains("尚未生效"));
        assert!(!controller.message().contains("已开启"));
        assert!(controller.change(false, Waker::new(|| {})));
        finish(&mut controller);
        assert_eq!(controller.status, Some(Status::Off));
    }

    #[test]
    fn startup_focus_regain_reads_external_changes_without_recreating_registration() {
        let fake = FakeBackend::new(Status::On);
        let mut controller = Controller::with_backend(fake.clone());
        controller.observe_focus(true, Waker::new(|| {}));
        finish(&mut controller);
        *fake.status.lock().unwrap() = Status::Off;
        controller.observe_focus(false, Waker::new(|| {}));
        controller.observe_focus(true, Waker::new(|| {}));
        finish(&mut controller);
        assert!(!controller.checked());
        assert_eq!(
            *fake.calls.lock().unwrap(),
            [Operation::Read, Operation::Read]
        );
        let mut restarted = Controller::with_backend(fake.clone());
        finish(&mut restarted);
        assert!(!restarted.checked());
        assert!(
            fake.calls
                .lock()
                .unwrap()
                .iter()
                .all(|call| *call == Operation::Read)
        );
    }

    #[test]
    fn startup_duplicate_changes_keep_the_single_receiver_and_accepted_target() {
        let fake = FakeBackend::new(Status::Off);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        let (tx, rx) = mpsc::channel();
        *fake.gate.lock().unwrap() = Some(rx);
        assert!(controller.change(true, Waker::new(|| {})));
        assert!(!controller.change(false, Waker::new(|| {})));
        assert!(!controller.change(true, Waker::new(|| {})));
        for _ in 0..10 {
            controller.pump(Waker::new(|| {}));
        }
        assert!(controller.task.is_some());
        tx.send(()).unwrap();
        finish(&mut controller);
        assert_eq!(
            *fake.calls.lock().unwrap(),
            [Operation::Read, Operation::Set(true), Operation::Read]
        );
    }

    #[test]
    fn startup_read_failure_and_unsupported_targets_are_disabled_with_explanations() {
        let fake = FakeBackend::new(Status::Off);
        *fake.read_error.lock().unwrap() = Some("拒绝读取".to_owned());
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        assert!(!controller.can_change());
        assert!(controller.message().contains("拒绝读取"));
        *fake.read_error.lock().unwrap() = None;
        *fake.status.lock().unwrap() = Status::Unavailable("请从应用程序中的 .app 运行".to_owned());
        controller.observe_focus(true, Waker::new(|| {}));
        finish(&mut controller);
        assert!(!controller.can_change());
        assert!(controller.message().contains(".app"));
        assert!(!controller.change(true, Waker::new(|| {})));
    }

    #[test]
    fn startup_disconnected_receiver_does_not_retry_or_claim_success() {
        let fake = FakeBackend::new(Status::On);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        let (tx, rx) = mpsc::channel();
        drop(tx);
        controller.task = Some(Task {
            operation: Operation::Set(false),
            rx,
        });
        controller.pump(Waker::new(|| {}));
        assert_eq!(controller.status, None);
        assert!(controller.message().contains("意外退出"));
        assert_eq!(*fake.calls.lock().unwrap(), [Operation::Read]);
    }

    #[test]
    fn startup_focus_edges_during_a_change_queue_only_one_fresh_read() {
        let fake = FakeBackend::new(Status::Off);
        let mut controller = Controller::with_backend(fake.clone());
        controller.observe_focus(true, Waker::new(|| {}));
        finish(&mut controller);
        let (tx, rx) = mpsc::channel();
        *fake.gate.lock().unwrap() = Some(rx);
        assert!(controller.change(true, Waker::new(|| {})));
        for _ in 0..3 {
            controller.observe_focus(false, Waker::new(|| {}));
            controller.observe_focus(true, Waker::new(|| {}));
        }
        assert!(controller.task.is_some());
        tx.send(()).unwrap();
        finish(&mut controller);
        assert!(controller.checked());
        assert_eq!(
            *fake.calls.lock().unwrap(),
            [
                Operation::Read,
                Operation::Set(true),
                Operation::Read,
                Operation::Read
            ]
        );
    }

    #[test]
    fn startup_drop_during_a_change_does_not_cancel_or_compensate_the_request() {
        let fake = FakeBackend::new(Status::Off);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        let (gate_tx, gate_rx) = mpsc::channel();
        *fake.gate.lock().unwrap() = Some(gate_rx);
        let (done_tx, done_rx) = mpsc::channel();
        assert!(controller.change(
            true,
            Waker::new(move || {
                let _ = done_tx.send(());
            })
        ));
        drop(controller);
        gate_tx.send(()).unwrap();
        done_rx
            .recv_timeout(std::time::Duration::from_secs(3))
            .unwrap();
        assert_eq!(*fake.status.lock().unwrap(), Status::On);
        assert_eq!(
            *fake.calls.lock().unwrap(),
            [Operation::Read, Operation::Set(true), Operation::Read]
        );
    }

    #[test]
    fn startup_controller_drop_never_unregisters_or_rolls_back() {
        let fake = FakeBackend::new(Status::On);
        let mut controller = Controller::with_backend(fake.clone());
        finish(&mut controller);
        drop(controller);
        assert_eq!(*fake.status.lock().unwrap(), Status::On);
        assert_eq!(*fake.calls.lock().unwrap(), [Operation::Read]);
    }
}
