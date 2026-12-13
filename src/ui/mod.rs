//! The window: the account Claude is using, the saved accounts, and one-click switching.
//!
//! [`View`] only draws and reports what the user asked for as a [`Job`]; it never touches
//! Claude or the disk. [`app`] runs the jobs on a background thread.

pub mod app;
pub mod style;

use eframe::egui::{
    self, Align, Button, Frame, Label, Layout, Margin, RichText, Sides, Stroke, TextEdit, Ui,
};

use crate::cookies::SessionProbe;
use crate::fsutil::now_unix;
use crate::install::Location;
use crate::store::MAX_LABEL_CHARS;
use crate::switcher::{AccountView, LiveSession, Overview};
use style::{Palette, bold};

/// The title of the window: the app's name, in English at the user's request.
pub const WINDOW_TITLE: &str = "Claude Account Switcher";
/// The heading inside the window, in the language of the rest of the interface.
const HEADING: &str = "Chuyển tài khoản Claude";

/// The app icon as drawn by `scripts/make-icon.swift`.
const ICON_PNG: &[u8] = include_bytes!("../../assets/icon-window.png");

/// The icon of the window and its taskbar entry.
///
/// On macOS the icon belongs to the app bundle (`scripts/bundle-macos.sh` puts it there),
/// and the empty icon returned here tells eframe to leave it alone; without it eframe
/// would show its own default icon in the Dock.
pub fn window_icon() -> egui::IconData {
    if cfg!(target_os = "macos") {
        egui::IconData::default()
    } else {
        decode_icon()
    }
}

fn decode_icon() -> egui::IconData {
    // An unreadable picture is no reason to keep the app from starting.
    eframe::icon_data::from_png_bytes(ICON_PNG).unwrap_or_default()
}

/// Something the user asked for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Job {
    Refresh,
    SaveCurrent {
        label: String,
        force_quit: bool,
        allow_unverified: bool,
    },
    AddAccount {
        force_quit: bool,
    },
    Switch {
        id: String,
        force_quit: bool,
    },
    Remove {
        id: String,
    },
    Rename {
        id: String,
        label: String,
    },
    OpenClaude,
    /// Copy the running app into Applications (macOS).
    Install,
    /// Replace the app with the latest release, if it is newer.
    Update,
}

impl Job {
    /// The same job, allowed to end Claude's processes.
    fn forcing_quit(mut self) -> Self {
        match &mut self {
            Job::SaveCurrent { force_quit, .. }
            | Job::AddAccount { force_quit }
            | Job::Switch { force_quit, .. } => *force_quit = true,
            Job::Refresh
            | Job::Remove { .. }
            | Job::Rename { .. }
            | Job::OpenClaude
            | Job::Install
            | Job::Update => {}
        }
        self
    }

    /// The same job, allowed to save without a detected login.
    fn allowing_unverified(mut self) -> Self {
        if let Job::SaveCurrent {
            allow_unverified, ..
        } = &mut self
        {
            *allow_unverified = true;
        }
        self
    }
}

/// How a job ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Outcome {
    Done(String),
    Failed(String),
    /// Claude would not quit. The user decides whether to end its processes.
    ClaudeStillRunning(Job),
    /// No login was found in Claude. The user decides whether to save anyway.
    NotLoggedIn(Job),
    /// A new copy of the app is in place (installed or updated) and starts once this window
    /// closes.
    Installed(String),
}

struct Notice {
    text: String,
    is_error: bool,
}

enum Dialog {
    Add,
    Remove {
        id: String,
        label: String,
    },
    Rename {
        id: String,
        text: String,
        focused: bool,
    },
    ForceQuit {
        job: Job,
    },
    NotLoggedIn {
        job: Job,
    },
}

