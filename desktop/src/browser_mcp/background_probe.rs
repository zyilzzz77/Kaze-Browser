//! A real start in the background: an isolated Zephium, the real Explorer and
//! real windows. Never with the installed app's identity, whose profile is
//! somebody's own.

use std::collections::HashSet;
use std::io::{BufRead as _, BufReader, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdout, Command, Stdio};
use std::time::{Duration, Instant};

use serde_json::{json, Value};
use windows::core::{BOOL, PWSTR};
use windows::Win32::Foundation::{CloseHandle, HWND, LPARAM, RECT, WPARAM};
use windows::Win32::System::Diagnostics::ToolHelp::{
    CreateToolhelp32Snapshot, Process32FirstW, Process32NextW, PROCESSENTRY32W, TH32CS_SNAPPROCESS,
};
use windows::Win32::System::Threading::{
    OpenProcess, QueryFullProcessImageNameW, PROCESS_NAME_WIN32, PROCESS_QUERY_LIMITED_INFORMATION,
};
use windows::Win32::UI::WindowsAndMessaging::{
    EnumWindows, GetForegroundWindow, GetWindowLongW, GetWindowPlacement, GetWindowRect,
    GetWindowTextLengthW, GetWindowThreadProcessId, IsIconic, IsWindowVisible, IsZoomed,
    PostMessageW, SetWindowPos, GWL_EXSTYLE, SC_MAXIMIZE, SC_RESTORE, SWP_NOACTIVATE, SWP_NOZORDER,
    WINDOWPLACEMENT, WM_CLOSE, WM_SYSCOMMAND, WS_EX_TOOLWINDOW,
};

use super::connection::ConnectionFile;
use super::wake::ask_explorer;
use crate::background_launch;

const LIMIT: Duration = Duration::from_secs(60);

fn until<T>(what: &str, mut look: impl FnMut() -> Option<T>) -> T {
    let end = Instant::now() + LIMIT;
    loop {
        if let Some(found) = look() {
            return found;
        }
        assert!(Instant::now() < end, "never {what}");
        std::thread::sleep(Duration::from_millis(100));
    }
}

fn image_of(pid: u32) -> Option<PathBuf> {
    let mut text = [0u16; 1024];
    let mut length = text.len() as u32;
    // SAFETY: the handle is closed once, and the buffer outlives the call that
    // fills it up to the length it was given.
    unsafe {
        let process = OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, false, pid).ok()?;
        let named = QueryFullProcessImageNameW(
            process,
            PROCESS_NAME_WIN32,
            PWSTR(text.as_mut_ptr()),
            &mut length,
        );
        let _ = CloseHandle(process);
        named.ok()?;
    }
    Some(String::from_utf16_lossy(&text[..length as usize]).into())
}

fn runs(pid: u32, program: &Path) -> bool {
    image_of(pid).is_some_and(|image| {
        image
            .to_string_lossy()
            .eq_ignore_ascii_case(&program.to_string_lossy())
    })
}

/// Every process of `program`.
fn processes(program: &Path) -> HashSet<u32> {
    let mut found = HashSet::new();
    let mut entry = PROCESSENTRY32W {
        dwSize: std::mem::size_of::<PROCESSENTRY32W>() as u32,
        ..Default::default()
    };
    // SAFETY: the entry says its own size and outlives the calls; the snapshot
    // is closed once.
    unsafe {
        let all = CreateToolhelp32Snapshot(TH32CS_SNAPPROCESS, 0).unwrap();
        let mut next = Process32FirstW(all, &mut entry);
        while next.is_ok() {
            found.insert(entry.th32ProcessID);
            next = Process32NextW(all, &mut entry);
        }
        let _ = CloseHandle(all);
    }
    found.retain(|pid| runs(*pid, program));
    found
}

fn owner(window: HWND) -> u32 {
    let mut pid = 0;
    // SAFETY: the output lives through the call; a stale window gives 0.
    unsafe { GetWindowThreadProcessId(window, Some(&mut pid)) };
    pid
}

