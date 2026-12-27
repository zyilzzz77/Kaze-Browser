//! Links other applications hand to Zephium: a clicked link once Zephium is
//! the default browser, or addresses on the command line of a launch. Core
//! admits every address before the shell sees it.

use super::*;
use std::sync::atomic::AtomicBool;
use std::sync::Mutex;
use zephium_core::navigation::{external_target, MAX_EXTERNAL_TARGETS};

/// Hand-offs that arrive before the shell exists. macOS delivers a link that
/// launched the app through the run loop, which can precede setup.
static WAITING: Mutex<Vec<String>> = Mutex::new(Vec::new());

/// A running instance received links and wants the window that shows them
/// in front. The shell says which window that is once it has opened them.
static FORWARD: Forward = Forward(AtomicBool::new(false));

/// Whether the main window is still to come forward for the latest batch.
struct Forward(AtomicBool);

impl Forward {
    /// Each batch says afresh whether it wants the main window forward, so a
    /// batch that opened only mini windows leaves nothing for the next.
    fn request(&self, forward: bool) {
        self.0.store(forward, Ordering::Release);
    }

    /// The shell opened tabs: whether the window comes forward, once.
    fn take(&self) -> bool {
        self.0.swap(false, Ordering::AcqRel)
    }
}

/// Puts the arguments of a second launch back together. They come joined by
/// `|`, which an address may hold as well: one in a sign-in's scopes cut the
/// address off there. Windows hands over one address at a time, so what follows
/// one and is neither an address nor a flag belongs to it.
fn rejoined(arguments: impl IntoIterator<Item = String>) -> Vec<String> {
    let is_address = |text: &str| {
        ["http://", "https://"].iter().any(|scheme| {
            text.get(..scheme.len())
                .is_some_and(|start| start.eq_ignore_ascii_case(scheme))
        })
    };
    let mut whole: Vec<String> = Vec::new();
    for argument in arguments {
        match whole.last_mut() {
            Some(address)
                if is_address(address) && !is_address(&argument) && !argument.starts_with("--") =>
            {
                address.push('|');
                address.push_str(&argument);
            }
            _ => whole.push(argument),
        }
    }
    whole
}

/// The addresses among `arguments` that Zephium opens for another application.
fn admitted(arguments: impl IntoIterator<Item = String>) -> Vec<String> {
    arguments
        .into_iter()
        .filter_map(|argument| external_target(&argument))
        .map(|url| url.to_string())
        .take(MAX_EXTERNAL_TARGETS)
        .collect()
}

/// A second launch reached this running instance with `arguments`. Without a
/// link it only asks for the browser, so the main window comes forward now.
/// With one, the window that shows the link comes forward once it opened:
/// the main window for a tab, a mini window on its own. A launch in the
/// background came for an agent, which has what it needs: a running browser.
pub(crate) fn second_launch(app: &tauri::AppHandle, arguments: impl IntoIterator<Item = String>) {
    let arguments = rejoined(arguments);
    if background_launch::is_alone(&arguments) {
        return;
    }
    let urls = admitted(arguments);
    if urls.is_empty() {
        bring_forward(app);
    } else {
        open(app, urls, true);
    }
}

/// Admits `arguments` and opens them. `forward` brings the window to the
/// front, which a running instance wants and a launch leaves to its own
/// startup reveal.
pub(crate) fn hand_off(
    app: &tauri::AppHandle,
    arguments: impl IntoIterator<Item = String>,
    forward: bool,
) {
    open(app, admitted(arguments), forward);
}

fn open(app: &tauri::AppHandle, urls: Vec<String>, forward: bool) {
    if urls.is_empty() || shutdown_started(app) {
        return;
    }
    let Some(shell) = app.try_state::<Handle>() else {
        let mut waiting = WAITING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        let room = MAX_EXTERNAL_TARGETS.saturating_sub(waiting.len());
        waiting.extend(urls.into_iter().take(room));
        return;
    };
    FORWARD.request(forward);
    // How many, never which: enough to tell a link that did not arrive from
    // one that did not open.
    let count = urls.len();
    let taken = shell.dispatch(Command::OpenExternal(urls));
    crate::write_diagnostic(format_args!(
        "external: links={count} running={forward} taken={taken}"
    ));
    if !taken {
        FORWARD.request(false);
    }
}

/// Links opened as tabs: the main window comes forward to show them. A
/// link that opened a mini window leaves the request in place, since that
/// window comes forward on its own and a later link of the same batch may
/// still open as a tab; the shell reports tabs once per batch.
pub(crate) fn forward_pending(app: &tauri::AppHandle) {
    if FORWARD.take() {
        let handle = app.clone();
        let _ = app.run_on_main_thread(move || bring_forward(&handle));
    }
}

