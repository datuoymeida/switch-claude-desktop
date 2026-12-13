//! Glue between the window and the switching logic.
//!
//! Quitting Claude, copying a session and starting Claude again takes seconds, so every
//! job runs on one background thread and reports back through a channel. Running jobs one
//! at a time also guarantees that two operations never rewrite the session concurrently.

use eframe::egui;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::sync::mpsc::{Receiver, Sender, channel};
use std::thread::JoinHandle;
use std::time::{Duration, Instant};

use super::{Job, Outcome, View, style};
use crate::install;
use crate::switcher::{OpError, Overview, Progress, SaveOptions, Switcher};
use crate::update;

/// How often the state of Claude is re-read while the window is idle.
const REFRESH_EVERY: Duration = Duration::from_secs(2);

enum Event {
    Overview(Result<Overview, String>),
    Progress(String),
    Finished(Outcome),
}

pub struct App {
    view: View,
    /// `None` once the window is closing.
    jobs: Option<Sender<Job>>,
    events: Receiver<Event>,
    worker: Option<JoinHandle<()>>,
    last_refresh_request: Instant,
    refresh_pending: bool,
    /// The window has been asked to close.
    closing: bool,
}

impl App {
    pub fn new(cc: &eframe::CreationContext<'_>) -> Self {
        style::apply(&cc.egui_ctx);

        let (jobs, job_queue) = channel();
        let (event_sink, events) = channel();
        let ctx = cc.egui_ctx.clone();
        let worker = std::thread::Builder::new()
            .name("switcher".to_owned())
            .spawn(move || worker(job_queue, event_sink, ctx))
            .expect("the worker thread can be started");

        let _ = jobs.send(Job::Refresh);
        let mut view = View::default();
        view.set_location(install::running().map(|(_, location)| location));
        view.set_version(update::CURRENT_VERSION, update::supported());
        Self {
            view,
            jobs: Some(jobs),
            events,
            worker: Some(worker),
            last_refresh_request: Instant::now(),
            refresh_pending: true,
            closing: false,
        }
    }

    fn send(&self, job: Job) {
        if let Some(jobs) = &self.jobs {
            let _ = jobs.send(job);
        }
    }

    fn drain_events(&mut self) {
        while let Ok(event) = self.events.try_recv() {
            match event {
                Event::Overview(overview) => {
                    self.refresh_pending = false;
                    self.view.set_overview(overview);
                }
                Event::Progress(text) => self.view.set_progress(text),
                Event::Finished(outcome) => self.view.job_finished(outcome),
            }
        }
    }
}

impl eframe::App for App {
    fn ui(&mut self, ui: &mut egui::Ui, _frame: &mut eframe::Frame) {
        self.drain_events();
        if self.view.wants_to_quit() && !self.closing {
            // The installed copy starts as soon as this process has ended.
            self.closing = true;
            ui.ctx().send_viewport_cmd(egui::ViewportCommand::Close);
        }

        // Keep the picture current: Claude may be opened, closed or logged in at any time.
        let idle = !self.view.is_busy() && !self.refresh_pending;
        if idle && self.last_refresh_request.elapsed() >= REFRESH_EVERY {
            self.last_refresh_request = Instant::now();
            self.refresh_pending = true;
            self.send(Job::Refresh);
        }
        ui.ctx().request_repaint_after(REFRESH_EVERY);

        if let Some(job) = self.view.show(ui) {
            self.view.job_started();
            self.send(job);
        }
    }

    fn on_exit(&mut self) {
        // Closing the window in the middle of a switch must not abandon it half-way: stop
        // accepting jobs and let the one in progress finish before the process ends.
        self.jobs = None;
        if let Some(worker) = self.worker.take() {
            let _ = worker.join();
        }
    }
}

