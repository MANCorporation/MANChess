mod engine;
mod game;
mod render;
mod scene;

use std::cell::RefCell;
use std::rc::Rc;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc;
use std::time::Duration;

use adw::prelude::*;
use gtk::{gdk, gio, glib};
use shakmaty::{CastlingSide, Color, Move, Position, Role, Square};

use engine::Strength;
use game::{Game, Status};
use render::{FrameParams, Renderer};
use scene::{Highlight, Mark, Scene, BOARD_Y};

const APP_ID: &str = "com.mancorporation.Chess";
const APP_NAME: &str = "Chess";
const DEVELOPER: &str = "MAN Corporation";

#[derive(Clone, Copy, PartialEq, Eq)]
enum Player {
    Human,
    Computer,
}

struct Settings {
    show_legal: bool,
    show_last: bool,
    auto_rotate: bool,
    speed: u32, // 0 relaxed, 1 normal, 2 fast
    angle: f64,
}

impl Settings {
    fn speed_factor(&self) -> f64 {
        match self.speed {
            0 => 1.45,
            2 => 0.6,
            _ => 1.0,
        }
    }
}

struct Job {
    rx: mpsc::Receiver<Option<Move>>,
    stop: Arc<AtomicBool>,
    started: f64,
    hint: bool,
    result: Option<Option<Move>>,
}

struct Drag {
    idx: usize,
    from: Square,
    x0: f64,
    y0: f64,
    moved: bool,
    was_selected: bool,
}

struct Orbit {
    yaw0: f32,
    pitch0: f32,
}

struct State {
    game: Game,
    scene: Scene,
    renderer: Option<Renderer>,
    players: [Player; 2],
    strength: Strength,
    settings: Settings,
    selected: Option<Square>,
    drag: Option<Drag>,
    orbit: Option<Orbit>,
    hovered: Option<usize>,
    job: Option<Job>,
    hint: Option<(Move, f64)>,
    now: f64,
    last_frame: Option<f64>,
    awaiting_promotion: bool,
    generation: u64,
    gl_error: Option<String>,
}

fn pidx(c: Color) -> usize {
    if c == Color::White { 0 } else { 1 }
}

impl State {
    fn status(&self) -> Status {
        self.game.status()
    }

    fn human_to_move(&self) -> bool {
        self.players[pidx(self.game.turn())] == Player::Human
            && !self.status().is_over()
            && !self.awaiting_promotion
            && self.job.as_ref().map_or(true, |j| j.hint)
    }

    fn humans(&self) -> usize {
        self.players.iter().filter(|p| **p == Player::Human).count()
    }

    /// The square a move lands on from the user's point of view.
    fn dest(m: &Move) -> Square {
        match *m {
            Move::Castle { king, rook } => {
                let color = if king.rank() == shakmaty::Rank::First { Color::White } else { Color::Black };
                let side = if rook.file() > king.file() { CastlingSide::KingSide } else { CastlingSide::QueenSide };
                side.king_to(color)
            }
            _ => m.to(),
        }
    }

    fn moves_from(&self, from: Square) -> Vec<Move> {
        self.game.pos().legal_moves().into_iter().filter(|m| m.from() == Some(from)).collect()
    }

    fn highlights(&self) -> (Vec<Highlight>, Vec<(Square, Square, [f32; 4])>) {
        let mut hl = vec![];
        let mut arrows = vec![];
        let accent = accent_color();
        if self.settings.show_last {
            if let Some(m) = self.game.last_move() {
                let c = [0.98, 0.82, 0.25, 0.30];
                if let Some(f) = m.from() {
                    hl.push(Highlight { sq: f, color: c, mark: Mark::Fill });
                }
                hl.push(Highlight { sq: Self::dest(&m), color: c, mark: Mark::Fill });
            }
        }
        let pos = self.game.pos();
        if pos.is_check() {
            if let Some(k) = pos.board().king_of(pos.turn()) {
                let pulse = 0.75 + 0.2 * (self.now * 5.0).sin() as f32;
                hl.push(Highlight { sq: k, color: [0.93, 0.16, 0.16, pulse], mark: Mark::Glow });
            }
        }
        if let Some(sel) = self.selected {
            hl.push(Highlight { sq: sel, color: [accent[0], accent[1], accent[2], 0.38], mark: Mark::Fill });
            if self.settings.show_legal {
                let mut seen = vec![];
                for m in self.moves_from(sel) {
                    let d = Self::dest(&m);
                    if seen.contains(&d) {
                        continue;
                    }
                    seen.push(d);
                    // captures get a red outline, quiet moves the accent colour
                    let color = if m.is_capture() {
                        [0.88, 0.11, 0.14, 0.9]
                    } else {
                        [accent[0], accent[1], accent[2], 0.85]
                    };
                    hl.push(Highlight { sq: d, color, mark: Mark::Outline });
                }
            }
        }
        if let Some((m, until)) = self.hint {
            if self.now < until {
                let fade = ((until - self.now) / 0.6).clamp(0.0, 1.0) as f32;
                let pulse = 0.65 + 0.15 * (self.now * 3.0).sin() as f32;
                let c = [0.18, 0.76, 0.49, pulse * fade];
                if let Some(f) = m.from() {
                    arrows.push((f, Self::dest(&m), c));
                }
            }
        }
        (hl, arrows)
    }
}

fn accent_color() -> [f32; 3] {
    let c = adw::StyleManager::default().accent_color_rgba();
    [c.red(), c.green(), c.blue()]
}

struct Ui {
    window: adw::ApplicationWindow,
    area: gtk::GLArea,
    title: adw::WindowTitle,
    toasts: adw::ToastOverlay,
    thinking: gtk::Revealer,
    thinking_label: gtk::Label,
    log: gtk::ListBox,
    log_scroll: gtk::ScrolledWindow,
    undo: gio::SimpleAction,
    hint: gio::SimpleAction,
}

struct Ctx {
    ui: Ui,
    st: RefCell<State>,
}

type C = Rc<Ctx>;