impl Dialog {
    /// The job to run when the user confirms this dialog.
    fn confirmed_job(&self) -> Job {
        match self {
            Dialog::Add => Job::AddAccount { force_quit: false },
            Dialog::Remove { id, .. } => Job::Remove { id: id.clone() },
            Dialog::Rename { id, text, .. } => Job::Rename {
                id: id.clone(),
                label: text.clone(),
            },
            Dialog::ForceQuit { job } => job.clone().forcing_quit(),
            Dialog::NotLoggedIn { job } => job.clone().allowing_unverified(),
        }
    }
}

#[derive(Default)]
pub struct View {
    overview: Option<Overview>,
    load_error: Option<String>,
    /// Status line of the job in progress.
    busy: Option<String>,
    notice: Option<Notice>,
    /// Name being typed for the account Claude is signed in to.
    new_label: String,
    dialog: Option<Dialog>,
    /// Where the app runs from, when that is not an Applications folder.
    uninstalled: Option<Location>,
    /// The window should close: the installed copy takes over.
    quit: bool,
    /// The version of this build, shown at the bottom.
    version: String,
    /// This copy can replace itself with a newer release.
    can_update: bool,
}

impl View {
    pub fn is_busy(&self) -> bool {
        self.busy.is_some()
    }

    /// Tell the window where the app runs from (see [`crate::install`]). Anywhere but an
    /// Applications folder, it offers to install the app.
    pub fn set_location(&mut self, location: Option<Location>) {
        self.uninstalled = location.filter(|location| *location != Location::Installed);
    }

    /// Show this build's version, and the update button when the app can update itself.
    pub fn set_version(&mut self, version: &str, can_update: bool) {
        self.version = version.to_owned();
        self.can_update = can_update;
    }

    /// Whether the window should close now, to let the installed copy start.
    pub fn wants_to_quit(&self) -> bool {
        self.quit
    }

    pub fn set_overview(&mut self, overview: Result<Overview, String>) {
        match overview {
            Ok(overview) => {
                // Say so the moment Claude signs a saved account out: it is the one event
                // that costs the user a saved session, and it happens outside this window.
                if let Some(label) = newly_signed_out(self.overview.as_ref(), &overview) {
                    self.notice = Some(Notice {
                        text: format!(
                            "Claude đã đăng xuất “{label}” nên phiên đã lưu của tài khoản này \
                             không còn dùng được. Hãy đăng nhập lại “{label}” trong Claude."
                        ),
                        is_error: true,
                    });
                }
                self.overview = Some(overview);
                self.load_error = None;
            }
            Err(error) => self.load_error = Some(error),
        }
    }

    pub fn job_started(&mut self) {
        self.busy = Some(String::from("Đang xử lý…"));
        self.notice = None;
    }

    pub fn set_progress(&mut self, text: String) {
        if self.busy.is_some() {
            self.busy = Some(text);
        }
    }

    pub fn job_finished(&mut self, outcome: Outcome) {
        self.busy = None;
        match outcome {
            Outcome::Done(text) => {
                self.new_label.clear();
                self.notice = Some(Notice {
                    text,
                    is_error: false,
                });
            }
            Outcome::Failed(text) => {
                self.notice = Some(Notice {
                    text,
                    is_error: true,
                })
            }
            Outcome::ClaudeStillRunning(job) => self.dialog = Some(Dialog::ForceQuit { job }),
            Outcome::NotLoggedIn(job) => self.dialog = Some(Dialog::NotLoggedIn { job }),
            Outcome::Installed(text) => {
                self.uninstalled = None;
                self.quit = true;
                self.notice = Some(Notice {
                    text,
                    is_error: false,
                });
            }
        }
    }