/// The windows a person can get at, minimized ones included.
fn windows_of(pids: &HashSet<u32>) -> Vec<HWND> {
    unsafe extern "system" fn add(window: HWND, list: LPARAM) -> BOOL {
        // SAFETY: the list below outlives the enumeration, which is the only
        // one to use it meanwhile.
        unsafe { (*(list.0 as *mut Vec<HWND>)).push(window) };
        true.into()
    }
    let mut all: Vec<HWND> = Vec::new();
    // SAFETY: the callback gets the address of `all`, which outlives the call.
    // The questions about each window take no pointers.
    unsafe {
        let _ = EnumWindows(Some(add), LPARAM(&raw mut all as isize));
        all.retain(|window| {
            pids.contains(&owner(*window))
                && IsWindowVisible(*window).as_bool()
                && GetWindowTextLengthW(*window) > 0
                && GetWindowLongW(*window, GWL_EXSTYLE) as u32 & WS_EX_TOOLWINDOW.0 == 0
        });
    }
    all
}

fn is_minimized(window: HWND) -> bool {
    // SAFETY: the call takes no pointer, and a stale window gives false.
    unsafe { IsIconic(window) }.as_bool()
}

fn is_maximized(window: HWND) -> bool {
    // SAFETY: as above.
    unsafe { IsZoomed(window) }.as_bool()
}

/// The width and height the window has, and those it goes back to.
fn sizes(window: HWND) -> ((i32, i32), (i32, i32)) {
    let mut now = RECT::default();
    let mut placement = WINDOWPLACEMENT {
        length: std::mem::size_of::<WINDOWPLACEMENT>() as u32,
        ..Default::default()
    };
    // SAFETY: both outputs outlive their calls, and the second says its size.
    unsafe {
        GetWindowRect(window, &mut now).unwrap();
        GetWindowPlacement(window, &mut placement).unwrap();
    }
    let size = |rect: RECT| (rect.right - rect.left, rect.bottom - rect.top);
    (size(now), size(placement.rcNormalPosition))
}

fn post(window: HWND, message: u32, command: u32) {
    // SAFETY: a posted message with no pointers in it.
    unsafe { PostMessageW(Some(window), message, WPARAM(command as usize), LPARAM(0)) }.unwrap();
}

/// An agent's side of a real bridge process.
struct Bridge {
    process: Child,
    output: BufReader<ChildStdout>,
}

impl Bridge {
    fn start(program: &Path, app: &str) -> Self {
        let mut process = Command::new(program)
            .args(["--mcp-stdio", app])
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .stderr(Stdio::null())
            .spawn()
            .unwrap();
        let output = BufReader::new(process.stdout.take().unwrap());
        Self { process, output }
    }

    fn say(&mut self, message: &Value) {
        let input = self.process.stdin.as_mut().unwrap();
        writeln!(input, "{message}").unwrap();
    }

    fn ask(&mut self, id: u32, method: &str, params: &Value) -> Value {
        self.say(&json!({ "jsonrpc": "2.0", "id": id, "method": method, "params": params }));
        let mut line = String::new();
        self.output.read_line(&mut line).unwrap();
        serde_json::from_str(&line).unwrap()
    }

    fn enter(&mut self) -> Value {
        let hello = json!({
            "protocolVersion": "2025-06-18", "capabilities": {},
            "clientInfo": { "name": "probe", "version": "1" },
        });
        let answer = self.ask(1, "initialize", &hello);
        self.say(&json!({ "jsonrpc": "2.0", "method": "notifications/initialized" }));
        answer
    }

    fn call(&mut self, id: u32, tool: &str, arguments: &Value) -> Value {
        let call = json!({ "name": tool, "arguments": arguments });
        self.ask(id, "tools/call", &call)
    }
}

impl Drop for Bridge {
    fn drop(&mut self) {
        drop(self.process.stdin.take());
        let _ = self.process.kill();
        let _ = self.process.wait();
    }
}

