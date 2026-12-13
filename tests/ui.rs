//! Drives the window headlessly: clicks and typing must turn into the right jobs.
//!
//! `renders_previews` additionally paints each screen to
//! `target/tmp/ui-preview/*.png` when a GPU is available, so the layout can be reviewed
//! without launching the app (and without a real Claude installation).

use eframe::egui::{self, Theme, accesskit::Role};
use egui_kittest::Harness;
use egui_kittest::kittest::Queryable;
use std::path::PathBuf;

use app_switch_claude::cookies::SessionProbe;
use app_switch_claude::fsutil::now_unix;
use app_switch_claude::install::Location;
use app_switch_claude::store::Account;
use app_switch_claude::switcher::{AccountView, LiveSession, Overview};
use app_switch_claude::ui::{Job, Outcome, View, style};

const DAY: i64 = 86_400;

struct Screen {
    view: View,
    jobs: Vec<Job>,
}

fn account(id: &str, label: &str, is_live: bool, session: SessionProbe) -> AccountView {
    AccountView {
        account: Account {
            id: id.to_owned(),
            label: label.to_owned(),
            account_uuid: Some(format!("uuid-{id}")),
            created_at: now_unix() - 40 * DAY,
            saved_at: now_unix() - DAY,
            last_used_at: None,
            signed_out: false,
        },
        is_live,
        has_snapshot: true,
        session,
    }
}

fn logged_in(days_left: i64) -> SessionProbe {
    SessionProbe::LoggedIn {
        expires_unix: Some(now_unix() + days_left * DAY),
    }
}

fn overview(live: LiveSession, claude_running: bool, accounts: Vec<AccountView>) -> Overview {
    Overview {
        data_dir: Some(PathBuf::from(
            "/Users/me/Library/Application Support/Claude",
        )),
        store_dir: PathBuf::from("/Users/me/Library/Application Support/AppSwitchClaude"),
        claude_running,
        live,
        accounts,
    }
}

/// Two saved accounts, the first of which Claude is using.
fn two_accounts() -> Overview {
    overview(
        LiveSession::Saved { id: "work".into() },
        true,
        vec![
            account("work", "Công việc", true, logged_in(27)),
            account("home", "Cá nhân", false, logged_in(12)),
        ],
    )
}

fn screen(overview: Overview) -> Screen {
    let mut view = View::default();
    view.set_overview(Ok(overview));
    Screen {
        view,
        jobs: Vec::new(),
    }
}

fn harness(screen: Screen, theme: Theme) -> Harness<'static, Screen> {
    Harness::builder()
        .with_size(egui::vec2(500.0, 640.0))
        .with_pixels_per_point(2.0)
        .with_theme(theme)
        .with_context_setup(style::apply)
        .build_ui_state(
            |ui, screen: &mut Screen| {
                if let Some(job) = screen.view.show(ui) {
                    screen.view.job_started();
                    screen.jobs.push(job);
                }
            },
            screen,
        )
}

/// Run a few frames. (`Harness::run` waits for the UI to stop repainting, which never
/// happens while the progress spinner is on screen.)
fn settle(harness: &mut Harness<'_, Screen>) {
    harness.run_steps(4);
}

fn open(overview: Overview) -> Harness<'static, Screen> {
    let mut harness = harness(screen(overview), Theme::Light);
    settle(&mut harness);
    harness
}

#[test]
fn clicking_switch_asks_for_that_account() {
    let mut harness = open(two_accounts());
    // The account in use has no switch button, so there is exactly one.
    harness.get_by_label("Chuyển").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().jobs,
        [Job::Switch {
            id: "home".into(),
            force_quit: false
        }]
    );
    // While the job runs the window shows progress.
    assert!(harness.state().view.is_busy());
    harness.get_by_label("Đang xử lý…");
}