    /// Draw the window. Returns the job the user just asked for, if any.
    pub fn show(&mut self, ui: &mut Ui) -> Option<Job> {
        let palette = Palette::of(ui.visuals().dark_mode);
        let mut job = None;
        let Self {
            overview,
            load_error,
            busy,
            notice,
            new_label,
            dialog,
            uninstalled,
            quit: _,
            version,
            can_update,
        } = self;

        let bar = Frame::new()
            .fill(palette.background)
            .inner_margin(Margin::symmetric(16, 10));
        egui::Panel::bottom("status")
            .frame(bar)
            .show_separator_line(false)
            .show(ui, |ui| {
                status_bar(ui, &palette, busy.as_deref(), notice);
                if !version.is_empty() {
                    version_row(ui, &palette, version, *can_update, busy.is_none(), &mut job);
                }
            });

        let body = Frame::new().fill(palette.background).inner_margin(Margin {
            left: 16,
            right: 16,
            top: 14,
            bottom: 0,
        });
        egui::CentralPanel::default().frame(body).show(ui, |ui| {
            header(ui, &palette, overview.as_ref());
            if let Some(location) = uninstalled {
                ui.add_enabled_ui(busy.is_none(), |ui| {
                    install_card(ui, &palette, location, &mut job);
                });
                ui.add_space(6.0);
            }
            if let Some(error) = load_error {
                ui.colored_label(palette.bad, error.as_str());
            }
            let Some(overview) = overview.as_ref() else {
                if load_error.is_none() {
                    ui.label(RichText::new("Đang kiểm tra Claude Desktop…").color(palette.muted));
                }
                return;
            };
            ui.add_enabled_ui(busy.is_none(), |ui| {
                live_card(ui, &palette, overview, new_label, &mut job);
                ui.add_space(6.0);
                account_list(ui, &palette, overview, &mut job, dialog);
            });
        });

        show_dialog(ui.ctx(), &palette, dialog, &mut job);
        job
    }
}

/// The saved account that Claude signed out between two looks at it, if any.
fn newly_signed_out<'a>(previous: Option<&Overview>, current: &'a Overview) -> Option<&'a str> {
    let previous = previous?;
    current
        .accounts
        .iter()
        .map(|view| &view.account)
        .filter(|account| account.signed_out)
        .find(|account| {
            previous
                .accounts
                .iter()
                .any(|was| was.account.id == account.id && !was.account.signed_out)
        })
        .map(|account| account.label.as_str())
}

fn header(ui: &mut Ui, palette: &Palette, overview: Option<&Overview>) {
    Sides::new().show(
        ui,
        |ui| {
            ui.label(RichText::new(HEADING).heading());
        },
        |ui| {
            if let Some(overview) = overview {
                let (text, color) = if overview.claude_running {
                    ("Claude đang chạy", palette.good)
                } else {
                    ("Claude đang tắt", palette.muted)
                };
                ui.label(RichText::new(text).small().color(color));
                dot(ui, color);
            }
        },
    );
}

/// The app runs from a copy that will not last: offer to install it.
fn install_card(ui: &mut Ui, palette: &Palette, location: &Location, job: &mut Option<Job>) {
    let text = match location {
        Location::Installed => return,
        Location::Volume => String::from(
            "Ứng dụng đang chạy thẳng từ file .dmg nên chưa được cài. Bản này sẽ không còn khi \
             ổ đĩa được đẩy ra hoặc khi khởi động lại máy.",
        ),
        Location::Translocated => String::from(
            "macOS đang chạy ứng dụng từ một bản tạm vì nó chưa được chép vào Applications. \
             Bản tạm này sẽ không còn sau khi khởi động lại máy.",
        ),
        Location::Elsewhere(folder) => format!(
            "Ứng dụng đang chạy từ {} chứ không phải từ Applications, nên có thể không hiện \
             trong danh sách ứng dụng của máy.",
            folder.display()
        ),
    };
    card(ui, palette, |ui| {
        caption(ui, palette.warn, "CHƯA CÀI VÀO APPLICATIONS");
        ui.add(Label::new(text).wrap());
        ui.add_space(2.0);
        if ui
            .add(primary_button(palette, "Cài vào Applications"))
            .on_hover_text("Chép ứng dụng vào Applications rồi mở lại từ đó")
            .clicked()
        {
            *job = Some(Job::Install);
        }
    });
}

