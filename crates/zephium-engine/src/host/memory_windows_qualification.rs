//! Opt-in measurements of what page environments cost, against real WebView2
//! controllers: which browser arguments take effect and what they save, and
//! what the low memory target does to a hidden page.
use super::qualification::{evaluate, until, Host};
use crate::platform::imp::{resume, sample_renderers, set_low_memory, try_suspend};
use std::io::{Read as _, Write as _};
use std::net::TcpListener;
use std::sync::mpsc;
use std::time::{Duration, Instant};
use webview2_com::Microsoft::Web::WebView2::Win32::{ICoreWebView2Environment, ICoreWebView2_2};
use windows::core::Interface as _;
use windows::Win32::UI::WindowsAndMessaging::{ShowWindow, SW_SHOWNOACTIVATE};
use wry::{WebView, WebViewBuilder, WebViewBuilderExtWindows, WebViewExtWindows};

const PAGE: &str = r#"<!doctype html><title>p</title><body><script>
window.shows=[];addEventListener('pageshow',e=>shows.push(e.persisted));
window.keep=Array.from({length:60},(_, i)=>new Array(100000).fill(i+Math.random()));
for(let i=0;i<4000;i++){const d=document.createElement('div');d.textContent='row '+i;document.body.append(d)}
</script>"#;

/// Serves the page on this device under two sites, `localhost` and
/// `127.0.0.1`; `/file` is a download.
fn serve() -> u16 {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(mut stream) = stream else { continue };
            std::thread::spawn(move || {
                let mut request = [0; 4096];
                let read = stream.read(&mut request).unwrap_or(0);
                let head = if request[..read].starts_with(b"GET /file") {
                    "content-type: application/octet-stream\r\ncontent-disposition: attachment; filename=probe.bin\r\n"
                } else {
                    "content-type: text/html\r\n"
                };
                let _ = write!(
                    stream,
                    "HTTP/1.1 200 OK\r\n{head}content-length: {}\r\nconnection: close\r\n\r\n{PAGE}",
                    PAGE.len()
                );
            });
        }
    });
    port
}

fn wait(time: Duration) {
    let from = Instant::now();
    until(|| from.elapsed() >= time, 120);
}

fn environment(view: &WebView) -> ICoreWebView2Environment {
    let core = view.webview().cast::<ICoreWebView2_2>().unwrap();
    unsafe { core.Environment() }.unwrap()
}

/// Every renderer: its private MiB, and how many pages it holds.
fn renderers(view: &WebView) -> Vec<(u64, usize)> {
    let (tx, rx) = mpsc::channel();
    assert!(sample_renderers(&environment(view), move |all| {
        let _ = tx.send(all);
    }));
    let mut found = None;
    until(
        || {
            found = rx.try_recv().ok();
            found.is_some()
        },
        10,
    );
    let mut found: Vec<_> = found
        .unwrap()
        .into_iter()
        .map(|(bytes, pages)| (bytes >> 20, pages.len()))
        .collect();
    found.sort_unstable();
    found
}

/// Working set and private MiB of the environment's processes, by kind, and
/// the browser's own feature arguments.
fn processes(view: &WebView) -> String {
    let mut browser = 0;
    unsafe { view.webview().BrowserProcessId(&mut browser) }.unwrap();
    let script = format!(
        "$a=Get-CimInstance Win32_Process -Filter \"Name='msedgewebview2.exe'\"|?{{$_.ProcessId -eq {browser} -or $_.ParentProcessId -eq {browser}}};\
         $w=0;$p=0;$a|%{{$g=Get-Process -Id $_.ProcessId -EA 0;$w+=$g.WorkingSet64;$p+=$g.PrivateMemorySize64}};\
         'n={{0}} ws={{1:n0}} private={{2:n0}}' -f @($a).Count,($w/1MB),($p/1MB);\
         ($a|? ProcessId -eq {browser}).CommandLine -split ' (?=--)'|?{{$_ -match 'features'}}"
    );
    let out = std::process::Command::new("powershell")
        .args(["-NoProfile", "-Command", &script])
        .output()
        .unwrap();
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .collect::<Vec<_>>()
        .join(" | ")
}

fn go(view: &WebView, url: &str) {
    view.load_url(url).unwrap();
    until(
        || evaluate(view, "location.href+' '+document.readyState") == format!("{url} complete"),
        20,
    );
}

fn com() {
    unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .ok()
        .unwrap();
    }
}