fn main() -> glib::ExitCode {
    gio::resources_register_include!("chess.gresource").expect("bundled resources");
    glib::set_application_name(APP_NAME);
    glib::set_prgname(Some(APP_ID));
    let app = adw::Application::builder().application_id(APP_ID).build();
    app.connect_startup(|_| {
        load_css();
        gtk::Window::set_default_icon_name(APP_ID);
    });
    app.connect_activate(build_window);
    app.set_accels_for_action("win.new-game", &["<primary>n"]);
    app.set_accels_for_action("win.undo", &["<primary>z"]);
    app.set_accels_for_action("win.hint", &["<primary><shift>h"]);
    app.set_accels_for_action("win.rotate", &["<primary>r"]);
    app.set_accels_for_action("win.toggle-log", &["F9", "<primary>l"]);
    app.set_accels_for_action("app.preferences", &["<primary>comma"]);
    app.set_accels_for_action("app.quit", &["<primary>q"]);
    app.set_accels_for_action("window.close", &["<primary>w"]);
    app.run()
}

fn load_css() {
    let css = gtk::CssProvider::new();
    css.load_from_string(
        r#"
        .thinking-pill {
            border-radius: 999px;
            padding: 8px 18px 8px 14px;
            margin-bottom: 18px;
        }
        .thinking-pill label { font-weight: 600; }
        .move-number { min-width: 2.6em; }
        .move-san { min-width: 5em; font-feature-settings: "tnum"; }
        .log-row { padding: 6px 12px; }
        "#,
    );
    gtk::style_context_add_provider_for_display(
        &gdk::Display::default().expect("display"),
        &css,
        gtk::STYLE_PROVIDER_PRIORITY_APPLICATION,
    );
}

fn build_window(app: &adw::Application) {
    // ---------------- header bar
    let title = adw::WindowTitle::new("Chess", "White to Move");
    let header = adw::HeaderBar::new();
    header.set_title_widget(Some(&title));

    let new_btn = gtk::Button::builder()
        .icon_name("list-add-symbolic")
        .tooltip_text("New Game")
        .action_name("win.new-game")
        .build();
    let undo_btn = gtk::Button::builder()
        .icon_name("edit-undo-symbolic")
        .tooltip_text("Take Back Move")
        .action_name("win.undo")
        .build();
    let hint_btn = gtk::Button::builder()
        .icon_name("dialog-information-symbolic")
        .tooltip_text("Show Hint")
        .action_name("win.hint")
        .build();
    header.pack_start(&new_btn);
    header.pack_start(&undo_btn);
    header.pack_start(&hint_btn);

    let menu = gio::Menu::new();
    let sec1 = gio::Menu::new();
    sec1.append(Some("_New Game…"), Some("win.new-game"));
    sec1.append(Some("_Rotate Board"), Some("win.rotate"));
    sec1.append(Some("Show _Game Log"), Some("win.toggle-log"));
    menu.append_section(None, &sec1);
    let sec2 = gio::Menu::new();
    sec2.append(Some("_Preferences"), Some("app.preferences"));
    sec2.append(Some("_Keyboard Shortcuts"), Some("app.shortcuts"));
    sec2.append(Some("_About Chess"), Some("app.about"));
    menu.append_section(None, &sec2);
    let menu_btn = gtk::MenuButton::builder()
        .icon_name("open-menu-symbolic")
        .menu_model(&menu)
        .primary(true)
        .tooltip_text("Main Menu")
        .build();
    let log_toggle = gtk::ToggleButton::builder()
        .icon_name("sidebar-show-right-symbolic")
        .tooltip_text("Game Log")
        .build();
    header.pack_end(&menu_btn);
    header.pack_end(&log_toggle);

    // ---------------- board area
    let area = gtk::GLArea::new();
    area.set_has_depth_buffer(false);
    area.set_has_stencil_buffer(false);
    area.set_hexpand(true);
    area.set_vexpand(true);
    area.set_focusable(true);

    let thinking_label = gtk::Label::new(Some("Computer is thinking…"));
    let spinner = adw::Spinner::new();
    let pill = gtk::Box::new(gtk::Orientation::Horizontal, 10);
    pill.add_css_class("osd");
    pill.add_css_class("thinking-pill");
    pill.append(&spinner);
    pill.append(&thinking_label);
    let thinking = gtk::Revealer::builder()
        .transition_type(gtk::RevealerTransitionType::SlideUp)
        .transition_duration(250)
        .child(&pill)
        .halign(gtk::Align::Center)
        .valign(gtk::Align::End)
        .can_target(false)
        .build();

    let overlay = gtk::Overlay::new();
    overlay.set_child(Some(&area));
    overlay.add_overlay(&thinking);
    let toasts = adw::ToastOverlay::new();
    toasts.set_child(Some(&overlay));

    let main_view = adw::ToolbarView::new();
    main_view.add_top_bar(&header);
    main_view.set_content(Some(&toasts));

    // ---------------- game log sidebar
    let log = gtk::ListBox::new();
    log.add_css_class("navigation-sidebar");
    log.set_selection_mode(gtk::SelectionMode::Single);
    let placeholder = adw::StatusPage::builder()
        .icon_name("view-list-ordered-symbolic")
        .title("No Moves Yet")
        .description("Moves will be listed here.")
        .build();
    placeholder.add_css_class("compact");
    log.set_placeholder(Some(&placeholder));
    let log_scroll = gtk::ScrolledWindow::builder()
        .hscrollbar_policy(gtk::PolicyType::Never)
        .vexpand(true)
        .child(&log)
        .build();
    let side_header = adw::HeaderBar::builder()
        .title_widget(&adw::WindowTitle::new("Game Log", ""))
        .show_end_title_buttons(false)
        .show_start_title_buttons(false)
        .build();
    let side_view = adw::ToolbarView::new();
    side_view.add_top_bar(&side_header);
    side_view.set_content(Some(&log_scroll));

    let split = adw::OverlaySplitView::new();
    split.set_sidebar_position(gtk::PackType::End);
    split.set_sidebar(Some(&side_view));
    split.set_content(Some(&main_view));
    split.set_show_sidebar(false);
    split.set_max_sidebar_width(260.0);
    split.set_min_sidebar_width(200.0);
    log_toggle
        .bind_property("active", &split, "show-sidebar")
        .bidirectional()
        .sync_create()
        .build();

    let window = adw::ApplicationWindow::builder()
        .application(app)
        .title(APP_NAME)
        .icon_name(APP_ID)
        .default_width(1060)
        .default_height(780)
        .width_request(360)
        .height_request(320)
        .content(&split)
        .build();

    // collapse the log into an overlay on narrow windows
    let bp = adw::Breakpoint::new(adw::BreakpointCondition::new_length(
        adw::BreakpointConditionLengthType::MaxWidth,
        720.0,
        adw::LengthUnit::Sp,
    ));
    bp.add_setter(&split, "collapsed", Some(&true.to_value()));
    window.add_breakpoint(bp);

    let undo = gio::SimpleAction::new("undo", None);
    let hint = gio::SimpleAction::new("hint", None);

    let st = State {
        game: Game::new(),
        scene: Scene::new(&shakmaty::Chess::default().board().clone(), 0.0),
        renderer: None,
        players: [Player::Human, Player::Computer],
        strength: Strength::Intermediate,
        settings: Settings { show_legal: true, show_last: true, auto_rotate: true, speed: 1, angle: 55.0 },
        selected: None,
        drag: None,
        orbit: None,
        hovered: None,
        job: None,
        hint: None,
        now: 0.0,
        last_frame: None,
        awaiting_promotion: false,
        generation: 0,
        gl_error: None,
    };

    let c: C = Rc::new(Ctx {
        ui: Ui {
            window: window.clone(),
            area: area.clone(),
            title,
            toasts,
            thinking,
            thinking_label,
            log,
            log_scroll,
            undo: undo.clone(),
            hint: hint.clone(),
        },
        st: RefCell::new(st),
    });

    setup_gl(&c);
    setup_input(&c);
    setup_actions(&c, app, &split);

    // follow light/dark and accent changes
    let sm = adw::StyleManager::default();
    {
        let c = c.clone();
        sm.connect_dark_notify(move |_| c.ui.area.queue_render());
    }
    {
        let c = c.clone();
        sm.connect_accent_color_notify(move |_| c.ui.area.queue_render());
    }

    refresh_ui(&c);
    window.present();
    area.grab_focus();
    debug_window_hooks(&c, &split);
}

