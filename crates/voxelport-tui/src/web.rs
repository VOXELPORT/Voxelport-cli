//! The web dashboard (web.voxelport.in): once the host is signed in with Discord, the running server shows on their
//! dashboard by itself and its buttons (start, stop, restart, kick) are carried out here. Only the owner: there are no
//! friend links in the terminal app. The accounts service knows the terminal app by its User-Agent
//! ("VoxelPort-Terminal/<version>", set in main.rs) and gives this to every owner for free; other apps are refused.
//! The long poll, the four allowed actions and the console cleaning are `voxelport_core::webcontrol`; this file connects
//! them to the app. The server lives in the main loop, so an action is
//! handed to it as a [`Request`] and answered from there.

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::time::Duration;

use serde_json::Value;
use tokio::sync::{mpsc, oneshot};
use voxelport_core::account::{ApiReply, AppAccount};
use voxelport_core::identity::short_id;
use voxelport_core::webcontrol::{Actions, BoxFut, Link, Outcome, RemoteControl, Report};


/// The word the web page understands for what the app is doing with the chosen server.
pub fn status_word(this_one_is_active: bool, app_status: &str) -> &'static str {
    if !this_one_is_active {
        return "stopped";
    }
    match app_status {
        "online" => "online",
        "stopping" => "stopping",
        "crashed" => "crashed",
        "stopped" => "stopped",
        _ => "starting", // preparing, starting, restarting
    }
}

/// A button pressed on the web, waiting for the main loop to carry it out.
pub struct Request {
    pub action: String,
    pub player: Option<String>,
    pub reply: oneshot::Sender<Outcome>,
}

#[derive(Default)]
struct Shared {
    status: &'static str,
    players: Vec<String>,
    lines: Vec<String>,
}

struct Bridge {
    account: AppAccount,
    vp_id: String,
    allowed: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    requests: mpsc::UnboundedSender<Request>,
}

impl Link for Bridge {
    fn request(&self, method: &'static str, path: String, body: Option<Value>, timeout: Duration) -> BoxFut<'_, ApiReply> {
        Box::pin(async move { self.account.request(method, &path, body, timeout).await })
    }
}

impl Actions for Bridge {
    fn run<'a>(&'a self, action: &'a str, arg: Option<&'a str>) -> BoxFut<'a, Outcome> {
        Box::pin(async move {
            let (reply, answer) = oneshot::channel();
            let sent = self.requests.send(Request { action: action.into(), player: arg.map(str::to_string), reply });
            match (sent, answer.await) {
                (Ok(()), Ok(outcome)) => outcome,
                _ => Outcome::err("The app is closing."),
            }
        })
    }

    fn report(&self) -> Report {
        let s = self.shared.lock().unwrap();
        let status = if s.status.is_empty() { "stopped" } else { s.status };
        Report { status: status.into(), players: s.players.clone(), lines: s.lines.clone() }
    }

    fn is_allowed(&self) -> bool {
        self.allowed.load(Ordering::SeqCst)
    }

    fn vp_id(&self) -> String {
        self.vp_id.clone()
    }

    fn on_event(&self, _: &str, _: Option<&str>, _: bool) {}
}

pub struct Web {
    account: AppAccount,
    vp_id: String,
    allowed: Arc<AtomicBool>,
    shared: Arc<Mutex<Shared>>,
    requests: mpsc::UnboundedSender<Request>,
    running: Option<Arc<RemoteControl>>,
}

impl Web {
    pub fn new(account: AppAccount, device_token: &str) -> (Self, mpsc::UnboundedReceiver<Request>) {
        let (requests, incoming) = mpsc::unbounded_channel();
        let web = Self { account, vp_id: short_id(device_token), allowed: Arc::default(), shared: Arc::default(), requests, running: None };
        (web, incoming)
    }

    /// Starts or stops listening to match the saved choice and the account.
    pub fn sync(&mut self, on: bool, allowed: bool) {
        self.allowed.store(allowed, Ordering::SeqCst);
        let finished = self.running.as_ref().is_some_and(|r| !r.snapshot().running);
        if !on || !allowed || finished {
            if let Some(r) = self.running.take() {
                r.stop();
            }
        }
        if on && allowed && self.running.is_none() {
            let bridge = Arc::new(Bridge {
                account: self.account.clone(),
                vp_id: self.vp_id.clone(),
                allowed: self.allowed.clone(),
                shared: self.shared.clone(),
                requests: self.requests.clone(),
            });
            let control = RemoteControl::new(bridge.clone(), bridge);
            self.running = Some(control.clone());
            tokio::spawn(control.run());
        }
    }

    pub fn is_listening(&self) -> bool {
        self.running.is_some()
    }

    /// What the page may be shown; the core removes addresses and secrets before any of it leaves.
    pub fn publish(&self, status: &'static str, players: Vec<String>, lines: Vec<String>) {
        let skip = lines.len().saturating_sub(100);
        *self.shared.lock().unwrap() = Shared { status, players, lines: lines[skip..].to_vec() };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_page_hears_only_words_it_knows() {
        for (app, word) in [("preparing", "starting"), ("starting", "starting"), ("restarting", "starting"), ("online", "online"), ("stopping", "stopping"), ("crashed", "crashed")] {
            assert_eq!(status_word(true, app), word, "{app}");
        }
        assert_eq!(status_word(false, "online"), "stopped", "another server running is not this one");
    }
}