/// The account Claude is signed in to right now.
fn live_card(
    ui: &mut Ui,
    palette: &Palette,
    overview: &Overview,
    new_label: &mut String,
    job: &mut Option<Job>,
) {
    card(ui, palette, |ui| match &overview.live {
        LiveSession::Saved { id } => {
            caption(ui, palette.muted, "ĐANG DÙNG TRONG CLAUDE");
            if let Some(view) = overview.accounts.iter().find(|a| &a.account.id == id) {
                ui.add(
                    Label::new(RichText::new(&view.account.label).family(bold()).size(18.0))
                        .truncate(),
                );
                session_line(ui, palette, view);
            }
        }
        LiveSession::Unsaved { .. } => {
            caption(ui, palette.accent, "TÀI KHOẢN CHƯA LƯU");
            let prompt = ui.label(
                "Claude đang đăng nhập một tài khoản chưa có trong danh sách. \
                 Đặt tên để lưu lại:",
            );
            ui.horizontal(|ui| {
                let button_width = 132.0;
                let field_width =
                    (ui.available_width() - button_width - ui.spacing().item_spacing.x).max(80.0);
                let field = ui
                    .add(
                        TextEdit::singleline(new_label)
                            .hint_text("Ví dụ: Công việc")
                            .char_limit(MAX_LABEL_CHARS)
                            .desired_width(field_width),
                    )
                    .labelled_by(prompt.id);
                let entered =
                    field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let ready = !new_label.trim().is_empty();
                let clicked = ui
                    .add_enabled(ready, primary_button(palette, "Lưu tài khoản này"))
                    .clicked();
                if ready && (clicked || entered) {
                    *job = Some(Job::SaveCurrent {
                        label: new_label.clone(),
                        force_quit: false,
                        allow_unverified: false,
                    });
                }
            });
        }
        LiveSession::LoggedOut => {
            caption(ui, palette.muted, "CLAUDE CHƯA ĐĂNG NHẬP");
            ui.label(
                "Đăng nhập trong Claude Desktop. Tài khoản mới sẽ hiện ở đây để bạn lưu; tài \
                 khoản đã có trong danh sách sẽ được nhận ra.",
            );
            if !overview.claude_running && ui.button("Mở Claude").clicked() {
                *job = Some(Job::OpenClaude);
            }
        }
        LiveSession::Interrupted => {
            caption(ui, palette.warn, "LẦN ĐỔI TÀI KHOẢN TRƯỚC CHƯA XONG");
            ui.label("Hãy chọn một tài khoản bên dưới và bấm Chuyển để hoàn tất.");
        }
        LiveSession::NoDataDir => {
            caption(ui, palette.bad, "KHÔNG TÌM THẤY CLAUDE DESKTOP");
            ui.label("Hãy cài Claude Desktop và mở nó ít nhất một lần, rồi mở lại ứng dụng này.");
            if let Some(dir) = &overview.data_dir {
                ui.label(
                    RichText::new(format!("Đã tìm ở: {}", dir.display()))
                        .small()
                        .color(palette.muted),
                );
            }
        }
    });
}

fn account_list(
    ui: &mut Ui,
    palette: &Palette,
    overview: &Overview,
    job: &mut Option<Job>,
    dialog: &mut Option<Dialog>,
) {
    let can_add = overview.live != LiveSession::NoDataDir;
    Sides::new().show(
        ui,
        |ui| {
            ui.label(RichText::new("Tài khoản đã lưu").family(bold()).size(15.0));
            ui.label(RichText::new(overview.accounts.len().to_string()).color(palette.muted));
        },
        |ui| {
            let add = ui
                .add_enabled(can_add, Button::new("+  Thêm tài khoản"))
                .on_hover_text("Mở Claude ở màn hình đăng nhập để đăng nhập một tài khoản khác");
            if add.clicked() {
                *dialog = Some(Dialog::Add);
            }
        },
    );

    egui::ScrollArea::vertical()
        .auto_shrink([false, false])
        .show(ui, |ui| {
            if overview.accounts.is_empty() {
                ui.add_space(24.0);
                ui.vertical_centered(|ui| {
                    ui.label(RichText::new("Chưa có tài khoản nào được lưu.").color(palette.muted));
                });
            }
            for view in &overview.accounts {
                account_row(ui, palette, view, job, dialog);
            }
            ui.add_space(4.0);
        });
}