/// Runs once the shell is managed: what arrived early, then this launch's own
/// command line (Windows and Linux pass a clicked link as an argument).
pub(crate) fn adopt(app: &tauri::AppHandle) {
    let waiting = std::mem::take(
        &mut *WAITING
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner),
    );
    hand_off(
        app,
        waiting.into_iter().chain(
            std::env::args_os()
                .skip(1)
                .filter_map(|argument| argument.into_string().ok()),
        ),
        false,
    );
}

pub(crate) fn bring_forward(app: &tauri::AppHandle) {
    if let Some(window) = app.get_webview_window(MAIN_LABEL) {
        #[cfg(target_os = "windows")]
        background_launch::bring_up(&window);
        let _ = window.unminimize();
        let _ = window.set_focus();
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn arguments(values: &[&str]) -> Vec<String> {
        values.iter().map(|value| (*value).to_owned()).collect()
    }

    #[test]
    fn a_launch_without_a_link_has_nothing_to_wait_for() {
        for values in [
            &[][..],
            &["--flag"],
            &["C:\\page.html"],
            &["javascript:alert(1)"],
            &["file:///C:/page.html"],
        ] {
            assert!(admitted(arguments(values)).is_empty(), "{values:?}");
        }
    }

    #[test]
    fn a_background_launch_leaves_the_running_window_alone() {
        let second = include_str!("external_links.rs")
            .split("fn second_launch(")
            .nth(1)
            .and_then(|body| body.split("\n}").next())
            .unwrap();
        let checked = second.find("background_launch::is_alone(").unwrap();
        assert!(checked < second.find("bring_forward(app)").unwrap());
        assert!(!background_launch::is_alone(arguments(&[
            "--background",
            "https://example.com/"
        ])));
    }

    #[test]
    fn sign_in_addresses_arrive_as_they_were_sent() {
        let long = format!(
            "https://accounts.google.com/o/oauth2/v2/auth?client_id=1-a.apps.googleusercontent.com\
             &scope=openid%20email%20https%3A%2F%2Fwww.googleapis.com%2Fauth%2Fcloud-platform\
             &redirect_uri=http%3A%2F%2Flocalhost%3A8080%2Fcallback&code_challenge={}#state=1",
            "A".repeat(6000)
        );
        for address in [
            long.as_str(),
            "https://github.com/login/device",
            "https://github.com/login/oauth/authorize?client_id=1&scope=repo%20gist&state=x%2By%3D1",
            "https://login.microsoftonline.com/common/oauth2/v2.0/authorize?client_id=1&redirect_uri=http%3A%2F%2Flocalhost%3A8080%2Fcallback#state=1",
            "http://127.0.0.1:54321/auth",
            "http://localhost:1455/success?id_token=a.b.c",
            "https://login.example/authorize?scope=a|b|c&state=1",
            "https://login.example/authorize?scope=a||c|",
        ] {
            // As the single-instance plugin sends them: joined, then split.
            let sent = ["zephium-desktop.exe", address].join("|");
            let arrived = sent.split('|').skip(1).map(str::to_owned);
            assert_eq!(admitted(rejoined(arrived)), [address], "a second launch");
            assert_eq!(admitted(arguments(&[address])), [address], "a first");
        }
        // Other arguments stay what they are.
        for (sent, whole) in [
            (
                &["--flag", "https://a.example/"][..],
                &["https://a.example/"][..],
            ),
            (&["https://a.example/", "--flag"], &["https://a.example/"]),
            (
                &["https://a.example/", "HTTPS://b.example/"],
                &["https://a.example/", "https://b.example/"],
            ),
            (&["C:\\page.html", "nothing"], &[]),
        ] {
            assert_eq!(admitted(rejoined(arguments(sent))), whole, "{sent:?}");
        }
        assert!(background_launch::is_alone(rejoined(arguments(&[
            "--background"
        ]))));
    }

    #[test]
    fn a_link_is_kept_whole_and_the_batch_is_bounded() {
        assert_eq!(
            admitted(arguments(&[
                "--flag",
                "https://sign-in.example/authorize?state=a%20b&code=1#done",
            ])),
            ["https://sign-in.example/authorize?state=a%20b&code=1#done"]
        );
        let many = vec!["https://example.com/".to_owned(); MAX_EXTERNAL_TARGETS + 1];
        assert_eq!(admitted(many).len(), MAX_EXTERNAL_TARGETS);
    }

    #[test]
    fn the_main_window_comes_forward_once_for_a_batch_that_opened_tabs() {
        let forward = Forward(AtomicBool::new(false));
        assert!(!forward.take());
        forward.request(true);
        assert!(forward.take());
        assert!(!forward.take());
    }

    #[test]
    fn a_batch_of_mini_windows_leaves_nothing_for_the_next_launch() {
        let forward = Forward(AtomicBool::new(false));
        // Mini windows opened: the shell reported no tabs, so nothing took it.
        forward.request(true);
        // This process's own launch leaves the window to the startup reveal.
        forward.request(false);
        assert!(!forward.take());
    }
}