#[test]
fn naming_an_unsaved_session_saves_it() {
    let live = LiveSession::Unsaved {
        account_uuid: Some("uuid-new".into()),
    };
    let mut harness = open(overview(
        live,
        true,
        vec![account("work", "Công việc", false, logged_in(20))],
    ));

    // Nothing to save until a name is typed.
    harness.get_by_label("Lưu tài khoản này").click();
    settle(&mut harness);
    assert!(harness.state().jobs.is_empty());

    let field = harness.get_by_role(Role::TextInput);
    field.focus();
    field.type_text("Dự án mới");
    settle(&mut harness);
    harness.get_by_label("Lưu tài khoản này").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().jobs,
        [Job::SaveCurrent {
            label: "Dự án mới".into(),
            force_quit: false,
            allow_unverified: false
        }]
    );
}

#[test]
fn removing_needs_confirmation() {
    let mut harness = open(two_accounts());
    let row_buttons = harness.get_all_by_label("Xoá").count();
    assert_eq!(row_buttons, 2);

    // Open the dialog for the second account, then back out.
    harness.get_all_by_label("Xoá").last().unwrap().click();
    settle(&mut harness);
    harness.get_by_label("Xoá “Cá nhân”?");
    harness.get_by_label("Huỷ").click();
    settle(&mut harness);
    assert!(harness.state().jobs.is_empty());
    assert!(harness.query_by_label("Xoá “Cá nhân”?").is_none());

    // Open it again and confirm with the dialog's own button (drawn last).
    harness.get_all_by_label("Xoá").last().unwrap().click();
    settle(&mut harness);
    assert_eq!(harness.get_all_by_label("Xoá").count(), row_buttons + 1);
    harness.get_all_by_label("Xoá").last().unwrap().click();
    settle(&mut harness);
    assert_eq!(harness.state().jobs, [Job::Remove { id: "home".into() }]);
}

#[test]
fn adding_an_account_explains_what_happens_first() {
    let mut harness = open(two_accounts());
    harness.get_by_label("+  Thêm tài khoản").click();
    settle(&mut harness);
    assert!(harness.state().jobs.is_empty());
    harness.get_by_label("Thêm tài khoản khác");
    harness.get_by_label("Tiếp tục").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().jobs,
        [Job::AddAccount { force_quit: false }]
    );
}

#[test]
fn renaming_sends_the_new_name() {
    let mut harness = open(two_accounts());
    harness.get_all_by_label("Đổi tên").next().unwrap().click();
    settle(&mut harness);
    let field = harness.get_by_role(Role::TextInput);
    assert_eq!(field.value().as_deref(), Some("Công việc"));
    field.type_text(" 2");
    settle(&mut harness);
    harness.get_by_label("Lưu").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().jobs,
        [Job::Rename {
            id: "work".into(),
            label: "Công việc 2".into()
        }]
    );
}

#[test]
fn a_stuck_claude_is_only_force_quit_with_consent() {
    let mut harness = open(two_accounts());
    let pending = Job::Switch {
        id: "home".into(),
        force_quit: false,
    };
    harness.state_mut().view.job_started();
    harness
        .state_mut()
        .view
        .job_finished(Outcome::ClaudeStillRunning(pending));
    settle(&mut harness);
    harness.get_by_label("Claude chưa thoát");
    assert!(harness.state().jobs.is_empty());

    harness.get_by_label("Buộc thoát và tiếp tục").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().jobs,
        [Job::Switch {
            id: "home".into(),
            force_quit: true
        }]
    );
}

#[test]
fn saving_without_a_login_needs_consent() {
    let mut harness = open(two_accounts());
    let pending = Job::SaveCurrent {
        label: "X".into(),
        force_quit: false,
        allow_unverified: false,
    };
    harness.state_mut().view.job_started();
    harness
        .state_mut()
        .view
        .job_finished(Outcome::NotLoggedIn(pending));
    settle(&mut harness);
    harness.get_by_label("Chưa thấy phiên đăng nhập");
    harness.get_by_label("Vẫn lưu").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().jobs,
        [Job::SaveCurrent {
            label: "X".into(),
            force_quit: false,
            allow_unverified: true
        }]
    );
}