fn account_row(
    ui: &mut Ui,
    palette: &Palette,
    view: &AccountView,
    job: &mut Option<Job>,
    dialog: &mut Option<Dialog>,
) {
    let account = &view.account;
    card(ui, palette, |ui| {
        Sides::new().shrink_left().show(
            ui,
            |ui| {
                ui.vertical(|ui| {
                    ui.spacing_mut().item_spacing.y = 3.0;
                    ui.horizontal(|ui| {
                        ui.add(
                            Label::new(RichText::new(&account.label).family(bold()).size(15.0))
                                .truncate(),
                        );
                        if view.is_live {
                            badge(ui, palette, "Đang dùng");
                        }
                    });
                    session_line(ui, palette, view);
                });
            },
            |ui| {
                // Laid out right to left.
                if ui.button("Xoá").clicked() {
                    *dialog = Some(Dialog::Remove {
                        id: account.id.clone(),
                        label: account.label.clone(),
                    });
                }
                if ui.button("Đổi tên").clicked() {
                    *dialog = Some(Dialog::Rename {
                        id: account.id.clone(),
                        text: account.label.clone(),
                        focused: false,
                    });
                }
                if !view.is_live {
                    // A session Claude signed out is restored all the same: Claude then
                    // asks for the login of exactly this account.
                    let text = if account.signed_out {
                        "Đăng nhập lại"
                    } else {
                        "Chuyển"
                    };
                    let switch = ui.add_enabled(view.has_snapshot, primary_button(palette, text));
                    if switch.clicked() {
                        *job = Some(Job::Switch {
                            id: account.id.clone(),
                            force_quit: false,
                        });
                    }
                }
            },
        );
    });
}

/// One line about the state of an account's saved login.
fn session_line(ui: &mut Ui, palette: &Palette, view: &AccountView) {
    let (text, needs_attention) = session_text(view, now_unix());
    let color = if needs_attention {
        palette.warn
    } else {
        palette.muted
    };
    ui.add(Label::new(RichText::new(text).small().color(color)).truncate());
}

fn session_text(view: &AccountView, now: i64) -> (String, bool) {
    const DAY: i64 = 86_400;
    if !view.has_snapshot && !view.is_live {
        return (String::from("Chưa có phiên đăng nhập được lưu"), true);
    }
    if view.account.signed_out && !view.is_live {
        return (String::from("Đã bị đăng xuất khỏi Claude"), true);
    }
    match view.session {
        SessionProbe::LoggedIn {
            expires_unix: Some(expires),
        } if expires <= now => (String::from("Phiên đã hết hạn — cần đăng nhập lại"), true),
        SessionProbe::LoggedIn {
            expires_unix: Some(expires),
        } if expires - now < 3 * DAY => (format!("Phiên sắp hết hạn ({})", date(expires)), true),
        SessionProbe::LoggedIn {
            expires_unix: Some(expires),
        } => (format!("Phiên còn hạn đến {}", date(expires)), false),
        SessionProbe::LoggedIn { expires_unix: None } => {
            (String::from("Đã lưu phiên đăng nhập"), false)
        }
        SessionProbe::LoggedOut => (String::from("Bản lưu không có phiên đăng nhập"), true),
        SessionProbe::Unknown => (String::from("Không đọc được trạng thái phiên"), false),
    }
}

/// A Unix time as a local calendar date.
fn date(unix: i64) -> String {
    chrono::DateTime::from_timestamp(unix, 0)
        .map(|utc| {
            utc.with_timezone(&chrono::Local)
                .format("%d/%m/%Y")
                .to_string()
        })
        .unwrap_or_else(|| String::from("?"))
}