/// Serves one page to whoever asks.
fn page() -> String {
    let server = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let address = format!("http://{}/", server.local_addr().unwrap());
    std::thread::spawn(move || {
        for stream in server.incoming() {
            let Ok(mut stream) = stream else { return };
            let _ = stream.read(&mut [0; 4096]);
            let body = "<title>Probe</title><button>Save the probe</button>";
            let _ = write!(
                stream,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    address
}

struct Probe {
    program: PathBuf,
    identifier: String,
    data: PathBuf,
}

impl Drop for Probe {
    fn drop(&mut self) {
        if std::thread::panicking() {
            match std::fs::read_to_string(self.data.join("zephium.log")) {
                Ok(log) => eprintln!("its log:\n{log}"),
                Err(error) => eprintln!("its log could not be read: {error}"),
            }
        }
        // Only what this probe started and made.
        for pid in processes(&self.program) {
            let _ = Command::new("taskkill")
                .args(["/F", "/T", "/PID", &pid.to_string()])
                .output();
        }
        std::thread::sleep(Duration::from_secs(1));
        if let Err(error) = std::fs::remove_dir_all(&self.data) {
            eprintln!("left behind {}: {error}", self.data.display());
        }
    }
}

impl Probe {
    fn new() -> Self {
        let read = |name: &str| std::env::var(name).unwrap_or_else(|_| panic!("set {name}"));
        let program = PathBuf::from(read("ZEPHIUM_PROBE_PROGRAM"))
            .canonicalize()
            .unwrap();
        // The plain spelling, as Windows says it of a process.
        let program = PathBuf::from(program.to_string_lossy().trim_start_matches(r"\\?\"));
        let identifier = read("ZEPHIUM_PROBE_IDENTIFIER");
        assert!(
            identifier.starts_with("app.zephium.") && identifier != "app.zephium.dev",
            "an identity that is nobody's own"
        );
        let data = crate::platform::imp::roaming_data()
            .unwrap()
            .join(&identifier);
        assert!(!data.exists(), "{} is there already", data.display());
        assert!(!background_launch::is_running(&identifier));
        assert!(processes(&program).is_empty(), "it runs already");
        std::fs::create_dir_all(&data).unwrap();
        Self {
            program,
            identifier,
            data,
        }
    }

    fn set_up(&self, app: &'static str) {
        use zephium_core::ports::store::Store as _;
        let store = zephium_store::SqliteStore::open(&self.data).unwrap();
        assert!(zephium_app::finish_onboarding(&store));
        let free = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
        let port = free.local_addr().unwrap().port();
        for (key, value) in [("mcp.enabled", "true"), ("mcp.port", &port.to_string())] {
            assert!(store.set_app_setting(key.into(), value.into()));
        }
        store.shutdown_until(Instant::now() + Duration::from_secs(10));
        drop(store);
        ConnectionFile::of(&self.data)
            .edit_or_create(|record| {
                record.listen(port, false);
                record.turn(true);
                record.connect(app, "Probe", 1_800_000_000).unwrap();
            })
            .unwrap();
    }

    fn start(&self) {
        assert!(ask_explorer(
            self.program.clone(),
            background_launch::FLAG.into()
        ));
    }

    /// Waits for the window while making sure that it never has the focus.
    fn window(&self, bridges: &HashSet<u32>) -> HWND {
        let window = until("a window", || {
            let pids = &processes(&self.program) - bridges;
            self.has_no_focus();
            windows_of(&pids).first().copied()
        });
        for _ in 0..30 {
            self.has_no_focus();
            assert!(is_minimized(window));
            std::thread::sleep(Duration::from_millis(100));
        }
        window
    }

    fn has_no_focus(&self) {
        // SAFETY: the call takes nothing, and no window is a valid answer.
        let front = unsafe { GetForegroundWindow() };
        assert!(!runs(owner(front), &self.program), "it took the focus");
    }

    fn close(&self, window: HWND) {
        post(window, WM_CLOSE, 0);
        until("closed", || {
            (processes(&self.program).is_empty()
                && !background_launch::is_running(&self.identifier))
            .then_some(())
        });
    }
}

#[test]
#[ignore = "needs an unlocked screen and a program with an identity of its own"]
fn a_start_in_the_background() {
    const APP: &str = "probe-app";
    let probe = Probe::new();
    probe.set_up(APP);

    // The program really is of that identity: only there is this app known.
    // Nothing starts for an app that asks no tool.
    let mut bridges: Vec<_> = (0..3).map(|_| Bridge::start(&probe.program, APP)).collect();
    for bridge in &mut bridges {
        let answer = bridge.enter();
        assert!(answer["result"]["serverInfo"].is_object(), "{answer}");
        let tools = bridge.ask(2, "tools/list", &json!({}));
        assert!(tools["result"]["tools"].as_array().unwrap().len() > 15);
    }
    let ours: HashSet<u32> = bridges.iter().map(|bridge| bridge.process.id()).collect();
    assert_eq!(processes(&probe.program), ours);

    // Three agents use a tool at once, and one Zephium comes of it.
    let began = Instant::now();
    let calls: Vec<_> = bridges
        .into_iter()
        .map(|mut bridge| {
            std::thread::spawn(move || {
                let answer = bridge.call(3, "browser_list_tabs", &json!({}));
                (bridge, answer)
            })
        })
        .collect();
    let mut seen = HashSet::new();
    let window = until("a window", || {
        let pids = &processes(&probe.program) - &ours;
        seen.extend(&pids);
        probe.has_no_focus();
        windows_of(&pids).first().copied()
    });
    let mut bridges: Vec<Bridge> = calls
        .into_iter()
        .map(|call| {
            let (bridge, answer) = call.join().unwrap();
            assert_eq!(answer["result"]["isError"], false, "{answer}");
            bridge
        })
        .collect();
    println!("three calls answered after {:?}", began.elapsed());
    assert_eq!(probe.window(&ours).0, window.0);
    seen.extend(&processes(&probe.program) - &ours);
    assert_eq!(seen.len(), 1, "one process");

    // An agent works while the window stays where it is.
    let bridge = &mut bridges[0];
    let opened = bridge.call(
        4,
        "browser_new_tab",
        &json!({ "url": page(), "active": false }),
    );
    let text = opened["result"]["content"][0]["text"].as_str().unwrap();
    let opened: Value = serde_json::from_str(text).unwrap_or_else(|_| panic!("{opened}"));
    let tab = opened["tab_id"].as_str().unwrap().to_owned();
    let shown = bridge.call(5, "browser_snapshot", &json!({ "tab_id": tab }));
    let text = shown["result"]["content"][0]["text"].as_str().unwrap();
    assert!(text.contains("Save the probe"), "{shown}");
    assert!(is_minimized(window));
    probe.has_no_focus();

    // The person brings it up: a first run fills the screen.
    post(window, WM_SYSCOMMAND, SC_RESTORE);
    until("restored", || (!is_minimized(window)).then_some(()));
    until("maximized", || is_maximized(window).then_some(()));
    std::thread::sleep(Duration::from_secs(1));
    assert!(is_maximized(window));
    // SAFETY: the call takes no pointer.
    assert!(unsafe { IsWindowVisible(window) }.as_bool());
    // A second launch in the background changes nothing.
    probe.start();
    std::thread::sleep(Duration::from_secs(2));
    assert_eq!((&processes(&probe.program) - &ours).len(), 1);
    assert!(is_maximized(window));

    // It is made smaller, and the next time it comes back so.
    post(window, WM_SYSCOMMAND, SC_RESTORE);
    until("smaller", || (!is_maximized(window)).then_some(()));
    // SAFETY: the call takes no pointer.
    unsafe {
        SetWindowPos(
            window,
            None,
            60,
            60,
            1040,
            720,
            SWP_NOACTIVATE | SWP_NOZORDER,
        )
    }
    .unwrap();
    std::thread::sleep(Duration::from_secs(1));
    let (small, _) = sizes(window);
    bridges.clear();
    probe.close(window);

    probe.start();
    let window = probe.window(&HashSet::new());
    post(window, WM_SYSCOMMAND, SC_RESTORE);
    until("restored", || (!is_minimized(window)).then_some(()));
    std::thread::sleep(Duration::from_secs(1));
    assert!(!is_maximized(window));
    assert_eq!(sizes(window).0, small);
    post(window, WM_SYSCOMMAND, SC_MAXIMIZE);
    until("maximized", || is_maximized(window).then_some(()));
    std::thread::sleep(Duration::from_secs(1));
    probe.close(window);

    // Maximized, it remembers the size below. This time an ordinary launch
    // brings it up.
    probe.start();
    let window = probe.window(&HashSet::new());
    let second = Command::new(&probe.program).status().unwrap();
    assert!(second.success());
    until("restored", || (!is_minimized(window)).then_some(()));
    until("maximized", || is_maximized(window).then_some(()));
    std::thread::sleep(Duration::from_secs(1));
    // SAFETY: the call takes no pointer.
    assert!(unsafe { IsWindowVisible(window) }.as_bool());
    assert_eq!(sizes(window).1, small);
    probe.close(window);
}
