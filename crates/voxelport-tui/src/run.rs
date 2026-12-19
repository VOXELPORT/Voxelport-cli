//! The live loop: keys in, server events in, screen out.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use ratatui::crossterm::event::{self, Event as Term, KeyCode, KeyEventKind, KeyModifiers};
use tokio::sync::Notify;
use voxelport_core::server_process::{Event, ServerProcess, StopPolicy};
use voxelport_core::bedrock_endpoint::{endpoint_ready, remember_bedrock_endpoint, Endpoint, FullEndpoint};
use voxelport_core::tunnel::Tunnel;
use voxelport_core::webcontrol::Outcome as WebOutcome;
use voxelport_core::profiles;
use voxelport_core::sleep::{who_is_there, SleepSchedule, SleepSettings};

use crate::app::{Action, App, Key};
use crate::auto::{self, BackupClock};
use crate::jobs;
use crate::menu::{Ctx, Effect, Menu, Outcome, WebState};
use crate::online::{self, Online};
use crate::public::{load_address, Public, Route, Signal};
use crate::setup::{self, Launch};
use crate::ui;
use crate::web::{self, Web};
use crate::wizard::Wizard;

async fn launch(server: &ServerProcess, launch: Launch) -> Result<(), String> {
    match launch {
        Launch::Java(cfg) => server.start(&cfg).await,
        Launch::Bedrock(dir) => server.start_bedrock(&dir).await,
    }
    .map_err(|e| e.to_string())
}

fn key_of(code: KeyCode) -> Option<Key> {
    Some(match code {
        KeyCode::Up => Key::Up,
        KeyCode::Down => Key::Down,
        KeyCode::Enter => Key::Enter,
        KeyCode::Esc => Key::Esc,
        KeyCode::Backspace => Key::Backspace,
        KeyCode::Tab => Key::Tab,
        KeyCode::Char(c) => Key::Char(c),
        _ => return None,
    })
}

/// Ask again as often as the window app does.
const RECHECK: Duration = Duration::from_secs(15 * 60);
/// How long quitting waits for the relay to hear the goodbye.
const GOODBYE: Duration = Duration::from_secs(3);