#[test]
fn nothing_can_be_started_while_a_job_runs() {
    let mut harness = open(two_accounts());
    harness.state_mut().view.job_started();
    harness
        .state_mut()
        .view
        .set_progress("Đang thoát Claude…".into());
    settle(&mut harness);
    harness.get_by_label("Đang thoát Claude…");
    harness.get_by_label("Chuyển").click();
    harness.get_by_label("+  Thêm tài khoản").click();
    settle(&mut harness);
    assert!(harness.state().jobs.is_empty());
}

#[test]
fn results_and_errors_are_shown_and_can_be_dismissed() {
    let mut harness = open(two_accounts());
    harness.state_mut().view.job_started();
    harness
        .state_mut()
        .view
        .job_finished(Outcome::Done("Đã chuyển sang “Cá nhân”.".into()));
    settle(&mut harness);
    harness.get_by_label("Đã chuyển sang “Cá nhân”.");
    harness.get_by_label("Đóng").click();
    settle(&mut harness);
    assert!(
        harness
            .query_by_label("Đã chuyển sang “Cá nhân”.")
            .is_none()
    );

    harness
        .state_mut()
        .view
        .job_finished(Outcome::Failed("Không ghi được tệp.".into()));
    settle(&mut harness);
    harness.get_by_label("Không ghi được tệp.");
}

#[test]
fn a_logged_out_claude_can_be_opened_from_here() {
    let mut harness = open(overview(LiveSession::LoggedOut, false, Vec::new()));
    harness.get_by_label("Chưa có tài khoản nào được lưu.");
    harness.get_by_label("Mở Claude").click();
    settle(&mut harness);
    assert_eq!(harness.state().jobs, [Job::OpenClaude]);
}

#[test]
fn a_missing_claude_install_is_explained() {
    let mut missing = overview(LiveSession::NoDataDir, false, Vec::new());
    missing.data_dir = None;
    let mut harness = open(missing);
    harness.get_by_label("KHÔNG TÌM THẤY CLAUDE DESKTOP");
    // Adding an account makes no sense without Claude.
    harness.get_by_label("+  Thêm tài khoản").click();
    settle(&mut harness);
    assert!(harness.query_by_label("Thêm tài khoản khác").is_none());
}

#[test]
fn a_startup_failure_is_shown_instead_of_an_empty_window() {
    let mut view = View::default();
    view.set_overview(Err(
        "Ứng dụng này đang mở ở một cửa sổ khác. Hãy dùng cửa sổ đó.".into(),
    ));
    let mut harness = harness(
        Screen {
            view,
            jobs: Vec::new(),
        },
        Theme::Light,
    );
    settle(&mut harness);
    harness.get_by_label("Ứng dụng này đang mở ở một cửa sổ khác. Hãy dùng cửa sổ đó.");
    // Nothing else is offered while the state is unknown.
    assert!(harness.query_by_label("+  Thêm tài khoản").is_none());
}

/// What the user's own first test ran into: "dev" was logged out inside Claude, "cty" is in
/// use, and Claude is at its login screen after refusing the old session of "dev".
fn after_a_log_out_inside_claude() -> Overview {
    let mut dev = account("dev", "dev", false, logged_in(26));
    dev.account.signed_out = true;
    overview(
        LiveSession::LoggedOut,
        true,
        vec![dev, account("cty", "cty", false, logged_in(28))],
    )
}

#[test]
fn a_signed_out_account_offers_to_log_in_again() {
    let mut harness = open(after_a_log_out_inside_claude());
    harness.get_by_label("CLAUDE CHƯA ĐĂNG NHẬP");
    harness.get_by_label("Đã bị đăng xuất khỏi Claude");
    // The other account still switches as usual; exactly one of each button exists.
    harness.get_by_label("Chuyển");
    // Claude is already running, so there is nothing to open.
    assert!(harness.query_by_label("Mở Claude").is_none());

    harness.get_by_label("Đăng nhập lại").click();
    settle(&mut harness);
    assert_eq!(
        harness.state().jobs,
        [Job::Switch {
            id: "dev".into(),
            force_quit: false
        }]
    );
}