fn status_bar(ui: &mut Ui, palette: &Palette, busy: Option<&str>, notice: &mut Option<Notice>) {
    ui.spacing_mut().item_spacing.y = 6.0;
    if let Some(progress) = busy {
        ui.horizontal(|ui| {
            ui.add(egui::Spinner::new().size(16.0));
            ui.label(progress);
        });
    } else if let Some(current) = notice {
        let color = if current.is_error {
            palette.bad
        } else {
            palette.good
        };
        let mut dismissed = false;
        Sides::new()
            .shrink_left()
            .wrap_mode(egui::TextWrapMode::Wrap)
            .show(
                ui,
                |ui| {
                    ui.add(Label::new(RichText::new(&current.text).color(color)).wrap());
                },
                |ui| {
                    dismissed = ui.add(Button::new("Đóng").small()).clicked();
                },
            );
        if dismissed {
            *notice = None;
        }
    }
    ui.add(
        Label::new(
            RichText::new(
                "Lưu ý: đừng bấm “Log out” trong Claude, vì thao tác đó huỷ phiên đã lưu. \
                 Muốn đăng nhập tài khoản khác, hãy dùng “Thêm tài khoản”.",
            )
            .small()
            .color(palette.muted),
        )
        .wrap(),
    );
}

/// This build's version, and the button that updates it.
fn version_row(
    ui: &mut Ui,
    palette: &Palette,
    version: &str,
    can_update: bool,
    enabled: bool,
    job: &mut Option<Job>,
) {
    Sides::new().show(
        ui,
        |ui| {
            ui.label(
                RichText::new(format!("Phiên bản {version}"))
                    .small()
                    .color(palette.muted),
            );
        },
        |ui| {
            if !can_update {
                return;
            }
            let button = ui
                .add_enabled(enabled, Button::new("Cập nhật ứng dụng").small())
                .on_hover_text("Tìm bản mới trên GitHub; có thì tải về, cài và mở lại");
            if button.clicked() {
                *job = Some(Job::Update);
            }
        },
    );
}

fn show_dialog(
    ctx: &egui::Context,
    palette: &Palette,
    dialog: &mut Option<Dialog>,
    job: &mut Option<Job>,
) {
    let Some(current) = dialog.as_mut() else {
        return;
    };
    let frame = Frame::window(&ctx.global_style()).inner_margin(Margin::same(18));
    let modal = egui::Modal::new(egui::Id::unique("dialog")).frame(frame).show(ctx, |ui| {
        ui.set_width(350.0);
        match current {
            Dialog::Add => {
                dialog_text(
                    ui,
                    "Thêm tài khoản khác",
                    "Claude sẽ khởi động lại ở màn hình đăng nhập. Tài khoản đang dùng được lưu \
                     lại trước và không bị đăng xuất khỏi máy chủ.\n\nSau khi đăng nhập tài khoản \
                     mới trong Claude, quay lại đây để đặt tên và lưu.",
                );
                dialog_buttons(ui, true, primary_button(palette, "Tiếp tục"))
            }
            Dialog::Remove { label, .. } => {
                dialog_text(
                    ui,
                    &format!("Xoá “{label}”?"),
                    "Phiên đã lưu của tài khoản này sẽ bị xoá khỏi máy. Tài khoản Claude và \
                     phiên đang mở trong Claude không bị ảnh hưởng.",
                );
                let delete =
                    Button::new(RichText::new("Xoá").color(palette.on_accent)).fill(palette.bad);
                dialog_buttons(ui, true, delete)
            }
            Dialog::Rename { text, focused, .. } => {
                let title =
                    ui.label(RichText::new("Đổi tên tài khoản").family(bold()).size(16.0));
                let field = ui
                    .add(
                        TextEdit::singleline(text)
                            .char_limit(MAX_LABEL_CHARS)
                            .desired_width(f32::INFINITY),
                    )
                    .labelled_by(title.id);
                if !*focused {
                    field.request_focus();
                    *focused = true;
                }
                let entered =
                    field.lost_focus() && ui.input(|input| input.key_pressed(egui::Key::Enter));
                let ready = !text.trim().is_empty();
                let choice = dialog_buttons(ui, ready, primary_button(palette, "Lưu"));
                if ready && entered { Choice::Confirm } else { choice }
            }
            Dialog::ForceQuit { .. } => {
                dialog_text(
                    ui,
                    "Claude chưa thoát",
                    "Claude không tự thoát — có thể nó đang hiện một hộp thoại hoặc đang bận. \
                     Bạn có thể tự thoát Claude rồi thử lại, hoặc buộc thoát ngay (việc đang \
                     làm dở trong Claude có thể bị mất).",
                );
                dialog_buttons(ui, true, primary_button(palette, "Buộc thoát và tiếp tục"))
            }
            Dialog::NotLoggedIn { .. } => {
                dialog_text(
                    ui,
                    "Chưa thấy phiên đăng nhập",
                    "Không tìm thấy phiên đăng nhập nào trong Claude. Hãy đăng nhập trong Claude \
                     rồi lưu lại.\n\nNếu chắc chắn Claude đã đăng nhập, bạn vẫn có thể lưu trạng \
                     thái hiện tại.",
                );
                dialog_buttons(ui, true, Button::new("Vẫn lưu"))
            }
        }
    });

    let choice = modal.inner;
    if choice == Choice::Confirm {
        *job = Some(current.confirmed_job());
    }
    if choice != Choice::None || modal.should_close() {
        *dialog = None;
    }
}