fn worker(jobs: Receiver<Job>, events: Sender<Event>, ctx: egui::Context) {
    let send = |event: Event| {
        let _ = events.send(event);
        ctx.request_repaint();
    };

    // First, as the new version after an update: clear away the copy it replaced. On Windows
    // this also waits for the old process to end and release the account store.
    let update_note = update::running_target()
        .and_then(|running| update::finish_update(&running, Duration::from_secs(30)));
    let just_updated = update_note.is_some();
    if let Some(note) = update_note {
        send(Event::Finished(Outcome::Done(note)));
    }

    let switcher = match open_store(just_updated) {
        Ok(switcher) => switcher,
        Err(error) => {
            // Nothing can work without the store; keep answering so the window says why.
            let text = format!("{error:#}");
            for job in jobs {
                send(Event::Overview(Err(text.clone())));
                match job {
                    Job::Refresh => {}
                    // Installing and updating do not need the store.
                    Job::Install => send(Event::Finished(install_and_relaunch())),
                    Job::Update => {
                        let progress = |text: &str| send(Event::Progress(text.to_owned()));
                        send(Event::Finished(update_and_restart(&progress)));
                    }
                    _ => send(Event::Finished(Outcome::Failed(text.clone()))),
                }
            }
            return;
        }
    };
    let overview = || switcher.overview().map_err(|error| format!("{error:#}"));

    for job in jobs {
        if job == Job::Refresh {
            send(Event::Overview(overview()));
            continue;
        }
        let progress = |text: &str| send(Event::Progress(text.to_owned()));
        // A panic must not leave the window stuck on "working…".
        let outcome = catch_unwind(AssertUnwindSafe(|| run(&switcher, &job, &progress)))
            .unwrap_or_else(|_| {
                Outcome::Failed(String::from("Đã xảy ra lỗi không mong muốn. Hãy thử lại."))
            });
        // The new state first, so the list is already right when the message appears.
        send(Event::Overview(overview()));
        send(Event::Finished(outcome));
    }
}

fn run(switcher: &Switcher, job: &Job, progress: Progress<'_>) -> Outcome {
    let result = match job {
        Job::Refresh => return Outcome::Done(String::new()),
        Job::SaveCurrent {
            label,
            force_quit,
            allow_unverified,
        } => switcher.save_current(
            label,
            SaveOptions {
                force_quit: *force_quit,
                allow_unverified: *allow_unverified,
            },
            progress,
        ),
        Job::AddAccount { force_quit } => switcher.prepare_new_login(*force_quit, progress),
        Job::Switch { id, force_quit } => switcher.switch_to(id, *force_quit, progress),
        Job::Remove { id } => switcher.remove(id),
        Job::Rename { id, label } => switcher.rename(id, label),
        Job::OpenClaude => switcher.open_claude(),
        Job::Install => return install_and_relaunch(),
        Job::Update => return update_and_restart(progress),
    };
    match result {
        Ok(message) => Outcome::Done(message),
        Err(OpError::ClaudeStillRunning) => Outcome::ClaudeStillRunning(job.clone()),
        Err(OpError::NotLoggedIn) => Outcome::NotLoggedIn(job.clone()),
        Err(OpError::Failed(error)) => Outcome::Failed(format!("{error:#}")),
    }
}

/// The switcher for this machine. Right after an update the old version may still be
/// letting go of the account store, so the new one tries again for a few seconds.
fn open_store(just_updated: bool) -> anyhow::Result<Switcher> {
    let deadline = Instant::now() + Duration::from_secs(if just_updated { 15 } else { 0 });
    loop {
        match Switcher::for_this_machine() {
            Err(_) if Instant::now() < deadline => std::thread::sleep(Duration::from_millis(250)),
            result => return result,
        }
    }
}

/// Copy this app into Applications and have that copy start once this one has quit.
fn install_and_relaunch() -> Outcome {
    #[cfg(target_os = "macos")]
    {
        let Some((bundle, _)) = install::running() else {
            return Outcome::Failed(String::from(
                "Không xác định được ứng dụng đang chạy từ đâu.",
            ));
        };
        let targets = install::applications_dirs(dirs::home_dir().as_deref());
        let installed = match install::install(&bundle, &targets) {
            Ok(installed) => installed,
            Err(error) => return Outcome::Failed(format!("Chưa cài được: {error:#}")),
        };
        let folder = installed
            .parent()
            .map(|folder| folder.display().to_string())
            .unwrap_or_default();
        match install::relaunch_when_done(&installed) {
            Ok(()) => {
                Outcome::Installed(format!("Đã cài vào {folder}. Ứng dụng đang mở lại từ đó…"))
            }
            Err(_) => Outcome::Done(format!(
                "Đã cài vào {folder}. Hãy thoát ứng dụng này rồi mở lại nó từ {folder}."
            )),
        }
    }
    #[cfg(not(target_os = "macos"))]
    Outcome::Failed(String::from("Chỉ cần cài theo cách này trên macOS."))
}

/// Replace this app with the latest release if it is newer, and start that once this quits.
fn update_and_restart(progress: Progress<'_>) -> Outcome {
    match update::update_now(progress) {
        Ok(update::Updated::Current(version)) => {
            Outcome::Done(format!("Bạn đang dùng bản mới nhất ({version})."))
        }
        Ok(update::Updated::Restarting(version)) => {
            Outcome::Installed(format!("Đã cài bản {version}. Ứng dụng đang mở lại…"))
        }
        Err(error) => Outcome::Failed(format!("Chưa cập nhật được: {error:#}")),
    }
}