#[test]
fn says_so_the_moment_claude_signs_a_saved_account_out() {
    let mut harness = open(two_accounts());
    let mut signed_out = two_accounts();
    signed_out.live = LiveSession::LoggedOut;
    signed_out.accounts[0].is_live = false;
    signed_out.accounts[0].account.signed_out = true;

    harness
        .state_mut()
        .view
        .set_overview(Ok(signed_out.clone()));
    settle(&mut harness);
    let notice = "Claude đã đăng xuất “Công việc” nên phiên đã lưu của tài khoản này không còn \
                  dùng được. Hãy đăng nhập lại “Công việc” trong Claude.";
    harness.get_by_label(notice);

    // Said once: dismissing it is final while nothing new happens.
    harness.get_by_label("Đóng").click();
    harness.state_mut().view.set_overview(Ok(signed_out));
    settle(&mut harness);
    assert!(harness.query_by_label(notice).is_none());
}

#[test]
fn an_account_already_signed_out_at_startup_raises_no_alarm() {
    let harness = open(after_a_log_out_inside_claude());
    assert!(harness.query_by_label("Đóng").is_none());
}

/// Running from the disk image, the way the user's install went wrong: the window says the
/// app is not installed and installs it on request.
#[test]
fn an_app_running_from_its_disk_image_offers_to_install_itself() {
    let mut screen = screen(two_accounts());
    screen.view.set_location(Some(Location::Volume));
    let mut harness = harness(screen, Theme::Light);
    settle(&mut harness);
    harness.get_by_label("CHƯA CÀI VÀO APPLICATIONS");
    harness.get_by_label(
        "Ứng dụng đang chạy thẳng từ file .dmg nên chưa được cài. Bản này sẽ không còn khi ổ \
         đĩa được đẩy ra hoặc khi khởi động lại máy.",
    );
    // The accounts are still there to use meanwhile.
    harness.get_by_label("Chuyển");

    harness.get_by_label("Cài vào Applications").click();
    settle(&mut harness);
    assert_eq!(harness.state().jobs, [Job::Install]);
    assert!(harness.state().view.is_busy());
    assert!(!harness.state().view.wants_to_quit());
}

#[test]
fn every_temporary_place_is_explained() {
    for (location, text) in [
        (
            Location::Translocated,
            "macOS đang chạy ứng dụng từ một bản tạm vì nó chưa được chép vào Applications. Bản \
             tạm này sẽ không còn sau khi khởi động lại máy.",
        ),
        (
            Location::Elsewhere(PathBuf::from("/Users/me/Downloads")),
            "Ứng dụng đang chạy từ /Users/me/Downloads chứ không phải từ Applications, nên có \
             thể không hiện trong danh sách ứng dụng của máy.",
        ),
    ] {
        let mut screen = screen(two_accounts());
        screen.view.set_location(Some(location));
        let mut harness = harness(screen, Theme::Light);
        settle(&mut harness);
        harness.get_by_label(text);
        harness.get_by_label("Cài vào Applications");
    }
}

#[test]
fn an_installed_app_says_nothing_about_installing() {
    for location in [None, Some(Location::Installed)] {
        let mut screen = screen(two_accounts());
        screen.view.set_location(location);
        let mut harness = harness(screen, Theme::Light);
        settle(&mut harness);
        assert!(
            harness
                .query_by_label("CHƯA CÀI VÀO APPLICATIONS")
                .is_none()
        );
        assert!(harness.query_by_label("Cài vào Applications").is_none());
    }
}

#[test]
fn after_installing_the_window_hands_over_to_the_installed_copy() {
    let mut screen = screen(two_accounts());
    screen.view.set_location(Some(Location::Volume));
    let mut harness = harness(screen, Theme::Light);
    settle(&mut harness);
    harness.get_by_label("Cài vào Applications").click();
    settle(&mut harness);

    harness.state_mut().view.job_finished(Outcome::Installed(
        "Đã cài vào /Applications. Ứng dụng đang mở lại từ đó…".into(),
    ));
    settle(&mut harness);
    assert!(harness.state().view.wants_to_quit());
    assert!(harness.query_by_label("Cài vào Applications").is_none());
    harness.get_by_label("Đã cài vào /Applications. Ứng dụng đang mở lại từ đó…");
}