/// Testing hooks: `CHESS_WINSHOT=file.png` saves the whole window after
/// `CHESS_SHOT_AT` seconds; `CHESS_LOG=1` opens the log; `CHESS_DIALOG=new|prefs|over|about`.
fn debug_window_hooks(c: &C, split: &adw::OverlaySplitView) {
    if std::env::var_os("CHESS_LOG").is_some() {
        split.set_show_sidebar(true);
    }
    if let Ok(d) = std::env::var("CHESS_DIALOG") {
        let c2 = c.clone();
        glib::timeout_add_local_once(Duration::from_millis(1200), move || match d.as_str() {
            "new" => show_new_game(&c2),
            "prefs" => show_preferences(&c2),
            "over" => show_game_over(&c2),
            "about" => show_about(&c2),
            "keys" => show_shortcuts(&c2),
            _ => {}
        });
    }
    let Ok(path) = std::env::var("CHESS_WINSHOT") else { return };
    let at: f64 = std::env::var("CHESS_SHOT_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0);
    let win = c.ui.window.clone();
    glib::timeout_add_local_once(Duration::from_secs_f64(at), move || {
        let w = win.width();
        let h = win.height();
        let paintable = gtk::WidgetPaintable::new(Some(&win));
        let snap = gtk::Snapshot::new();
        paintable.snapshot(&snap, w as f64, h as f64);
        if let (Some(node), Some(renderer)) = (snap.to_node(), win.renderer()) {
            let tex = renderer.render_texture(node, None);
            let _ = tex.save_to_png(&path);
        }
        std::process::exit(0);
    });
}

// ======================================================================= GL

fn setup_gl(c: &C) {
    let area = &c.ui.area;
    {
        let c = c.clone();
        area.connect_realize(move |area| {
            area.make_current();
            if let Some(e) = area.error() {
                eprintln!("GL context error: {e}");
                c.st.borrow_mut().gl_error = Some(e.to_string());
                return;
            }
            let gl = render::load_gl();
            match Renderer::new(gl) {
                Ok(r) => c.st.borrow_mut().renderer = Some(r),
                Err(e) => {
                    eprintln!("renderer error: {e}");
                    c.st.borrow_mut().gl_error = Some(e);
                }
            }
        });
    }
    {
        let c = c.clone();
        area.connect_unrealize(move |area| {
            area.make_current();
            if let Some(mut r) = c.st.borrow_mut().renderer.take() {
                r.destroy();
            }
        });
    }
    {
        let c = c.clone();
        area.connect_render(move |area, _| {
            let mut st = c.st.borrow_mut();
            let scale = area.scale_factor();
            let w = area.width() * scale;
            let h = area.height() * scale;
            let (hl, arrows) = st.highlights();
            let selected = st.selected.and_then(|s| st.scene.piece_on(s));
            let dark = adw::StyleManager::default().is_dark();
            let time = st.now as f32;
            let hovered = st.hovered;
            let st = &mut *st;
            if let Some(r) = st.renderer.as_mut() {
                r.render(&FrameParams {
                    width: w,
                    height: h,
                    scene: &st.scene,
                    highlights: &hl,
                    arrows: &arrows,
                    dark,
                    selected,
                    hovered,
                    accent: accent_color(),
                    time,
                });
                debug_screenshot(r, w, h, st.now);
            }
            glib::Propagation::Stop
        });
    }
    {
        let c = c.clone();
        area.add_tick_callback(move |area, clock| {
            let now = clock.frame_time() as f64 / 1_000_000.0;
            tick(&c, now);
            let st = c.st.borrow();
            let busy = st.scene.animating()
                || !st.scene.camera.settled()
                || st.selected.is_some()
                || st.job.is_some()
                || st.drag.is_some()
                || st.game.pos().is_check()
                || st.hint.map_or(false, |(_, u)| now < u + 0.1)
                || std::env::var_os("CHESS_SHOT").is_some()
                || std::env::var_os("CHESS_WINSHOT").is_some();
            drop(st);
            if busy {
                area.queue_render();
            }
            glib::ControlFlow::Continue
        });
    }
}

/// `CHESS_SHOT=file.png CHESS_SHOT_AT=secs` saves one frame and exits (for testing).
fn debug_screenshot(r: &Renderer, w: i32, h: i32, now: f64) {
    thread_local!(static START: std::cell::Cell<f64> = const { std::cell::Cell::new(-1.0) });
    let Ok(path) = std::env::var("CHESS_SHOT") else { return };
    let at: f64 = std::env::var("CHESS_SHOT_AT").ok().and_then(|v| v.parse().ok()).unwrap_or(3.0);
    let start = START.with(|s| {
        if s.get() < 0.0 && now > 0.0 {
            s.set(now);
        }
        s.get()
    });
    if start > 0.0 && now - start >= at {
        let px = r.read_pixels(w, h);
        if let Some(img) = image::RgbaImage::from_raw(w as u32, h as u32, px) {
            let _ = img.save(&path);
        }
        std::process::exit(0);
    }
}

/// `CHESS_MOVES="e4 e5 Nf3"` plays moves at start-up (for testing).
fn debug_moves(c: &C) {
    let Ok(list) = std::env::var("CHESS_MOVES") else { return };
    for san in list.split_whitespace() {
        let m = {
            let st = c.st.borrow();
            san.parse::<shakmaty::san::San>().ok().and_then(|s| s.to_move(st.game.pos()).ok())
        };
        match m {
            Some(m) => commit_move(c, m),
            None => eprintln!("bad move {san}"),
        }
    }
    if let Ok(sel) = std::env::var("CHESS_SELECT") {
        if let Ok(sq) = sel.parse::<Square>() {
            let mut st = c.st.borrow_mut();
            st.selected = Some(sq);
            let i = st.scene.piece_on(sq);
            st.scene.set_lift(i);
        }
    }
}

fn tick(c: &C, now: f64) {
    let mut apply: Option<Move> = None;
    let mut hint_ready = None;
    {
        let mut st = c.st.borrow_mut();
        let first = st.last_frame.is_none();
        let dt = st.last_frame.map_or(0.016, |t| (now - t).clamp(0.0, 0.1)) as f32;
        st.last_frame = Some(now);
        st.now = now;
        if first {
            // start the intro now that we have a real clock
            let board = st.game.pos().board().clone();
            st.scene = Scene::new(&board, now);
            st.scene.speed = st.settings.speed_factor();
            let face = if st.players[0] == Player::Human || st.players[1] == Player::Computer {
                Color::White
            } else {
                Color::Black
            };
            st.scene.camera.face(face);
            st.scene.camera.target_pitch = (st.settings.angle as f32).to_radians();
            if let Ok(cam) = std::env::var("CHESS_CAM") {
                let v: Vec<f32> = cam.split(',').filter_map(|x| x.parse().ok()).collect();
                if v.len() == 3 {
                    let cm = &mut st.scene.camera;
                    cm.target_yaw = v[0].to_radians();
                    cm.target_pitch = v[1].to_radians();
                    cm.target_dist = v[2];
                    cm.yaw = cm.target_yaw;
                    cm.pitch = cm.target_pitch;
                    cm.dist = cm.target_dist;
                }
            }
            if let Ok(p) = std::env::var("CHESS_PLAYERS") {
                let b = p.as_bytes();
                let f = |x: u8| if x == b'c' { Player::Computer } else { Player::Human };
                if b.len() == 2 {
                    st.players = [f(b[0]), f(b[1])];
                }
            }
            drop(st);
            debug_moves(c);
            return;
        }
        st.scene.update(now, dt);

        // poll the engine
        let moving = st.scene.moving();
        if let Some(job) = st.job.as_mut() {
            if job.result.is_none() {
                if let Ok(r) = job.rx.try_recv() {
                    job.result = Some(r);
                }
            }
            let min_time = if job.hint { 0.2 } else { 0.55 };
            if let Some(r) = job.result {
                if now - job.started >= min_time && (!moving || job.hint) {
                    let hint = job.hint;
                    st.job = None;
                    if hint {
                        hint_ready = r;
                    } else {
                        apply = r;
                    }
                }
            }
        }
    }
    if let Some(m) = hint_ready {
        let mut st = c.st.borrow_mut();
        st.hint = Some((m, now + 4.0));
        let san = shakmaty::san::San::from_move(st.game.pos(), m).to_string();
        drop(st);
        let toast = adw::Toast::new(&format!("Hint: {}", pretty_san(&san)));
        toast.set_timeout(3);
        c.ui.toasts.add_toast(toast);
        update_thinking(c);
    }
    if let Some(m) = apply {
        commit_move(c, m);
    } else if c.st.borrow().job.is_none() {
        maybe_start_engine(c);
    }
}

// ======================================================================= game flow

fn maybe_start_engine(c: &C) {
    let mut st = c.st.borrow_mut();
    if st.job.is_some() || st.awaiting_promotion || st.status().is_over() || st.renderer.is_none() {
        return;
    }
    if st.players[pidx(st.game.turn())] != Player::Computer {
        return;
    }
    // let the intro / previous animation breathe a little
    if st.scene.moving() {
        return;
    }
    let strength = st.strength;
    start_job(&mut st, strength, false);
    drop(st);
    update_thinking(c);
}

fn start_job(st: &mut State, strength: Strength, hint: bool) {
    let pos = st.game.pos().clone();
    let history = st.game.history_hashes();
    let stop = Arc::new(AtomicBool::new(false));
    let (tx, rx) = mpsc::channel();
    let stop2 = stop.clone();
    std::thread::spawn(move || {
        let m = engine::best_move(&pos, &history, strength, stop2);
        let _ = tx.send(m);
    });
    st.job = Some(Job { rx, stop, started: st.now, hint, result: None });
}

fn cancel_job(st: &mut State) {
    if let Some(job) = st.job.take() {
        job.stop.store(true, Ordering::Relaxed);
    }
}

fn update_thinking(c: &C) {
    let st = c.st.borrow();
    match &st.job {
        Some(j) => {
            c.ui.thinking_label.set_label(if j.hint { "Looking for a good move…" } else { "Computer is thinking…" });
            c.ui.thinking.set_reveal_child(true);
        }
        None => c.ui.thinking.set_reveal_child(false),
    }
    drop(st);
    refresh_ui(c);
}

fn commit_move(c: &C, m: Move) {
    let status;
    let generation;
    {
        let mut st = c.st.borrow_mut();
        if !st.game.is_legal(m) {
            return;
        }
        if st.job.as_ref().is_some_and(|j| j.hint) {
            cancel_job(&mut st);
        }
        st.game.play(m);
        let now = st.now;
        let board = st.game.pos().board().clone();
        st.scene.sync(&board, Some(m), now);
        st.selected = None;
        st.hint = None;
        st.scene.set_lift(None);
        status = st.status();
        generation = st.generation;
        if let Status::Checkmate(winner) = status {
            st.scene.topple_king(!winner, now + 0.3);
        }
        // turn the board towards the next human in two-player games
        if !status.is_over() && st.humans() == 2 && st.settings.auto_rotate {
            let turn = st.game.turn();
            let c2 = c.clone();
            glib::timeout_add_local_once(Duration::from_millis(550), move || {
                let mut st = c2.st.borrow_mut();
                if st.generation == generation && st.game.turn() == turn {
                    st.scene.camera.face(turn);
                }
            });
        }
    }
    update_thinking(c);
    if status.is_over() {
        let c2 = c.clone();
        glib::timeout_add_local_once(Duration::from_millis(1500), move || {
            if c2.st.borrow().generation == generation && c2.st.borrow().status().is_over() {
                show_game_over(&c2);
            }
        });
    } else if c.st.borrow().game.pos().is_check() {
        // nothing extra: the title and the glowing king say it
    }
    c.ui.area.queue_render();
}

/// Attempt a user move from `from` to `to`. Returns true if a move was made
/// (or a promotion dialog is now open).
fn try_user_move(c: &C, from: Square, to: Square) -> bool {
    let candidates: Vec<Move> = {
        let st = c.st.borrow();
        st.moves_from(from).into_iter().filter(|m| State::dest(m) == to || m.to() == to).collect()
    };
    if candidates.is_empty() {
        return false;
    }
    if candidates.len() == 1 || candidates.iter().all(|m| m.promotion().is_none()) {
        commit_move(c, candidates[0]);
        return true;
    }
    // promotion: ask which piece
    c.st.borrow_mut().awaiting_promotion = true;
    let dlg = adw::AlertDialog::new(Some("Promote Pawn"), Some("Choose the piece your pawn becomes."));
    dlg.add_responses(&[("queen", "Queen"), ("rook", "Rook"), ("bishop", "Bishop"), ("knight", "Knight")]);
    dlg.set_response_appearance("queen", adw::ResponseAppearance::Suggested);
    dlg.set_default_response(Some("queen"));
    dlg.set_close_response("queen");
    dlg.set_prefer_wide_layout(true);
    let c2 = c.clone();
    dlg.connect_response(None, move |_, resp| {
        let role = match resp {
            "rook" => Role::Rook,
            "bishop" => Role::Bishop,
            "knight" => Role::Knight,
            _ => Role::Queen,
        };
        c2.st.borrow_mut().awaiting_promotion = false;
        if let Some(m) = candidates.iter().find(|m| m.promotion() == Some(role)) {
            commit_move(&c2, *m);
        }
    });
    dlg.present(Some(&c.ui.window));
    true
}

fn show_game_over(c: &C) {
    let status = c.st.borrow().status();
    let dlg = adw::AlertDialog::new(Some(status.heading()), Some(status.result_text()));
    dlg.add_responses(&[("close", "Review Board"), ("new", "New Game")]);
    dlg.set_response_appearance("new", adw::ResponseAppearance::Suggested);
    dlg.set_default_response(Some("new"));
    dlg.set_close_response("close");
    let c2 = c.clone();
    dlg.connect_response(None, move |_, resp| {
        if resp == "new" {
            show_new_game(&c2);
        }
    });
    dlg.present(Some(&c.ui.window));
}

fn new_game(c: &C, white: Player, black: Player, strength: Strength) {
    {
        let mut st = c.st.borrow_mut();
        cancel_job(&mut st);
        st.generation += 1;
        st.players = [white, black];
        st.strength = strength;
        st.game = Game::new();
        st.selected = None;
        st.hint = None;
        st.drag = None;
        st.awaiting_promotion = false;
        let now = st.now;
        let board = st.game.pos().board().clone();
        st.scene.reset(&board, now);
        let face = if white == Player::Human || black == Player::Computer { Color::White } else { Color::Black };
        st.scene.camera.face(face);
    }
    update_thinking(c);
    c.ui.area.queue_render();
}

fn undo(c: &C) {
    {
        let mut st = c.st.borrow_mut();
        let thinking_for_computer = st.job.as_ref().is_some_and(|j| !j.hint);
        cancel_job(&mut st);
        st.generation += 1;
        st.hint = None;
        st.selected = None;
        st.awaiting_promotion = false;
        if !thinking_for_computer || st.game.ply() > 0 {
            st.game.undo();
        }
        // keep undoing until a human is to move (vs computer games)
        if st.humans() >= 1 {
            while st.game.ply() > 0 && st.players[pidx(st.game.turn())] == Player::Computer {
                st.game.undo();
            }
        }
        let now = st.now;
        let board = st.game.pos().board().clone();
        st.scene.sync(&board, None, now);
        if st.humans() == 2 && st.settings.auto_rotate {
            let t = st.game.turn();
            st.scene.camera.face(t);
        }
        // in human vs computer where the human plays black and we went back to the start
        if st.humans() == 1 && st.players[pidx(st.game.turn())] == Player::Computer {
            // computer will move again from here
        }
    }
    update_thinking(c);
    c.ui.area.queue_render();
}

fn request_hint(c: &C) {
    let mut st = c.st.borrow_mut();
    if !st.human_to_move() || st.job.is_some() {
        return;
    }
    st.selected = None;
    start_job(&mut st, Strength::Advanced, true);
    drop(st);
    update_thinking(c);
}

fn refresh_ui(c: &C) {
    let st = c.st.borrow();
    let status = st.status();
    let pos = st.game.pos();
    let subtitle = if status.is_over() {
        format!("{} · {}", status.heading(), status.result_text())
    } else {
        let side = if pos.turn() == Color::White { "White" } else { "Black" };
        if pos.is_check() { format!("{side} to Move · Check!") } else { format!("{side} to Move") }
    };
    c.ui.title.set_subtitle(&subtitle);
    let who = |p: Player| if p == Player::Human { "Human" } else { "Computer" };
    c.ui.title.set_title(&format!("{} vs {}", who(st.players[0]), who(st.players[1])));

    c.ui.undo.set_enabled(st.game.ply() > 0 && (st.humans() > 0));
    c.ui.hint.set_enabled(st.human_to_move() && st.job.is_none());

    // rebuild the game log
    let log = &c.ui.log;
    while let Some(row) = log.row_at_index(0) {
        log.remove(&row);
    }
    let sans = st.game.sans();
    let mut last_row = None;
    for (i, pair) in sans.chunks(2).enumerate() {
        let row_box = gtk::Box::new(gtk::Orientation::Horizontal, 6);
        row_box.add_css_class("log-row");
        let num = gtk::Label::new(Some(&format!("{}.", i + 1)));
        num.add_css_class("dim-label");
        num.add_css_class("move-number");
        num.add_css_class("numeric");
        num.set_xalign(1.0);
        row_box.append(&num);
        for s in pair {
            let l = gtk::Label::new(Some(&pretty_san(s)));
            l.add_css_class("move-san");
            l.set_xalign(0.0);
            row_box.append(&l);
        }
        let row = gtk::ListBoxRow::new();
        row.set_child(Some(&row_box));
        row.set_activatable(false);
        log.append(&row);
        last_row = Some(row);
    }
    if let Some(row) = last_row {
        log.select_row(Some(&row));
        let adj = c.ui.log_scroll.vadjustment();
        glib::idle_add_local_once(move || {
            adj.set_value(adj.upper());
        });
    }
}

/// Standard algebraic notation with a typographic capture sign.
fn pretty_san(s: &str) -> String {
    s.replace('x', "×")
}

// ======================================================================= input

fn ray_at(c: &C, x: f64, y: f64) -> (glam::Vec3, glam::Vec3) {
    let w = c.ui.area.width().max(1) as f64;
    let h = c.ui.area.height().max(1) as f64;
    let nx = (2.0 * x / w - 1.0) as f32;
    let ny = (1.0 - 2.0 * y / h) as f32;
    let st = c.st.borrow();
    render::screen_ray(&st.scene, nx, ny, (w / h) as f32)
}

fn setup_input(c: &C) {
    let area = &c.ui.area;
    let drag = gtk::GestureDrag::new();
    drag.set_button(0);
    {
        let c = c.clone();
        drag.connect_drag_begin(move |g, x, y| {
            c.ui.area.grab_focus();
            let button = g.current_button();
            on_press(&c, x, y, button);
        });
    }
    {
        let c = c.clone();
        drag.connect_drag_update(move |g, dx, dy| {
            if let Some((x0, y0)) = g.start_point() {
                on_drag(&c, x0 + dx, y0 + dy, dx, dy);
            }
        });
    }
    {
        let c = c.clone();
        drag.connect_drag_end(move |g, dx, dy| {
            if let Some((x0, y0)) = g.start_point() {
                on_release(&c, x0 + dx, y0 + dy);
            }
        });
    }
    area.add_controller(drag);

    let scroll = gtk::EventControllerScroll::new(
        gtk::EventControllerScrollFlags::VERTICAL | gtk::EventControllerScrollFlags::KINETIC,
    );
    {
        let c = c.clone();
        scroll.connect_scroll(move |_, _, dy| {
            let mut st = c.st.borrow_mut();
            let d = (st.scene.camera.target_dist * (1.0 + dy as f32 * 0.06)).clamp(0.45, 1.8);
            st.scene.camera.target_dist = d;
            drop(st);
            c.ui.area.queue_render();
            glib::Propagation::Stop
        });
    }
    area.add_controller(scroll);

    let zoom = gtk::GestureZoom::new();
    {
        let c = c.clone();
        let base = Rc::new(std::cell::Cell::new(0.98f32));
        let b2 = base.clone();
        let c2 = c.clone();
        zoom.connect_begin(move |_, _| b2.set(c2.st.borrow().scene.camera.target_dist));
        zoom.connect_scale_changed(move |_, s| {
            let mut st = c.st.borrow_mut();
            st.scene.camera.target_dist = (base.get() / s as f32).clamp(0.45, 1.8);
            drop(st);
            c.ui.area.queue_render();
        });
    }
    area.add_controller(zoom);

    let motion = gtk::EventControllerMotion::new();
    {
        let c = c.clone();
        motion.connect_motion(move |_, x, y| on_hover(&c, x, y));
    }
    {
        let c = c.clone();
        motion.connect_leave(move |_| {
            c.st.borrow_mut().hovered = None;
            c.ui.area.queue_render();
        });
    }
    area.add_controller(motion);
}

fn own_piece(st: &State, idx: usize) -> bool {
    st.scene.pieces.get(idx).is_some_and(|p| p.piece.color == st.game.turn() && p.sq.is_some())
}

fn on_hover(c: &C, x: f64, y: f64) {
    if c.st.borrow().drag.is_some() || c.st.borrow().orbit.is_some() {
        return;
    }
    let (o, d) = ray_at(c, x, y);
    let mut st = c.st.borrow_mut();
    let hit = render::pick_piece(&st.scene, o, d).filter(|i| st.human_to_move() && own_piece(&st, *i));
    let target = st.selected.is_some()
        && render::ray_plane(o, d, BOARD_Y)
            .and_then(scene::square_at)
            .is_some_and(|sq| st.selected.is_some_and(|sel| st.moves_from(sel).iter().any(|m| State::dest(m) == sq)));
    let changed = st.hovered != hit;
    st.hovered = hit;
    drop(st);
    c.ui.area.set_cursor_from_name(Some(if hit.is_some() { "grab" } else if target { "pointer" } else { "default" }));
    if changed {
        c.ui.area.queue_render();
    }
}

fn on_press(c: &C, x: f64, y: f64, button: u32) {
    if button == 3 || button == 2 {
        let mut st = c.st.borrow_mut();
        let cam = &st.scene.camera;
        let o = Orbit { yaw0: cam.target_yaw, pitch0: cam.target_pitch };
        st.orbit = Some(o);
        return;
    }
    let (o, d) = ray_at(c, x, y);
    let sq = render::ray_plane(o, d, BOARD_Y).and_then(scene::square_at);
    let mut st = c.st.borrow_mut();
    let can_move = st.human_to_move();
    let hit = render::pick_piece(&st.scene, o, d);

    // clicking a legal destination of the selected piece
    if let (Some(sel), true) = (st.selected, can_move) {
        let target = hit.and_then(|i| st.scene.pieces[i].sq).filter(|_| !hit.is_some_and(|i| own_piece(&st, i))).or(sq);
        if let Some(t) = target {
            if st.moves_from(sel).iter().any(|m| State::dest(m) == t) {
                drop(st);
                try_user_move(c, sel, t);
                return;
            }
        }
    }

    if let Some(i) = hit.filter(|i| can_move && own_piece(&st, *i)) {
        let from = st.scene.pieces[i].sq.unwrap();
        let was_selected = st.selected == Some(from);
        st.selected = Some(from);
        st.hint = None;
        st.scene.set_lift(Some(i));
        st.drag = Some(Drag { idx: i, from, x0: x, y0: y, moved: false, was_selected });
        drop(st);
        c.ui.area.set_cursor_from_name(Some("grabbing"));
        c.ui.area.queue_render();
        return;
    }

    if sq.is_none() || !can_move || hit.is_none() {
        // empty space or not our turn: orbit the camera
        if sq.is_none() || hit.is_none() {
            st.selected = None;
            st.scene.set_lift(None);
        }
        if sq.is_none() {
            let cam = &st.scene.camera;
            let o = Orbit { yaw0: cam.target_yaw, pitch0: cam.target_pitch };
            st.orbit = Some(o);
        }
    }
    drop(st);
    c.ui.area.queue_render();
}

fn on_drag(c: &C, x: f64, y: f64, dx: f64, dy: f64) {
    let mut st = c.st.borrow_mut();
    if let Some(o) = &st.orbit {
        let yaw = o.yaw0 - dx as f32 * 0.008;
        let pitch = (o.pitch0 + dy as f32 * 0.005).clamp(0.30, 1.50);
        let cam = &mut st.scene.camera;
        cam.target_yaw = yaw;
        cam.target_pitch = pitch;
        drop(st);
        c.ui.area.queue_render();
        return;
    }
    let Some(drag) = st.drag.as_mut() else { return };
    if !drag.moved && (x - drag.x0).hypot(y - drag.y0) < 5.0 {
        return;
    }
    drag.moved = true;
    let idx = drag.idx;
    drop(st);
    let (o, d) = ray_at(c, x, y);
    let mut st = c.st.borrow_mut();
    if let Some(p) = render::ray_plane(o, d, BOARD_Y + 0.02) {
        let p = glam::Vec3::new(p.x.clamp(-0.3, 0.3), BOARD_Y, p.z.clamp(-0.3, 0.3));
        if let Some(vp) = st.scene.pieces.get_mut(idx) {
            vp.drag_pos = Some(p);
            vp.lift_target = 0.022;
        }
    }
    drop(st);
    c.ui.area.queue_render();
}

fn on_release(c: &C, x: f64, y: f64) {
    let orbit = c.st.borrow_mut().orbit.take();
    if orbit.is_some() {
        // snap pitch into the comfortable range
        let mut st = c.st.borrow_mut();
        st.settings.angle = st.scene.camera.target_pitch.to_degrees() as f64;
        return;
    }
    let drag = c.st.borrow_mut().drag.take();
    let Some(drag) = drag else { return };
    c.ui.area.set_cursor_from_name(Some("default"));
    if drag.moved {
        // drop: use the piece's projected position on the board
        let (o, d) = ray_at(c, x, y);
        let to = render::ray_plane(o, d, BOARD_Y + 0.02).and_then(scene::square_at);
        let moved = to.is_some_and(|t| t != drag.from && try_user_move(c, drag.from, t));
        if !moved {
            let mut st = c.st.borrow_mut();
            let now = st.now;
            st.scene.snap_back(drag.idx, now);
            if let Some(p) = st.scene.pieces.get_mut(drag.idx) {
                p.lift_target = 0.012;
            }
        }
    } else if drag.was_selected {
        // second click on the same piece deselects it
        let mut st = c.st.borrow_mut();
        st.selected = None;
        st.scene.set_lift(None);
    }
    c.ui.area.queue_render();
}

// ======================================================================= actions & dialogs

fn setup_actions(c: &C, app: &adw::Application, split: &adw::OverlaySplitView) {
    let win = &c.ui.window;

    let new_game_a = gio::SimpleAction::new("new-game", None);
    {
        let c = c.clone();
        new_game_a.connect_activate(move |_, _| show_new_game(&c));
    }
    win.add_action(&new_game_a);

    {
        let c2 = c.clone();
        c.ui.undo.connect_activate(move |_, _| undo(&c2));
    }
    win.add_action(&c.ui.undo);

    {
        let c2 = c.clone();
        c.ui.hint.connect_activate(move |_, _| request_hint(&c2));
    }
    win.add_action(&c.ui.hint);

    let rotate = gio::SimpleAction::new("rotate", None);
    {
        let c = c.clone();
        rotate.connect_activate(move |_, _| {
            c.st.borrow_mut().scene.camera.target_yaw += std::f32::consts::PI;
            c.ui.area.queue_render();
        });
    }
    win.add_action(&rotate);

    let toggle_log = gio::SimpleAction::new("toggle-log", None);
    {
        let split = split.clone();
        toggle_log.connect_activate(move |_, _| split.set_show_sidebar(!split.shows_sidebar()));
    }
    win.add_action(&toggle_log);

    if app.lookup_action("preferences").is_none() {
        let prefs = gio::SimpleAction::new("preferences", None);
        {
            let c = c.clone();
            prefs.connect_activate(move |_, _| show_preferences(&c));
        }
        app.add_action(&prefs);

        let about = gio::SimpleAction::new("about", None);
        {
            let c = c.clone();
            about.connect_activate(move |_, _| show_about(&c));
        }
        app.add_action(&about);

        let shortcuts = gio::SimpleAction::new("shortcuts", None);
        {
            let c = c.clone();
            shortcuts.connect_activate(move |_, _| show_shortcuts(&c));
        }
        app.add_action(&shortcuts);

        let quit = gio::SimpleAction::new("quit", None);
        {
            let app = app.clone();
            quit.connect_activate(move |_, _| app.quit());
        }
        app.add_action(&quit);
    }
}

fn player_model() -> gtk::StringList {
    gtk::StringList::new(&["Human", "Computer"])
}

fn strength_model() -> gtk::StringList {
    let labels: Vec<&str> = Strength::ALL.iter().map(|s| s.label()).collect();
    gtk::StringList::new(&labels)
}

fn show_new_game(c: &C) {
    let (players, strength) = {
        let st = c.st.borrow();
        (st.players, st.strength)
    };
    let dlg = adw::AlertDialog::new(Some("New Game"), Some("Choose who plays each side."));
    let group = adw::PreferencesGroup::new();
    let white = adw::ComboRow::builder()
        .title("White")
        .model(&player_model())
        .selected(if players[0] == Player::Human { 0 } else { 1 })
        .build();
    let black = adw::ComboRow::builder()
        .title("Black")
        .model(&player_model())
        .selected(if players[1] == Player::Human { 0 } else { 1 })
        .build();
    let level = adw::ComboRow::builder()
        .title("Computer Strength")
        .model(&strength_model())
        .selected(strength.index())
        .build();
    group.add(&white);
    group.add(&black);
    group.add(&level);
    let update_level = {
        let level = level.clone();
        let white = white.clone();
        let black = black.clone();
        move || level.set_sensitive(white.selected() == 1 || black.selected() == 1)
    };
    update_level();
    {
        let u = update_level.clone();
        white.connect_selected_notify(move |_| u());
    }
    {
        let u = update_level.clone();
        black.connect_selected_notify(move |_| u());
    }
    dlg.set_extra_child(Some(&group));
    dlg.add_responses(&[("cancel", "Cancel"), ("start", "Start Game")]);
    dlg.set_response_appearance("start", adw::ResponseAppearance::Suggested);
    dlg.set_default_response(Some("start"));
    dlg.set_close_response("cancel");
    let c2 = c.clone();
    dlg.connect_response(None, move |_, resp| {
        if resp == "start" {
            let p = |i: u32| if i == 0 { Player::Human } else { Player::Computer };
            new_game(&c2, p(white.selected()), p(black.selected()), Strength::from_index(level.selected()));
        }
    });
    dlg.present(Some(&c.ui.window));
}

fn show_preferences(c: &C) {
    let st = c.st.borrow();
    let dlg = adw::PreferencesDialog::new();
    let page = adw::PreferencesPage::builder().title("General").icon_name("preferences-system-symbolic").build();

    let board = adw::PreferencesGroup::builder().title("Board").build();
    let legal = adw::SwitchRow::builder()
        .title("Show Legal Moves")
        .subtitle("Outline the squares a picked-up piece can move to")
        .active(st.settings.show_legal)
        .build();
    let last = adw::SwitchRow::builder().title("Highlight Last Move").active(st.settings.show_last).build();
    let rotate = adw::SwitchRow::builder()
        .title("Turn Board Between Players")
        .subtitle("In two-player games, face the side to move")
        .active(st.settings.auto_rotate)
        .build();
    let angle = adw::SpinRow::with_range(20.0, 85.0, 1.0);
    angle.set_title("Viewing Angle");
    angle.set_subtitle("Degrees above the board");
    angle.set_value(st.settings.angle);
    board.add(&legal);
    board.add(&last);
    board.add(&rotate);
    board.add(&angle);

    let anim = adw::PreferencesGroup::builder().title("Animation").build();
    let speed = adw::ComboRow::builder()
        .title("Piece Speed")
        .model(&gtk::StringList::new(&["Relaxed", "Normal", "Fast"]))
        .selected(st.settings.speed)
        .build();
    anim.add(&speed);

    let comp = adw::PreferencesGroup::builder().title("Computer").build();
    let level = adw::ComboRow::builder()
        .title("Strength")
        .subtitle("Applies to the next computer move")
        .model(&strength_model())
        .selected(st.strength.index())
        .build();
    comp.add(&level);
    drop(st);

    page.add(&board);
    page.add(&anim);
    page.add(&comp);
    dlg.add(&page);

    {
        let c = c.clone();
        legal.connect_active_notify(move |r| {
            c.st.borrow_mut().settings.show_legal = r.is_active();
            c.ui.area.queue_render();
        });
    }
    {
        let c = c.clone();
        last.connect_active_notify(move |r| {
            c.st.borrow_mut().settings.show_last = r.is_active();
            c.ui.area.queue_render();
        });
    }
    {
        let c = c.clone();
        rotate.connect_active_notify(move |r| c.st.borrow_mut().settings.auto_rotate = r.is_active());
    }
    {
        let c = c.clone();
        angle.connect_value_notify(move |r| {
            let mut st = c.st.borrow_mut();
            st.settings.angle = r.value();
            st.scene.camera.target_pitch = (r.value() as f32).to_radians();
            drop(st);
            c.ui.area.queue_render();
        });
    }
    {
        let c = c.clone();
        speed.connect_selected_notify(move |r| {
            let mut st = c.st.borrow_mut();
            st.settings.speed = r.selected();
            st.scene.speed = st.settings.speed_factor();
        });
    }
    {
        let c = c.clone();
        level.connect_selected_notify(move |r| c.st.borrow_mut().strength = Strength::from_index(r.selected()));
    }
    dlg.present(Some(&c.ui.window));
}

fn show_about(c: &C) {
    let about = adw::AboutDialog::builder()
        .application_name(APP_NAME)
        .application_icon(APP_ID)
        .developer_name(DEVELOPER)
        .developers([DEVELOPER])
        .copyright("© 2026 MAN Corporation")
        .version(env!("CARGO_PKG_VERSION_MAJOR"))
        .comments("A 3D chess game for GNOME, written in Rust with GTK 4 and libadwaita.")
        .license_type(gtk::License::MitX11)
        .build();
    about.add_credit_section(Some("3D Models"), &["Steek Stook (CC0)"]);
    about.add_credit_section(Some("Board Texture"), &["Wilfredor, “Chess game Staunton No. 6” (CC0)"]);
    about.add_acknowledgement_section(Some("Built With"), &["GTK https://gtk.org", "libadwaita https://gnome.pages.gitlab.gnome.org/libadwaita/", "shakmaty https://crates.io/crates/shakmaty"]);
    about.present(Some(&c.ui.window));
}

fn show_shortcuts(c: &C) {
    let dlg = adw::PreferencesDialog::new();
    dlg.set_title("Keyboard Shortcuts");
    dlg.set_search_enabled(false);
    let page = adw::PreferencesPage::new();
    let primary = if cfg!(target_os = "macos") { "⌘" } else { "Ctrl+" };
    let groups: [(&str, Vec<(String, &str)>); 3] = [
        ("Game", vec![
            (format!("{primary}N"), "New game"),
            (format!("{primary}Z"), "Take back move"),
            (format!("{primary}Shift+H"), "Show hint"),
        ]),
        ("Board", vec![
            (format!("{primary}R"), "Rotate board"),
            ("Right-drag / drag background".into(), "Orbit camera"),
            ("Scroll / pinch".into(), "Zoom"),
        ]),
        ("Window", vec![
            ("F9".into(), "Toggle game log"),
            (format!("{primary},"), "Preferences"),
            (format!("{primary}Q"), "Quit"),
        ]),
    ];
    for (title, items) in groups {
        let g = adw::PreferencesGroup::builder().title(title).build();
        for (keys, what) in items {
            let row = adw::ActionRow::builder().title(what).build();
            let l = gtk::Label::new(Some(&keys));
            l.add_css_class("dim-label");
            row.add_suffix(&l);
            g.add(&row);
        }
        page.add(&g);
    }
    dlg.add(&page);
    dlg.present(Some(&c.ui.window));
}