fn dialog_text(ui: &mut Ui, title: &str, body: &str) {
    ui.label(RichText::new(title).family(bold()).size(16.0));
    ui.add(Label::new(body).wrap());
}

/// What the user picked in a dialog's button row this frame.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Choice {
    None,
    Confirm,
    Cancel,
}

/// The button row of a dialog: "Huỷ" and `confirm`.
fn dialog_buttons(ui: &mut Ui, confirm_enabled: bool, confirm: Button<'_>) -> Choice {
    ui.add_space(4.0);
    let mut choice = Choice::None;
    ui.with_layout(Layout::right_to_left(Align::Center), |ui| {
        if ui.add_enabled(confirm_enabled, confirm).clicked() {
            choice = Choice::Confirm;
        }
        if ui.button("Huỷ").clicked() {
            choice = Choice::Cancel;
        }
    });
    choice
}

fn card(ui: &mut Ui, palette: &Palette, add_contents: impl FnOnce(&mut Ui)) {
    Frame::new()
        .fill(palette.card)
        .stroke(Stroke::new(1.0, palette.card_stroke))
        .corner_radius(10)
        .inner_margin(Margin::symmetric(14, 12))
        .show(ui, |ui| {
            ui.set_width(ui.available_width());
            add_contents(ui);
        });
}

fn caption(ui: &mut Ui, color: egui::Color32, text: &str) {
    ui.label(RichText::new(text).family(bold()).size(11.0).color(color));
}

fn badge(ui: &mut Ui, palette: &Palette, text: &str) {
    Frame::new()
        .fill(palette.good_bg)
        .corner_radius(99)
        .inner_margin(Margin::symmetric(8, 1))
        .show(ui, |ui| {
            ui.label(RichText::new(text).small().color(palette.good));
        });
}

fn dot(ui: &mut Ui, color: egui::Color32) {
    let (rect, _) = ui.allocate_exact_size(egui::vec2(8.0, 8.0), egui::Sense::hover());
    ui.painter().circle_filled(rect.center(), 4.0, color);
}