#[test]
fn a_failed_install_keeps_the_offer() {
    let mut screen = screen(two_accounts());
    screen.view.set_location(Some(Location::Volume));
    let mut harness = harness(screen, Theme::Light);
    settle(&mut harness);
    harness.get_by_label("Cài vào Applications").click();
    settle(&mut harness);

    harness.state_mut().view.job_finished(Outcome::Failed(
        "Chưa cài được: Không có quyền chép ứng dụng vào /Applications.".into(),
    ));
    settle(&mut harness);
    assert!(!harness.state().view.wants_to_quit());
    harness.get_by_label("Chưa cài được: Không có quyền chép ứng dụng vào /Applications.");
    harness.get_by_label("Cài vào Applications");
}

#[test]
fn the_window_shows_its_version_and_updates_on_request() {
    let mut screen = screen(two_accounts());
    screen.view.set_version("0.1.4", true);
    let mut harness = harness(screen, Theme::Light);
    settle(&mut harness);
    harness.get_by_label("Phiên bản 0.1.4");

    harness.get_by_label("Cập nhật ứng dụng").click();
    settle(&mut harness);
    assert_eq!(harness.state().jobs, [Job::Update]);
    assert!(harness.state().view.is_busy());

    // The worker reports its steps, then hands over to the new version.
    harness
        .state_mut()
        .view
        .set_progress("Đang tải bản 0.1.5 (11.9 MB)…".into());
    settle(&mut harness);
    harness.get_by_label("Đang tải bản 0.1.5 (11.9 MB)…");
    harness.state_mut().view.job_finished(Outcome::Installed(
        "Đã cài bản 0.1.5. Ứng dụng đang mở lại…".into(),
    ));
    settle(&mut harness);
    assert!(harness.state().view.wants_to_quit());
}

#[test]
fn an_app_already_up_to_date_says_so_and_stays_open() {
    let mut screen = screen(two_accounts());
    screen.view.set_version("0.1.4", true);
    let mut harness = harness(screen, Theme::Light);
    settle(&mut harness);
    harness.get_by_label("Cập nhật ứng dụng").click();
    settle(&mut harness);
    harness
        .state_mut()
        .view
        .job_finished(Outcome::Done("Bạn đang dùng bản mới nhất (0.1.4).".into()));
    settle(&mut harness);
    harness.get_by_label("Bạn đang dùng bản mới nhất (0.1.4).");
    assert!(!harness.state().view.wants_to_quit());
    // It can be asked again.
    harness.get_by_label("Cập nhật ứng dụng").click();
    settle(&mut harness);
    assert_eq!(harness.state().jobs, [Job::Update, Job::Update]);
}

#[test]
fn updating_waits_while_another_job_runs() {
    let mut screen = screen(two_accounts());
    screen.view.set_version("0.1.4", true);
    let mut harness = harness(screen, Theme::Light);
    harness.state_mut().view.job_started();
    settle(&mut harness);
    harness.get_by_label("Cập nhật ứng dụng").click();
    settle(&mut harness);
    assert!(harness.state().jobs.is_empty());
}

#[test]
fn an_app_that_cannot_update_itself_only_shows_its_version() {
    let mut screen = screen(two_accounts());
    screen.view.set_version("0.1.4", false);
    let mut harness = harness(screen, Theme::Light);
    settle(&mut harness);
    harness.get_by_label("Phiên bản 0.1.4");
    assert!(harness.query_by_label("Cập nhật ứng dụng").is_none());
}