enum Note {
    SignInUrl(String),
    SignedIn(Result<(), String>),
    Checked,
    Pasted(Result<(), String>),
    Route(u64, Route),
    /// A line about something being prepared, for the console.
    Preparing(String),
    Launch(u64, Result<(Launch, Option<FullEndpoint>), String>),
    Versions(&'static str, Result<Vec<String>, String>),
    Installing(String),
    Installed(Result<String, String>),
    Job(String, Effect, Result<String, String>),
    Found(String, Effect, Result<Vec<crate::menu::Hit>, String>),
    InviteLink(String, Effect, Result<String, String>),
    InviteList(String, Effect, Result<Vec<(i64, String)>, String>),
    WebChecked(String, String),
    /// A backup finished: which server, why it was made (manual, auto or stop) and how it went.
    Backed(String, &'static str, Result<String, String>),
    /// How many players the running server reported, for auto-sleep (None: it did not answer).
    Counted(String, Option<u64>),
    /// cli.voxelport.in has a newer version.
    UpdateAvailable(String),
    /// The update was installed (where) or failed (why).
    Updated(Result<PathBuf, String>),
}

/// How often the app asks cli.voxelport.in whether a newer version is out.
const UPDATE_CHECK: Duration = Duration::from_secs(6 * 60 * 60);

fn now_ms() -> i64 {
    (voxelport_core::account::system_clock())()
}

/// Starts a backup of the server (live when it runs), unless one is being made already.
#[allow(clippy::too_many_arguments)]
fn start_backup(app: &mut App, server: &ServerProcess, saved: &Arc<Notify>, data: &Path, id: &str, reason: &'static str, live: bool, tx: &tokio::sync::mpsc::UnboundedSender<Note>) -> bool {
    if app.backing_up {
        return false;
    }
    app.backing_up = true;
    if reason != "stop" {
        app.log(format!("[VoxelPort] {} backup: saving the world…", if reason == "auto" { "Automatic" } else { "Making a" }));
    }
    let (tx, data, id) = (tx.clone(), data.to_path_buf(), id.to_string());
    if live {
        let (server, saved) = (server.clone(), saved.clone());
        tokio::spawn(async move {
            let result = auto::live_backup(server, saved, data, id.clone(), reason).await;
            let _ = tx.send(Note::Backed(id, reason, result));
        });
    } else {
        tokio::task::spawn_blocking(move || {
            let result = jobs::backup_as(&data, &id, reason);
            let _ = tx.send(Note::Backed(id, reason, result));
        });
    }
    true
}

fn web_state(data: &Path, id: &str, online: &Online, web: &Web) -> WebState {
    let (on, chosen) = web::saved(data);
    WebState { allowed: online.web_allowed(), on: on && chosen.as_deref() == Some(id), perk: web.perk() }
}

fn context(data: &Path, id: &str, app: &App, server: &ServerProcess, web: WebState) -> Ctx {
    let mine = app.running.as_deref() == Some(id);
    Ctx { data: data.to_path_buf(), id: id.to_string(), running: mine, online: if mine { server.online_names() } else { Vec::new() }, public: mine && app.public.as_deref().is_some_and(|a| a != "connecting"), web }
}

/// Gets a server ready on another task (Java may have to be downloaded), then asks for it to be launched.
fn prepare(attempt: u64, data: &Path, id: &str, token: &str, tx: &tokio::sync::mpsc::UnboundedSender<Note>) {
    let (tx, data, id, token) = (tx.clone(), data.to_path_buf(), id.to_string(), token.to_string());
    tokio::spawn(async move {
        let say = tx.clone();
        let ready = setup::prepare(&data, &id, &token, move |line| {
            let _ = say.send(Note::Preparing(line));
        })
        .await;
        let _ = tx.send(Note::Launch(attempt, ready));
    });
}

/// Opens a text file in the person's editor and waits. The app's own key reading stops meanwhile, so a terminal editor
/// gets every key.
fn edit(path: &Path, paused: &AtomicBool) -> Result<(), String> {
    let editor = std::env::var("VISUAL").or_else(|_| std::env::var("EDITOR")).unwrap_or_else(|_| if cfg!(windows) { "notepad".into() } else { "nano".into() });
    paused.store(true, Ordering::SeqCst);
    std::thread::sleep(Duration::from_millis(150));
    ratatui::restore();
    println!("Editing {} - close the editor to come back.", path.display());
    let result = std::process::Command::new(&editor).arg(path).status();
    let _ = ratatui::try_init();
    paused.store(false, Ordering::SeqCst);
    result.map(|_| ()).map_err(|e| format!("Couldn't open {editor}: {e}"))
}

/// Marks a server as starting and gets it ready on another task.
fn begin(app: &mut App, id: &str, starting: &mut u64, restarted_for: &mut Option<FullEndpoint>, data: &Path, token: &str, tx: &tokio::sync::mpsc::UnboundedSender<Note>) {
    app.running = Some(id.to_string());
    app.status = "preparing".into();
    *restarted_for = None;
    *starting += 1;
    prepare(*starting, data, id, token, tx);
}

fn kind_of(data: &Path, id: &str) -> String {
    profiles::get(data, id).and_then(|p| p["type"].as_str().map(str::to_string)).unwrap_or_default()
}

fn has_backups(data: &Path, id: &str) -> bool {
    !voxelport_core::backups::list_backups(&crate::menu::backup_dir(data, id)).is_empty()
}

fn newest_backup(data: &Path, id: &str) -> Option<i64> {
    voxelport_core::backups::list_backups(&crate::menu::backup_dir(data, id)).first().map(|b| b.created_at)
}

fn account_state(online: &Online, app: &mut App) {
    app.allowed = online.gate().allowed;
    app.account = online.label();
}

fn stopped(app: &mut App) {
    app.running = None;
    app.input = None;
    app.players = 0;
    app.online_names.clear();
    app.online_since = None;
}

pub async fn run(data: PathBuf, mut app: App) -> Result<(), String> {
    let (server, mut events) = ServerProcess::new(StopPolicy { grace: Duration::from_secs(30) });
    // The terminal library reads keys by blocking, so it gets a thread of its own.
    let (tx, mut keys) = tokio::sync::mpsc::unbounded_channel();
    let paused = Arc::new(AtomicBool::new(false));
    let reader_paused = paused.clone();
    std::thread::spawn(move || loop {
        if reader_paused.load(Ordering::SeqCst) {
            std::thread::sleep(Duration::from_millis(50));
            continue;
        }
        match event::poll(Duration::from_millis(100)) {
            Ok(false) => {}
            Ok(true) => {
                if !event::read().is_ok_and(|e| tx.send(e).is_ok()) {
                    break;
                }
            }
            Err(_) => break,
        }
    });
    // Which server the open options menu is about.
    let mut menu_for = String::new();
    let (notes_tx, mut notes) = tokio::sync::mpsc::unbounded_channel();
    let url_tx = notes_tx.clone();
    let online = Online::new(&data, move |url| {
        let _ = url_tx.send(Note::SignInUrl(url));
    });
    let account = online.account.clone();
    let checked = notes_tx.clone();
    tokio::spawn(async move {
        loop {
            account.refresh_config().await;
            account.refresh_status().await;
            if checked.send(Note::Checked).is_err() {
                break;
            }
            tokio::time::sleep(RECHECK).await;
        }
    });
    // Look for a newer version now and then; the header shows it and u installs it.
    let update_tx = notes_tx.clone();
    tokio::spawn(async move {
        loop {
            if let Ok(Ok(latest)) = tokio::task::spawn_blocking(crate::update::latest).await {
                if crate::update::is_newer(&latest, crate::update::current()) && update_tx.send(Note::UpdateAvailable(latest)).is_err() {
                    break;
                }
            }
            tokio::time::sleep(UPDATE_CHECK).await;
        }
    });
    let mut public = Public::new(&data);
    // What the running server was started advertising to Bedrock players, and the one restart done to correct it.
    let mut advertised: Option<FullEndpoint> = None;
    let mut restarted_for: Option<FullEndpoint> = None;
    // A restart for Bedrock keeps the tunnel: the server is briefly not running, but still the public one.
    let mut restarting = false;
    // Which start is being prepared; stopping moves it on, so a late answer starts nothing.
    let mut starting: u64 = 0;
    account_state(&online, &mut app);
    let (mut web, mut web_requests) = Web::new(online.account.clone(), &online.token);
    // Keeps what the web page sees current even while nothing else happens.
    let mut tick = tokio::time::interval(Duration::from_secs(1));
    // Automatic backups and auto-sleep. `saved` hears the server's "Saved the game" for a live backup.
    let saved = Arc::new(Notify::new());
    let mut clock = BackupClock::default();
    let sleep_cfg = Arc::new(Mutex::new(SleepSettings { auto: false, idle_min: 20 }));
    let sleep_due = Arc::new(AtomicBool::new(false));
    let mut schedule = {
        let (cfg, due) = (sleep_cfg.clone(), sleep_due.clone());
        SleepSchedule::new(move || *cfg.lock().unwrap(), move || due.store(true, Ordering::SeqCst))
    };
    let mut checks = tokio::time::interval(auto::CHECK_EVERY);
    // When a wake-up start was last tried, a wake that waits for a backup to finish, and the server that just stopped.
    let mut last_wake: i64 = i64::MIN / 2;
    let mut wake_after_backup: Option<String> = None;
    let mut just_stopped: Option<String> = None;
    app.detachable = std::env::var_os("VOXELPORT_BACKGROUND").is_some();
    if app.detachable {
        app.message = "Ctrl+D leaves this running in the background.".into();
    }
    // init() also restores the terminal if the program panics.
    let mut terminal = ratatui::try_init().map_err(|e| format!("This needs an interactive terminal ({e})."))?;
    let result = loop {
        if let Err(e) = terminal.draw(|f| ui::draw(f, &app)) {
            break Err(e.to_string());
        }
        // A server that is no longer running has nothing to be public, unless it sleeps and waits to be woken.
        if app.running.is_none() && app.public.is_some() && app.asleep.is_none() {
            public.close();
            (app.public, app.bedrock) = (None, None);
        }
        if app.running.is_none() {
            restarting = false;
        }
        if app.public.is_some() {
            if let Some(address) = public.address() {
                app.public = Some(address);
            }
            app.bedrock = public.bedrock_address();
        }
        tokio::select! {
            _ = tick.tick() => {
                let (on, chosen) = web::saved(&data);
                web.sync(on, online.web_allowed());
                if web.is_listening() {
                    let mine = chosen.is_some() && chosen == app.running;
                    let (players, lines) = if mine { (server.online_names(), server.recent_logs()) } else { (Vec::new(), Vec::new()) };
                    web.publish(web::status_word(mine, &app.status), players, lines);
                }
            }
            // A button pressed on web.voxelport.in does what the matching key does.
            Some(request) = web_requests.recv() => {
                let chosen = web::saved(&data).1.filter(|id| profiles::get(&data, id).is_some());
                let mine = chosen.is_some() && chosen == app.running;
                let outcome = match (request.action.as_str(), chosen) {
                    (_, None) => WebOutcome::err("No server is chosen for web control in the app."),
                    ("start", Some(id)) => {
                        if app.running.is_some() {
                            WebOutcome::err(if mine { "The server is already running." } else { "Another server is running in the app." })
                        } else if app.backing_up {
                            WebOutcome::err("A backup is being made. Try again in a moment.")
                        } else {
                            if app.asleep.as_ref().is_some_and(|a| *a != id) {
                                public.close();
                                (app.public, app.bedrock, app.asleep) = (None, None, None);
                            }
                            app.console.clear();
                            begin(&mut app, &id, &mut starting, &mut restarted_for, &data, &online.token, &notes_tx);
                            WebOutcome::ok("Starting")
                        }
                    }
                    ("stop", Some(_)) if mine => {
                        starting += 1;
                        restarting = false;
                        if server.is_running() {
                            let server = server.clone();
                            tokio::spawn(async move { server.stop().await });
                        } else {
                            stopped(&mut app);
                        }
                        WebOutcome::ok("Stopping")
                    }
                    ("restart", Some(_)) if mine && server.is_running() => {
                        restarting = true;
                        let server = server.clone();
                        tokio::spawn(async move { server.stop().await });
                        WebOutcome::ok("Restarting")
                    }
                    ("kick", Some(_)) if mine => match request.player.as_deref() {
                        Some(name) if server.online_names().iter().any(|n| n == name) => {
                            if server.player_action("kick", name).await { WebOutcome::ok("Kicked") } else { WebOutcome::err("Could not kick.") }
                        }
                        _ => WebOutcome::err("That player is not online."),
                    },
                    _ => WebOutcome::err("The server is not running."),
                };
                app.log(format!("[VoxelPort] Web control: {} - {}", request.action, outcome.message));
                let _ = request.reply.send(outcome);
            }
            _ = checks.tick() => {
                if let Some(id) = app.running.clone().filter(|_| app.status == "online" && !restarting) {
                    let java = crate::menu::can_back_up(&kind_of(&data, &id));
                    if java && !app.backing_up && clock.due(&id, auto::backup_settings(&data, &id), has_backups(&data, &id), now_ms()) {
                        start_backup(&mut app, &server, &saved, &data, &id, "auto", true, &notes_tx);
                    }
                    // Only the relay can wake a sleeping server, so auto-sleep applies while it is public on a relay that can.
                    if java && public.can_wake() {
                        let port = profiles::get(&data, &id).map(|p| setup::public_ports(&p).java);
                        let tx = notes_tx.clone();
                        tokio::spawn(async move {
                            let counted = match port {
                                Some(port) => voxelport_core::slp::players_online(port, Duration::from_secs(3)).await,
                                None => None,
                            };
                            let _ = tx.send(Note::Counted(id, counted));
                        });
                    } else {
                        // Time it could not have slept is not idle time.
                        schedule.tick(&[], false, now_ms() * auto::clock_speed());
                    }
                }
            }
            ev = public.event() => match public.handle(ev) {
                Some(Signal::Say(line)) => app.log(format!("[VoxelPort] {line}")),
                Some(Signal::Wake) => {
                    let Some(id) = app.asleep.clone() else { continue };
                    if app.running.is_some() {
                        continue;
                    }
                    if app.backing_up {
                        wake_after_backup = Some(id);
                        continue;
                    }
                    let now = now_ms();
                    if now - last_wake < auto::WAKE_RETRY_MS {
                        continue;
                    }
                    last_wake = now;
                    app.log("[VoxelPort] Someone is joining: waking the server up.".into());
                    begin(&mut app, &id, &mut starting, &mut restarted_for, &data, &online.token, &notes_tx);
                }
                Some(Signal::Problem(e)) => {
                    app.log(format!("[VoxelPort] {e}"));
                    app.message = e;
                }
                Some(Signal::Closed) => (app.public, app.bedrock, app.asleep) = (None, None, None),
                Some(Signal::Bedrock { host, port }) => {
                    let Some(id) = app.running.clone() else { continue };
                    let Some(profile) = profiles::get(&data, &id) else { continue };
                    let Some(local_port) = setup::public_ports(&profile).udp else { continue };
                    if let Err(e) = remember_bedrock_endpoint(&data, &id, &online.token, &Endpoint { public_host: host.clone(), public_port: port }) {
                        app.log(format!("[VoxelPort] Could not remember the Bedrock address: {e}"));
                    }
                    let assigned = FullEndpoint { local_port, public_host: host, public_port: port };
                    if endpoint_ready(advertised.as_ref(), Some(&assigned)) || !server.is_running() {
                        continue;
                    }
                    // Geyser only advertises what it was started with: restart once, never in a loop.
                    if restarted_for.as_ref() == Some(&assigned) {
                        app.log("[VoxelPort] Bedrock still needs a manual restart: stop, then start the server once.".into());
                        continue;
                    }
                    restarted_for = Some(assigned);
                    restarting = true;
                    app.log("[VoxelPort] Restarting the server once to turn on the Bedrock address.".into());
                    let server = server.clone();
                    tokio::spawn(async move { server.stop().await });
                }
                None => {}
            },
            Some(note) = notes.recv() => match note {
                Note::SignInUrl(url) => app.sign_in_url = Some(url),
                Note::SignedIn(result) => {
                    app.sign_in_url = None;
                    account_state(&online, &mut app);
                    app.message = match result {
                        Ok(()) => "Signed in.".into(),
                        Err(e) => format!("Sign-in did not finish ({e}). Press d to try again."),
                    };
                }
                Note::Checked => account_state(&online, &mut app),
                Note::Pasted(result) => {
                    app.message = match result {
                        Ok(()) => "Got it. Finishing the sign-in…".into(),
                        Err(e) => e,
                    };
                }
                Note::Preparing(line) => app.log(format!("[VoxelPort] {line}")),
                Note::Launch(attempt, ready) => {
                    if attempt == starting && app.running.is_some() {
                        let result = match ready {
                            Ok((ready, endpoint)) => {
                                advertised = endpoint;
                                restarting = false;
                                launch(&server, ready).await
                            }
                            Err(e) => Err(e),
                        };
                        if let Err(e) = result {
                            stopped(&mut app);
                            app.log(format!("[VoxelPort] {e}"));
                            app.message = e;
                        }
                    }
                }
                Note::Versions(kind, list) => match list {
                    Ok(list) => {
                        if let Some(w) = &mut app.wizard {
                            w.versions(kind, list);
                        }
                    }
                    Err(e) => {
                        app.wizard = None;
                        app.message = format!("Couldn't get the versions: {e}");
                    }
                },
                Note::Installing(progress) => {
                    if let Some(Wizard::Installing { progress: shown }) = &mut app.wizard {
                        *shown = progress;
                    }
                }
                Note::Job(id, effect, result) => {
                    let said = result.unwrap_or_else(|e| e);
                    let ctx = context(&data, &id, &app, &server, web_state(&data, &id, &online, &web));
                    match &mut app.menu {
                        Some(menu) if menu_for == id => menu.finished(&effect, said, &ctx),
                        _ => app.message = said,
                    }
                }
                Note::InviteLink(id, effect, result) => match result {
                    Ok(url) => {
                        app.menu = None;
                        app.link = Some(url);
                    }
                    Err(e) => {
                        let ctx = context(&data, &id, &app, &server, web_state(&data, &id, &online, &web));
                        if let Some(menu) = app.menu.as_mut().filter(|_| menu_for == id) {
                            menu.finished(&effect, e, &ctx);
                        }
                    }
                },
                Note::WebChecked(id, said) => {
                    let ctx = context(&data, &id, &app, &server, web_state(&data, &id, &online, &web));
                    match app.menu.as_mut().filter(|_| menu_for == id) {
                        Some(menu) => menu.finished(&Effect::WebSet(true), said, &ctx),
                        None => app.message = said,
                    }
                }
                Note::Backed(id, reason, result) => {
                    app.backing_up = false;
                    app.servers = crate::servers(&data);
                    match &result {
                        Ok(said) => {
                            clock.done(&id, now_ms(), app.players);
                            app.log(format!("[VoxelPort] {said}"));
                        }
                        Err(e) => {
                            app.log(format!("[VoxelPort] Backup failed: {e}"));
                            if reason != "manual" {
                                app.message = format!("The automatic backup failed: {e}");
                            }
                        }
                    }
                    if reason == "manual" {
                        let said = result.unwrap_or_else(|e| e);
                        let ctx = context(&data, &id, &app, &server, web_state(&data, &id, &online, &web));
                        match app.menu.as_mut().filter(|_| menu_for == id) {
                            Some(menu) => menu.finished(&Effect::Backup, said, &ctx),
                            None => app.message = said,
                        }
                    }
                    if let Some(wake) = wake_after_backup.take() {
                        if app.running.is_none() && app.asleep.as_deref() == Some(wake.as_str()) {
                            app.log("[VoxelPort] Someone is joining: waking the server up.".into());
                            last_wake = now_ms();
                            begin(&mut app, &wake, &mut starting, &mut restarted_for, &data, &online.token, &notes_tx);
                        }
                    }
                }
                Note::UpdateAvailable(version) => {
                    if !app.updating {
                        app.update = Some(version);
                    }
                }
                Note::Updated(result) => {
                    app.updating = false;
                    match result {
                        Ok(_) => {
                            let version = app.update.take().unwrap_or_default();
                            app.message = format!("Updated to {version}. It is used the next time VoxelPort starts: stop the server, press q, then run vp.");
                            app.log(format!("[VoxelPort] Updated to {version}. Restart VoxelPort to use it."));
                        }
                        Err(e) => app.message = format!("The update did not install: {e}"),
                    }
                }
                Note::Counted(id, counted) => {
                    if app.running.as_deref() == Some(id.as_str()) && app.status == "online" && !restarting && !app.backing_up && public.can_wake() {
                        *sleep_cfg.lock().unwrap() = auto::sleep_settings(&data, &id);
                        let there = who_is_there(&server.online_names(), counted);
                        let ready = there.is_some();
                        schedule.tick(&there.unwrap_or_default(), ready, now_ms() * auto::clock_speed());
                        if sleep_due.swap(false, Ordering::SeqCst) {
                            let idle = sleep_cfg.lock().unwrap().idle_min;
                            app.log(format!("[VoxelPort] Nobody has played for {}, so the server is going to sleep. It starts again when someone tries to join.", crate::menu::minutes(idle)));
                            public.sleep();
                            app.asleep = Some(id);
                            starting += 1;
                            restarting = false;
                            let server = server.clone();
                            tokio::spawn(async move { server.stop().await });
                        }
                    }
                }
                Note::InviteList(id, effect, result) => {
                    let ctx = context(&data, &id, &app, &server, web_state(&data, &id, &online, &web));
                    if let Some(menu) = app.menu.as_mut().filter(|_| menu_for == id) {
                        match result {
                            Ok(links) => menu.invites(links, &ctx),
                            Err(e) => menu.finished(&effect, e, &ctx),
                        }
                    }
                }
                Note::Found(id, effect, result) => {
                    let ctx = context(&data, &id, &app, &server, web_state(&data, &id, &online, &web));
                    if let Some(menu) = app.menu.as_mut().filter(|_| menu_for == id) {
                        match result {
                            Ok(hits) => menu.results(hits, &ctx),
                            Err(e) => menu.finished(&effect, e, &ctx),
                        }
                    }
                }
                Note::Installed(result) => {
                    app.wizard = None;
                    match result {
                        Ok(name) => {
                            app.servers = crate::servers(&data);
                            app.selected = app.servers.len().saturating_sub(1);
                            app.message = format!("{name} is ready. Press s to start it.");
                        }
                        Err(e) => app.message = format!("Install failed: {e}"),
                    }
                }
                Note::Route(attempt, route) => {
                    if attempt == public.attempt && app.public.is_some() {
                        if let Some(profile) = app.running.as_deref().and_then(|id| profiles::get(&data, id)) {
                            public.open(route, online.token.clone(), setup::public_ports(&profile));
                        }
                    }
                }
            },
            Some(ev) = events.recv() => match ev {
                Event::Log(line) => {
                    if auto::is_saved(&line) {
                        saved.notify_waiters();
                    }
                    app.log(line);
                }
                Event::Players(n) => {
                    app.players = n;
                    clock.players(n);
                    app.online_names = server.online_names();
                }
                Event::Names(names) => app.online_names = names,
                Event::Status(s) => {
                    app.status = s.as_str().to_string();
                    if app.status == "online" {
                        app.online_since = Some(Instant::now());
                        if let Some(id) = app.running.clone() {
                            clock.online(&id, newest_backup(&data, &id));
                        }
                        // Up again, whether started by hand or woken: the relay bridges players to it as usual.
                        schedule.reset();
                        public.wake();
                        app.asleep = None;
                        last_wake = i64::MIN / 2;
                    }
                    if !server.is_running() && !restarting {
                        if app.running.is_some() {
                            just_stopped = app.running.clone();
                        }
                        stopped(&mut app);
                    }
                }
                Event::Exit(code) => {
                    match app.running.clone() {
                        Some(id) if restarting => {
                            app.status = "restarting".into();
                            starting += 1;
                            prepare(starting, &data, &id, &online.token, &notes_tx);
                        }
                        ran => {
                            stopped(&mut app);
                            // A clean stop gets one last backup, so the finished state is always kept.
                            if let Some(id) = ran.or_else(|| just_stopped.take()) {
                                let wanted = code == Some(0)
                                    && crate::menu::can_back_up(&kind_of(&data, &id))
                                    && clock.wants_stop_backup(&id, auto::backup_settings(&data, &id), has_backups(&data, &id), now_ms());
                                if wanted {
                                    start_backup(&mut app, &server, &saved, &data, &id, "stop", false, &notes_tx);
                                }
                            }
                        }
                    }
                    just_stopped = None;
                }
            },
            Some(term) = keys.recv() => {
                // A new size, or a window just opened on a background app: draw everything again.
                if matches!(term, Term::Resize(..)) {
                    let _ = terminal.clear();
                }
                let Term::Key(k) = term else { continue };
                if k.kind != KeyEventKind::Press {
                    continue;
                }
                // An open options menu takes every key (Ctrl+C closes it).
                if app.menu.is_some() && !k.modifiers.contains(KeyModifiers::CONTROL) {
                    let Some(key) = key_of(k.code) else { continue };
                    let ctx = context(&data, &menu_for, &app, &server, web_state(&data, &menu_for, &online, &web));
                    let outcome = app.menu.as_mut().map(|m| m.key(key, &ctx)).unwrap_or(Outcome::Stay);
                    match outcome {
                        Outcome::Stay | Outcome::Saved => app.servers = crate::servers(&data),
                        Outcome::Close => app.menu = None,
                        Outcome::Do(effect) => match effect {
                            Effect::Memory => {
                                app.menu = None;
                                match app.servers.iter().find(|s| s.id == menu_for) {
                                    Some(s) if app.running.as_deref() != Some(&s.id) => app.wizard = Some(Wizard::change_ram(s.id.clone(), s.ram_mb)),
                                    _ => app.message = "Stop the server before changing its memory.".into(),
                                }
                            }
                            Effect::Deleted(said) => {
                                app.menu = None;
                                app.servers = crate::servers(&data);
                                app.selected = app.selected.min(app.servers.len().saturating_sub(1));
                                app.console.clear();
                                app.message = said;
                            }
                            Effect::Command(line) => {
                                if !server.send_command(&line).await {
                                    app.message = "The server did not take that command.".into();
                                }
                            }
                            Effect::Backup => {
                                let said = if ctx.running && app.status != "online" {
                                    Some("Wait until the server is online, then back up.")
                                } else if !start_backup(&mut app, &server, &saved, &data, &menu_for, "manual", ctx.running, &notes_tx) {
                                    Some("A backup is being made already.")
                                } else {
                                    None
                                };
                                if let (Some(said), Some(menu)) = (said, &mut app.menu) {
                                    menu.finished(&Effect::Backup, said.into(), &ctx);
                                }
                            }
                            Effect::WebSet(on) => {
                                let said = match web::save(&data, on, Some(&menu_for)) {
                                    Ok(()) if on => "Checking with the accounts service…".to_string(),
                                    Ok(()) => "Off.".to_string(),
                                    Err(e) => format!("Couldn't save: {e}"),
                                };
                                web.sync(web::saved(&data).0, online.web_allowed());
                                let ctx = context(&data, &menu_for, &app, &server, web_state(&data, &menu_for, &online, &web));
                                if let Some(menu) = &mut app.menu {
                                    menu.finished(&Effect::WebSet(on), said, &ctx);
                                }
                                if on {
                                    // Say now, not later, if the website could not control this computer.
                                    let (invites, tx, id) = (web.invites(), notes_tx.clone(), menu_for.clone());
                                    tokio::spawn(async move {
                                        let said = web::after_turning_on(&invites.list().await);
                                        let _ = tx.send(Note::WebChecked(id, said));
                                    });
                                }
                            }
                            effect @ (Effect::WebInvite | Effect::WebInvites | Effect::WebRemove(_)) => {
                                let (invites, tx, id) = (web.invites(), notes_tx.clone(), menu_for.clone());
                                tokio::spawn(async move {
                                    let note = match effect {
                                        Effect::WebInvite => Note::InviteLink(id, Effect::WebInvite, invites.create().await),
                                        Effect::WebRemove(link) => match invites.remove(link).await {
                                            Ok(()) => Note::InviteList(id, Effect::WebInvites, invites.list().await),
                                            Err(e) => Note::InviteList(id, Effect::WebInvites, Err(e)),
                                        },
                                        _ => Note::InviteList(id, Effect::WebInvites, invites.list().await),
                                    };
                                    let _ = tx.send(note);
                                });
                            }
                            Effect::ClaimAddress(name) => {
                                if let Err(e) = public.claim(&name) {
                                    if let Some(menu) = &mut app.menu {
                                        menu.note = e;
                                    }
                                }
                            }
                            Effect::ReleaseAddress => {
                                let said = public.release().map_or_else(|e| e, |()| "Asked the relay to remove it.".into());
                                if let Some(menu) = &mut app.menu {
                                    menu.note = said;
                                }
                            }
                            Effect::PlayerAction { action, name } => {
                                let sent = server.player_action(action, &name).await;
                                if let Some(menu) = &mut app.menu {
                                    menu.note = if sent { format!("Sent: {action} {name}") } else { "The server did not take that.".into() };
                                }
                            }
                            Effect::Edit(path) => {
                                let result = edit(&path, &paused);
                                let _ = terminal.clear();
                                if let Some(menu) = &mut app.menu {
                                    menu.note = match result {
                                        Ok(()) if ctx.running => "Restart the server to apply changes.".into(),
                                        Ok(()) => String::new(),
                                        Err(e) => e,
                                    };
                                }
                            }
                            Effect::Restore(_) if app.backing_up => {
                                if let Some(menu) = &mut app.menu {
                                    menu.finished(&Effect::Backup, "A backup is being made. Restore when it is done.".into(), &ctx);
                                }
                            }
                            slow => {
                                let (tx, data, id) = (notes_tx.clone(), data.clone(), menu_for.clone());
                                let running = ctx.running;
                                tokio::task::spawn_blocking(move || {
                                    let note = match &slow {
                                        Effect::Search(query) => Note::Found(id.clone(), slow.clone(), jobs::search(&data, &id, query)),
                                        Effect::Restore(name) => Note::Job(id.clone(), slow.clone(), jobs::restore(&data, &id, name)),
                                        Effect::InstallAddon(hit) => Note::Job(id.clone(), slow.clone(), jobs::install_addon(&data, &id, hit, running)),
                                        Effect::Bedrock(on) => Note::Job(id.clone(), slow.clone(), setup::set_bedrock(&data, &id, *on)),
                                        _ => return,
                                    };
                                    let _ = tx.send(note);
                                });
                            }
                        },
                    }
                    continue;
                }
                let action = if k.modifiers.contains(KeyModifiers::CONTROL) {
                    if k.code != KeyCode::Char('c') {
                        continue;
                    }
                    app.interrupt()
                } else {
                    key_of(k.code).and_then(|key| app.key(key))
                };
                match action {
                    Some(Action::Quit) => break Ok(()),
                    Some(Action::Start(id)) => {
                        if app.backing_up {
                            app.message = "A backup is being made. Start again in a moment.".into();
                            continue;
                        }
                        match app.asleep.clone() {
                            // Waking it by hand keeps its address.
                            Some(asleep) if asleep == id => app.log("[VoxelPort] Waking the server up.".into()),
                            Some(_) => {
                                public.close();
                                (app.public, app.bedrock, app.asleep) = (None, None, None);
                                app.console.clear();
                            }
                            None => app.console.clear(),
                        }
                        begin(&mut app, &id, &mut starting, &mut restarted_for, &data, &online.token, &notes_tx);
                    }
                    Some(Action::Stop) => {
                        starting += 1;
                        restarting = false;
                        if server.is_running() {
                            let server = server.clone();
                            tokio::spawn(async move { server.stop().await });
                        } else {
                            stopped(&mut app); // still preparing: nothing to stop
                        }
                    }
                    Some(Action::LoadVersions(kind)) => {
                        let tx = notes_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let _ = tx.send(Note::Versions(kind, setup::versions(kind)));
                        });
                    }
                    Some(Action::Options(id)) => {
                        app.menu = Some(Menu::open(&context(&data, &id, &app, &server, web_state(&data, &id, &online, &web))));
                        menu_for = id;
                    }
                    Some(Action::Delete(id)) => {
                        app.menu = Some(Menu::open_delete(&context(&data, &id, &app, &server, web_state(&data, &id, &online, &web))));
                        menu_for = id;
                    }
                    Some(Action::SetRam { id, ram_mb }) => match setup::set_ram(&data, &id, ram_mb) {
                        Ok(()) => {
                            app.servers = crate::servers(&data);
                            app.message = "Memory saved. It applies the next time the server starts.".into();
                        }
                        Err(e) => app.message = format!("Couldn't save: {e}"),
                    },
                    Some(Action::Install { kind, version, name, ram_mb }) => {
                        let (tx, data) = (notes_tx.clone(), data.clone());
                        tokio::task::spawn_blocking(move || {
                            let say = tx.clone();
                            let result = setup::install(&data, kind, &version, &name, ram_mb, &move |line| {
                                let _ = say.send(Note::Installing(line));
                            });
                            let _ = tx.send(Note::Installed(result));
                        });
                    }
                    Some(Action::Command(line)) => {
                        if !server.send_command(&line).await {
                            app.message = "The server did not take that command.".into();
                        }
                    }
                    Some(Action::GoPublic) => {
                        // A tunnel still saying goodbye would fight the new one for this install's address.
                        if public.tunnel.as_ref().is_some_and(Tunnel::is_live) {
                            app.message = "Still disconnecting. Press p again in a moment.".into();
                            continue;
                        }
                        app.public = Some("connecting".into());
                        public.attempt += 1;
                        let (attempt, tx) = (public.attempt, notes_tx.clone());
                        let region = load_address(&data).region;
                        tokio::spawn(async move {
                            let _ = tx.send(Note::Route(attempt, online::route(region).await));
                        });
                    }
                    Some(Action::GoPrivate) => {
                        public.close();
                        (app.public, app.bedrock, app.asleep) = (None, None, None);
                    }
                    Some(Action::SignIn) => {
                        let (account, tx) = (online.account.clone(), notes_tx.clone());
                        tokio::spawn(async move {
                            let r = account.sign_in().await;
                            let result = if r["ok"] == true { Ok(()) } else { Err(r["error"].as_str().unwrap_or("unknown").to_string()) };
                            account.refresh_config().await;
                            account.refresh_status().await;
                            let _ = tx.send(Note::SignedIn(result));
                        });
                    }
                    Some(Action::CancelSignIn) => online.account.cancel_sign_in(),
                    Some(Action::Update) => {
                        let tx = notes_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let _ = tx.send(Note::Updated(crate::update::install()));
                        });
                    }
                    Some(Action::PasteSignIn { port, path }) => {
                        let tx = notes_tx.clone();
                        tokio::task::spawn_blocking(move || {
                            let _ = tx.send(Note::Pasted(online::deliver(port, &path)));
                        });
                    }
                    None => {}
                }
            }
        }
    };
    ratatui::restore();
    // Say goodbye to the relay, so the address is not held by a connection that no longer exists.
    if let Some(tunnel) = public.tunnel.take() {
        tunnel.stop();
        let deadline = tokio::time::Instant::now() + GOODBYE;
        while tunnel.is_live() && tokio::time::Instant::now() < deadline {
            tokio::time::sleep(Duration::from_millis(50)).await;
        }
    }
    result
}