#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2; prints measurements"]
fn native_windows_page_arguments_probe() {
    com();
    let port = serve();
    let base = "--disable-features=msWebOOUI,msPdfOOUI";
    for (name, args) in [
        ("base", base.to_owned()),
        ("no spare", format!("{base},SpareRendererForSitePerProcess")),
        (
            "bfcache:max_size",
            format!("{base} --enable-features=BackForwardCache:max_size/1"),
        ),
        ("bfcache off", format!("{base},BackForwardCache")),
        (
            "quiet",
            format!("{base} --disable-background-networking --disable-domain-reliability --disable-sync --metrics-recording-only"),
        ),
        ("shipped", crate::network::browser_arguments()),
    ] {
        let root = std::env::temp_dir().join(format!("zephium-args-{}-{port}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let window = Host::new();
        let _ = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
        let mut context = wry::WebContext::new(Some(root.clone()));
        let (saved, heard) = mpsc::channel();
        let view = WebViewBuilder::new_with_web_context(&mut context)
            .with_url("about:blank")
            .with_visible(true)
            .with_focused(false)
            .with_scroll_bar_style(wry::ScrollBarStyle::FluentOverlay)
            .with_additional_browser_args(&args)
            .with_download_started_handler(|_, _| true)
            .with_download_completed_handler(move |_, _, ok| {
                let _ = saved.send(ok);
            })
            .build(&window)
            .unwrap();
        let (one, two) = (
            format!("http://localhost:{port}/a"),
            format!("http://127.0.0.1:{port}/b"),
        );
        go(&view, &one);
        let crossing = Instant::now();
        go(&view, &two);
        let crossing = crossing.elapsed().as_millis();
        wait(Duration::from_secs(3));
        let (held, all) = (renderers(&view), processes(&view));
        evaluate(&view, "history.back()");
        until(|| evaluate(&view, "location.pathname") == "/a", 10);
        wait(Duration::from_millis(500));
        let kept = evaluate(&view, "shows");
        let passkeys = evaluate(&view, "isSecureContext && !!window.PublicKeyCredential");
        evaluate(&view, "location.href='/file'");
        let mut done = None;
        let from = Instant::now();
        until(
            || {
                done = heard.try_recv().ok();
                done.is_some() || from.elapsed() > Duration::from_secs(8)
            },
            12,
        );
        println!("ARGS {name}: renderers(MiB,pages)={held:?} cross-site={crossing}ms bfcache={kept} passkeys={passkeys} download={done:?}\n     {all}");
        drop(view);
        drop(context);
        wait(Duration::from_millis(500));
        let _ = std::fs::remove_dir_all(&root);
    }
}

#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2; prints measurements"]
fn native_windows_low_memory_target_probe() {
    com();
    let port = serve();
    let root = std::env::temp_dir().join(format!("zephium-low-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    let window = Host::new();
    let _ = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
    let mut context = wry::WebContext::new(Some(root.clone()));
    let view = WebViewBuilder::new_with_web_context(&mut context)
        .with_url("about:blank")
        .with_visible(true)
        .with_focused(false)
        .with_additional_browser_args(crate::network::browser_arguments())
        .build(&window)
        .unwrap();
    go(&view, &format!("http://localhost:{port}/a"));
    wait(Duration::from_secs(4));
    let say = |what: &str| {
        println!(
            "LOW {what}: renderers={:?} {}",
            renderers(&view),
            processes(&view)
        )
    };
    say("shown");
    view.set_visible(false).unwrap();
    wait(Duration::from_secs(5));
    say("hidden");
    assert!(set_low_memory(&view, true));
    wait(Duration::from_secs(5));
    say("hidden, low");
    assert!(set_low_memory(&view, false));
    let back = Instant::now();
    view.set_visible(true).unwrap();
    evaluate(
        &view,
        "keep.reduce((a,b)=>a+b[5]+b.length,document.body.offsetHeight)",
    );
    println!("LOW back in {}ms", back.elapsed().as_millis());
    wait(Duration::from_secs(3));
    say("shown again");

    // The order the host keeps, over and over: low while it runs out of sight,
    // its usual measure before it is suspended, and shown again from either.
    for round in 0..12 {
        view.set_visible(false).unwrap();
        assert!(set_low_memory(&view, true));
        wait(Duration::from_millis(120));
        assert!(set_low_memory(&view, false));
        if round % 2 == 0 {
            let (tx, rx) = mpsc::channel();
            assert!(try_suspend(&view, move |asleep| {
                let _ = tx.send(asleep);
            }));
            let mut asleep = None;
            until(
                || {
                    asleep = rx.try_recv().ok();
                    asleep.is_some()
                },
                10,
            );
            assert_eq!(asleep, Some(true), "round {round}");
            resume(&view);
        }
        view.set_visible(true).unwrap();
        assert_eq!(evaluate(&view, "keep.length"), 60, "round {round}");
    }
    assert_eq!(evaluate(&view, "shows"), serde_json::json!([false]));
    drop(view);
    let _ = std::fs::remove_dir_all(&root);
}