/// Paint the main screens to PNG files for visual review.
#[test]
fn renders_previews() {
    let out_dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("ui-preview");
    std::fs::create_dir_all(&out_dir).unwrap();

    let many = || {
        overview(
            LiveSession::Saved { id: "work".into() },
            true,
            vec![
                account("work", "Công việc", true, logged_in(27)),
                account("home", "Cá nhân", false, logged_in(12)),
                account(
                    "team",
                    "Nhóm dự án Ánh Dương — tài khoản dùng chung của cả phòng",
                    false,
                    logged_in(2),
                ),
                account("old", "Thử nghiệm", false, logged_in(-3)),
            ],
        )
    };

    let mut screens: Vec<(&str, Theme, Screen)> = Vec::new();

    let mut done = screen(many());
    done.view
        .job_finished(Outcome::Done("Đã chuyển sang “Công việc”.".into()));
    screens.push(("main-light", Theme::Light, done));
    screens.push(("main-dark", Theme::Dark, screen(many())));

    let unsaved = LiveSession::Unsaved { account_uuid: None };
    let one = vec![account("work", "Công việc", false, logged_in(27))];
    screens.push((
        "unsaved-light",
        Theme::Light,
        screen(overview(unsaved.clone(), true, one.clone())),
    ));
    screens.push((
        "unsaved-dark",
        Theme::Dark,
        screen(overview(unsaved, true, one)),
    ));
    screens.push((
        "empty-light",
        Theme::Light,
        screen(overview(LiveSession::LoggedOut, false, Vec::new())),
    ));

    let mut busy = screen(many());
    busy.view.job_started();
    busy.view
        .set_progress("Đang nạp phiên của “Cá nhân”…".into());
    screens.push(("busy-dark", Theme::Dark, busy));

    let mut nobody_live = many().accounts;
    nobody_live[0].is_live = false;
    let mut failed = screen(overview(LiveSession::Interrupted, false, nobody_live));
    failed.view.job_finished(Outcome::Failed(
        "Claude đã được mở lại trong lúc đang đổi tài khoản. Hãy bấm Chuyển lần nữa.".into(),
    ));
    screens.push(("error-light", Theme::Light, failed));

    let mut lost = screen(two_accounts());
    let mut signed_out = after_a_log_out_inside_claude();
    signed_out.accounts[0].account.id = "work".into();
    signed_out.accounts[0].account.label = "Công việc".into();
    lost.view.set_overview(Ok(signed_out));
    screens.push(("signed-out-light", Theme::Light, lost));
    screens.push((
        "signed-out-dark",
        Theme::Dark,
        screen(after_a_log_out_inside_claude()),
    ));

    let mut with_version = screen(two_accounts());
    with_version.view.set_version("0.1.4", true);
    with_version
        .view
        .job_finished(Outcome::Done("Bạn đang dùng bản mới nhất (0.1.4).".into()));
    screens.push(("version-light", Theme::Light, with_version));
    let mut updating = screen(two_accounts());
    updating.view.set_version("0.1.4", true);
    updating.view.job_started();
    updating
        .view
        .set_progress("Đang tải bản 0.1.5 (11.9 MB)…".into());
    screens.push(("updating-dark", Theme::Dark, updating));

    let mut from_image = screen(two_accounts());
    from_image.view.set_location(Some(Location::Volume));
    screens.push(("not-installed-light", Theme::Light, from_image));
    let mut translocated = screen(two_accounts());
    translocated.view.set_location(Some(Location::Translocated));
    screens.push(("not-installed-dark", Theme::Dark, translocated));

    let mut stuck = screen(many());
    stuck
        .view
        .job_finished(Outcome::ClaudeStillRunning(Job::Switch {
            id: "home".into(),
            force_quit: false,
        }));
    screens.push(("dialog-force-quit-dark", Theme::Dark, stuck));

    let mut painted = 0;
    for (name, theme, screen) in screens {
        let mut harness = harness(screen, theme);
        settle(&mut harness);
        match harness.render() {
            Ok(image) => {
                image.save(out_dir.join(format!("{name}.png"))).unwrap();
                painted += 1;
            }
            // No GPU (some CI machines): the screens above were still laid out and checked.
            Err(error) => eprintln!("skipping the picture of {name}: {error}"),
        }
    }

    // The add dialog is reached by clicking, like a user would.
    let mut harness = open(two_accounts());
    harness.get_by_label("+  Thêm tài khoản").click();
    settle(&mut harness);
    if let Ok(image) = harness.render() {
        image.save(out_dir.join("dialog-add-light.png")).unwrap();
        painted += 1;
    }
    eprintln!("painted {painted} previews into {}", out_dir.display());
}