fn primary_button<'a>(palette: &Palette, text: &'a str) -> Button<'a> {
    Button::new(RichText::new(text).color(palette.on_accent)).fill(palette.accent)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::store::Account;

    fn view(session: SessionProbe, has_snapshot: bool, is_live: bool) -> AccountView {
        AccountView {
            account: Account {
                id: "acc-1".into(),
                label: "A".into(),
                account_uuid: None,
                created_at: 0,
                saved_at: 0,
                last_used_at: None,
                signed_out: false,
            },
            is_live,
            has_snapshot,
            session,
        }
    }

    const NOW: i64 = 1_800_000_000;
    const DAY: i64 = 86_400;

    #[test]
    fn describes_the_saved_session() {
        let logged_in = |expires| SessionProbe::LoggedIn {
            expires_unix: expires,
        };

        let (text, attention) =
            session_text(&view(logged_in(Some(NOW + 30 * DAY)), true, false), NOW);
        assert!(text.starts_with("Phiên còn hạn đến "), "{text}");
        assert!(!attention);

        let (text, attention) = session_text(&view(logged_in(Some(NOW + DAY)), true, false), NOW);
        assert!(text.starts_with("Phiên sắp hết hạn ("), "{text}");
        assert!(attention);

        let (text, attention) = session_text(&view(logged_in(Some(NOW - 1)), true, false), NOW);
        assert!(text.starts_with("Phiên đã hết hạn"), "{text}");
        assert!(attention);

        assert_eq!(
            session_text(&view(logged_in(None), true, false), NOW),
            (String::from("Đã lưu phiên đăng nhập"), false)
        );
        assert!(session_text(&view(SessionProbe::LoggedOut, true, false), NOW).1);
        assert!(session_text(&view(SessionProbe::LoggedOut, false, false), NOW).1);
    }

    #[test]
    fn a_signed_out_account_says_so_whatever_its_cookie_claims() {
        let cookie = SessionProbe::LoggedIn {
            expires_unix: Some(NOW + 30 * DAY),
        };
        let mut lost = view(cookie, true, false);
        lost.account.signed_out = true;
        let (text, attention) = session_text(&lost, NOW);
        assert!(text.starts_with("Đã bị đăng xuất"), "{text}");
        assert!(attention);

        // Live again (the user logged back in): the live session is what counts.
        lost.is_live = true;
        let (text, _) = session_text(&lost, NOW);
        assert!(text.starts_with("Phiên còn hạn đến "), "{text}");
    }

    #[test]
    fn retried_jobs_carry_the_users_consent() {
        let switch = Job::Switch {
            id: "a".into(),
            force_quit: false,
        };
        assert_eq!(
            switch.forcing_quit(),
            Job::Switch {
                id: "a".into(),
                force_quit: true
            }
        );
        assert_eq!(
            Job::AddAccount { force_quit: false }.forcing_quit(),
            Job::AddAccount { force_quit: true }
        );
        let save = Job::SaveCurrent {
            label: "x".into(),
            force_quit: false,
            allow_unverified: false,
        };
        assert_eq!(
            save.clone().forcing_quit(),
            Job::SaveCurrent {
                label: "x".into(),
                force_quit: true,
                allow_unverified: false
            }
        );
        assert_eq!(
            save.allowing_unverified(),
            Job::SaveCurrent {
                label: "x".into(),
                force_quit: false,
                allow_unverified: true
            }
        );
        // Jobs that never quit Claude are unchanged.
        assert_eq!(
            Job::Remove { id: "a".into() }.forcing_quit(),
            Job::Remove { id: "a".into() }
        );
    }

    #[test]
    fn the_embedded_icon_is_a_usable_picture() {
        let icon = decode_icon();
        assert_eq!((icon.width, icon.height), (256, 256));
        assert_eq!(icon.rgba.len(), 256 * 256 * 4);
        // The tile covers the middle; the corners outside its rounding are see-through.
        let alpha = |x: usize, y: usize| icon.rgba[(y * 256 + x) * 4 + 3];
        assert_eq!(alpha(128, 128), 255);
        assert_eq!(alpha(0, 0), 0);
    }

    #[test]
    fn formats_dates_day_first() {
        let text = date(NOW);
        let parts: Vec<&str> = text.split('/').collect();
        assert_eq!(parts.len(), 3, "{text}");
        assert_eq!(parts[2], "2027");
    }
}
