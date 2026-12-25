//! Opt-in check of what an outside agent may do in a page, against real
//! WebView2 pages of the browser's own host: that it sees and acts as told,
//! on screen and off, that nothing secret and nothing private reaches it, and
//! that the person's keyboard stays where it is.
// Reading back the pictures takes the codec that comes with this feature.
#![cfg(feature = "agentic-browser")]

use super::qualification::{pump, Host};
use crate::page_agent::{
    AgentButton, AgentScroll, AgentTarget, Answer, PageAgentFailure, PageAgentOp, PageAgentReply,
    PageAgentTicket,
};
use raw_window_handle::HasWindowHandle as _;
use serde_json::Value;
use std::cell::RefCell;
use std::io::{Read as _, Write as _};
use std::rc::Rc;
use std::sync::atomic::AtomicBool;
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use windows::Win32::UI::Input::KeyboardAndMouse::GetFocus;
use windows::Win32::UI::WindowsAndMessaging::{GetForegroundWindow, ShowWindow, SW_SHOWNOACTIVATE};
use wry::WebViewExtWindows as _;
use zephium_core::blocker::{ContentPolicyGeneration, ContentRuleDigest, ContentRules};
use zephium_core::geometry::Rect;
use zephium_core::ids::{ItemId, ProfileId};
use zephium_core::ports::engine::{Partition, UserContent, UserContentGeneration};

#[path = "page_agent_acts_windows_qualification.rs"]
mod acts;

type Task = Box<dyn FnOnce() + Send>;
type Reply = Result<PageAgentReply, PageAgentFailure>;

const APP: &str = r##"<!doctype html><title>Probe page</title><body style="margin:0;font:16px sans-serif">
<nav aria-label="Main"><a href="/next?token=hush">Next page</a></nav>
<main><h1>Orders</h1><p>Two <b>open</b> orders.</p><p style="visibility:hidden">unseen words</p>
<form id="form" onsubmit="event.preventDefault();log('submit',event)"><label>Name <input id="name" name="id"></label>
<input type="password" placeholder="Password" value="hunter2hunter2"><input id="code" autocomplete="one-time-code" value="918273">
<input aria-label="Payment" value="4242 4242 4242 4242"><input aria-label="City" value="Bandung">
<input type="date" id="date" aria-label="Date"><button id="save" type="button">Save "all"</button>
<button type="button" disabled>Never</button><label><input type="checkbox" id="tick">Agree</label><button id="send">Send</button></form>
<div id="rich" contenteditable aria-label="Message" style="width:300px;min-height:24px"></div><textarea id="note" aria-label="Note"></textarea>
<select id="size" aria-label="Size"><option value="s">Small</option><option value="l">Large</option></select>
<div style="position:relative;width:200px;height:40px"><button id="under" style="width:200px;height:40px">Under</button>
<div id="veil" class="curtain x" style="position:absolute;inset:0;background:#fff">secret veil words</div></div>
<p style="-webkit-text-security:disc">dotted words</p><input type="file" id="file"><div id="host"></div><iframe id="same" src="/frame" width="200" height="50" title="Inner"></iframe>
<iframe id="other" width="200" height="50"></iframe>
<div id="box" style="height:60px;width:200px;overflow:auto"><div style="height:600px">tall</div></div>
<div id="tall" style="height:2000px"></div><button id="deep">Deep</button>
<div id="paint" style="margin:900px 0 0 40px;width:120px;height:80px;background:rgb(200,30,60)"></div></main>
<script>
window.seen=[];window.tracked='';window.state='';
const log=(kind,event)=>seen.push(`${kind}:${event.target.id||event.target.localName}:${event.isTrusted}`);
for(const kind of ['click','dblclick','contextmenu','change'])addEventListener(kind,event=>log(kind,event),true);
document.getElementById('name').addEventListener('mouseover',()=>seen.push('over'));
// A field held by the page, as React holds one: a value it set itself is no change.
const own=Object.getOwnPropertyDescriptor(HTMLInputElement.prototype,'value');
const field=document.getElementById('name');
Object.defineProperty(field,'value',{configurable:true,get(){return own.get.call(this)},set(next){tracked=next;own.set.call(this,next)}});
field.addEventListener('input',()=>{const now=own.get.call(field);if(now!==tracked){tracked=state=now;}field.value=state;});
host.attachShadow({mode:'open'}).innerHTML='<button id="shade">Shaded</button>';
host.shadowRoot.firstChild.onclick=()=>seen.push('shade');
other.src=`http://localhost:${location.port}/frame`;
console.log('started',7);console.warn('careful');
setTimeout(()=>{throw new Error('broken on purpose')},0);
</script>"##;
const FRAME: &str =
    r#"<!doctype html><button onclick="parent.seen.push('framed')">Framed</button>"#;
const NEXT: &str =
    "<!doctype html><title>Second</title><button id=a>One</button><button id=b>Two</button>";
/// Lists that show only some of their items: one that puts itself back when it
/// is scrolled, one whose items a transform moves, one that only a script
/// scrolls, and one under a veil. Beside them a film, a sound and an article.
const LISTS: &str = r##"<!doctype html><title>Lists</title><style>
body{margin:0;font:16px sans-serif}.list{width:400px;height:40px;white-space:nowrap;position:relative}
.list a,.list button{display:inline-block;width:190px;height:36px;margin:0;border:0;padding:0}
#shelf{overflow:hidden}#rail{overflow:clip}#plain{overflow:hidden}#under{overflow:clip}
</style><body>
<aside class="promo-box"><p>Buy a thing you do not need, today, tomorrow and on every other day of the year.</p></aside>
<section aria-label="Shelf"><button id="fore" aria-label="Next">&gt;</button><div class="list" id="shelf"><a href="#s0">Shelf 0</a><a href="#s1">Shelf 1</a><a href="#s2">Shelf 2</a><a href="#s3">Shelf 3</a><a href="#s4">Shelf 4</a><a href="#s5">Shelf 5</a><a href="#s6" id="last">Shelf 6</a></div></section>
<section aria-label="Rail"><button id="back" aria-label="Previous">&lt;</button><button id="on" aria-label="Next">&gt;</button><div class="list" id="rail"><div id="track" style="transform:translateX(-190px)"><button>Rail 0</button><button>Rail 1</button><button>Rail 2</button><button>Rail 3</button><button>Rail 4</button><button>Rail 5</button></div></div></section>
<div class="list" id="plain"><button>Plain 0</button><button>Plain 1</button><button>Plain 2</button><button id="plain3">Plain 3</button></div>
<div style="position:relative;width:400px"><div class="list" id="under"><button>Under 0</button><button>Under 1</button><button>Under 2</button><button id="under3">Under 3</button></div><div id="veil" style="position:absolute;inset:0;background:#fff"></div></div>
<video id="film" title="Trailer" muted width="160" height="90"></video><audio id="sound" aria-label="Song" muted></audio>
<article><h1>The river came back</h1><p>After eleven dry years the river reached the lower fields again, and people walked out at dawn to look at it.</p>
<p>Nobody had planted there since the wells failed, so the first water ran over bare ground, straw and old wheel tracks.</p>
<div class="related-stories"><a href="/a">Ten other rivers</a><a href="/b">Rivers, ranked</a></div>
<p>By noon it stood a hand deep, and the engineers who opened the gate said that it would stay until the summer.</p></article>
<script>
window.seen=[];addEventListener('click',event=>{seen.push(`${event.target.textContent}:${event.isTrusted}`);event.preventDefault()},true);
shelf.addEventListener('scroll',()=>{shelf.scrollLeft=0});
const draw=document.createElement('canvas');draw.width=16;draw.height=16;const pen=draw.getContext('2d');
setInterval(()=>{pen.fillStyle=pen.fillStyle==='#000000'?'#ff0000':'#000000';pen.fillRect(0,0,16,16)},40);pen.fillRect(0,0,16,16);
film.srcObject=draw.captureStream(25);
const rate=8000,count=rate*75,wav=new DataView(new ArrayBuffer(44+count));
[...'RIFF'].forEach((c,i)=>wav.setUint8(i,c.charCodeAt()));wav.setUint32(4,36+count,true);[...'WAVEfmt '].forEach((c,i)=>wav.setUint8(8+i,c.charCodeAt()));
wav.setUint32(16,16,true);wav.setUint16(20,1,true);wav.setUint16(22,1,true);wav.setUint32(24,rate,true);wav.setUint32(28,rate,true);wav.setUint16(32,1,true);wav.setUint16(34,8,true);
[...'data'].forEach((c,i)=>wav.setUint8(36+i,c.charCodeAt()));wav.setUint32(40,count,true);for(let i=0;i<count;i++)wav.setUint8(44+i,128);
sound.src=URL.createObjectURL(new Blob([wav],{type:'audio/wav'}));
</script>"##;

fn serve() -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { return };
            let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
            let mut request = [0; 4096];
            let count = socket.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..count]).into_owned();
            let body = match request.split_whitespace().nth(1).unwrap_or("") {
                "/app" => APP,
                "/frame" => FRAME,
                "/lists" => LISTS,
                path if path.starts_with("/next") => NEXT,
                _ => "",
            };
            let _ = write!(
                socket,
                "HTTP/1.1 200 OK\r\nContent-Type: text/html; charset=utf-8\r\n\
                 Cache-Control: no-store\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

struct Browser {
    tasks: mpsc::Receiver<Task>,
    down: std::cell::Cell<bool>,
    /// While set, no request may move the keyboard.
    typing: std::cell::Cell<bool>,
    /// The longest the interface's thread was busy at one go.
    stall: std::cell::Cell<Duration>,
}

impl Browser {
    #[track_caller]
    fn until(&self, mut ready: impl FnMut() -> bool, seconds: u64) {
        let deadline = Instant::now() + Duration::from_secs(seconds);
        while !ready() {
            let turn = Instant::now();
            assert!(turn < deadline, "the page never got there");
            while let Ok(task) = self.tasks.try_recv() {
                task();
            }
            pump();
            self.stall.set(self.stall.get().max(turn.elapsed()));
        }
    }

    fn wait(&self, milliseconds: u64) {
        let settled = Instant::now() + Duration::from_millis(milliseconds);
        self.until(|| Instant::now() > settled, 10);
    }

    fn host<R: 'static>(&self, f: impl FnOnce(&mut super::super::EngineHost) -> R + 'static) -> R {
        let result = Rc::new(RefCell::new(None));
        let out = result.clone();
        assert!(super::super::dispatch::try_with(move |host| {
            *out.borrow_mut() = Some(f(host));
        }));
        let value = result
            .borrow_mut()
            .take()
            .expect("the host answers at once");
        value
    }

    fn begin(
        &self,
        tab: ItemId,
        profile: ProfileId,
        op: PageAgentOp,
    ) -> (PageAgentTicket, mpsc::Receiver<Reply>) {
        let (ticket, watch) = PageAgentTicket::new();
        let (tx, rx) = mpsc::channel();
        let answer =
            Answer::new(move |reply| tx.send(reply).expect("heard once, while waited for"));
        self.host(move |host| host.page_agent(tab, profile, op, watch, answer));
        (ticket, rx)
    }

    #[track_caller]
    fn ask(&self, tab: ItemId, profile: ProfileId, op: PageAgentOp) -> Reply {
        let asked = format!("{op:?}");
        let place = || unsafe { (GetForegroundWindow(), GetFocus()) };
        let before = place();
        let (_ticket, rx) = self.begin(tab, profile, op);
        let mut reply = None;
        self.until(
            || {
                reply = rx.try_recv().ok();
                reply.is_some()
            },
            25,
        );
        let after = place();
        // Whoever uses the computer may go to another window meanwhile.
        if self.typing.get() && before.0 == after.0 {
            assert_eq!(before.1, after.1, "{asked} moved the keyboard");
        }
        reply.unwrap()
    }

    fn open(&self, tab: ItemId, partition: Partition, address: &str) {
        let address = address.to_owned();
        self.host(move |host| {
            host.install_content_rules(
                partition.profile(),
                ContentPolicyGeneration::new(1).unwrap(),
                ContentRules::allow_all(ContentRuleDigest::from_bytes([0; 32])),
            );
            let token = Arc::new(AtomicBool::new(true));
            // The token lives as long as the tab: for the whole check.
            std::mem::forget(token.clone());
            host.create_view(
                tab,
                partition,
                &address,
                Rect::new(0.0, 0.0, 900.0, 620.0),
                token,
            );
        });
        self.until(
            || {
                self.host(move |host| {
                    host.views
                        .get(&tab)
                        .is_some_and(|view| view.navigation.committed_snapshot().is_some())
                })
            },
            20,
        );
    }

    fn show(&self, tab: ItemId, shown: bool) {
        self.host(move |host| {
            let view = &host.views[&tab].view;
            view.set_visible(shown).unwrap();
        });
        self.wait(300);
    }

    fn close(&self) -> bool {
        if self.down.replace(true) {
            return true;
        }
        let (tx, rx) = mpsc::channel();
        super::super::dispatch::shutdown(Box::new(move |clean| {
            let _ = tx.send(clean);
        }));
        let deadline = Instant::now() + Duration::from_secs(20);
        let clean = loop {
            if let Ok(clean) = rx.try_recv() {
                break clean;
            }
            if Instant::now() >= deadline {
                break false;
            }
            while let Ok(task) = self.tasks.try_recv() {
                task();
            }
            pump();
        };
        super::super::dispatch::make_unavailable_for_test();
        clean
    }
}

impl Drop for Browser {
    fn drop(&mut self) {
        self.close();
    }
}

/// One tab and its Space, asked as the desktop will.
struct Tab<'a>(&'a Browser, ItemId, ProfileId);

impl Tab<'_> {
    #[track_caller]
    fn value(&self, op: PageAgentOp) -> Value {
        match self.0.ask(self.1, self.2, op) {
            Ok(PageAgentReply::Value(value)) => value,
            Ok(PageAgentReply::Image { .. }) => panic!("a picture was not asked for"),
            Err(PageAgentFailure::Script(said)) => panic!("refused: {said}"),
            Err(PageAgentFailure::Covered(by)) => panic!("covered by {by}"),
            Err(failure) => panic!("refused: {failure:?}"),
        }
    }
    #[track_caller]
    fn refusal(&self, op: PageAgentOp) -> PageAgentFailure {
        self.0.ask(self.1, self.2, op).expect_err("refused")
    }
    #[track_caller]
    fn js(&self, expression: &str) -> Value {
        self.value(PageAgentOp::Evaluate {
            expression: expression.into(),
        })
    }
    #[track_caller]
    fn snapshot(&self, interactive_only: bool, max_chars: usize) -> Value {
        self.value(PageAgentOp::Snapshot {
            interactive_only,
            max_chars,
            session: 1,
            changes_only: false,
        })
    }
    #[track_caller]
    fn click(&self, target: AgentTarget) -> Value {
        self.value(click(target))
    }
    #[track_caller]
    fn write(&self, at: &str, text: &str, clear: bool, submit: bool) -> Value {
        self.value(PageAgentOp::Type {
            target: css(at),
            text: text.into(),
            clear,
            submit,
        })
    }
    #[track_caller]
    fn press(&self, key: &str) -> Value {
        self.value(PageAgentOp::Press { key: key.into() })
    }
    #[track_caller]
    fn picture(&self, target: Option<AgentTarget>) -> (Vec<u8>, u32, u32) {
        let op = PageAgentOp::Screenshot { target };
        match self.0.ask(self.1, self.2, op) {
            Ok(PageAgentReply::Image {
                mime,
                bytes,
                width,
                height,
            }) => {
                println!("PICTURE {mime} {width}x{height} {} bytes", bytes.len());
                assert!(bytes.len() <= 1_500_000);
                (bytes, width, height)
            }
            Err(PageAgentFailure::Script(said)) => panic!("refused: {said}"),
            other => panic!("no picture: {other:?}"),
        }
    }
    fn seen(&self) -> Value {
        self.js("seen.splice(0)")
    }
}

fn css(selector: &str) -> AgentTarget {
    AgentTarget::Selector(selector.into())
}
fn click(target: AgentTarget) -> PageAgentOp {
    PageAgentOp::Click {
        target,
        button: AgentButton::Left,
        double: false,
    }
}
/// The ref on the line that says `what`.
#[track_caller]
fn named(snapshot: &Value, what: &str) -> AgentTarget {
    let text = snapshot["text"].as_str().unwrap();
    let line = text.lines().find(|line| line.contains(what));
    let line = line.unwrap_or_else(|| panic!("no {what} in\n{text}"));
    let name = line.split(['[', ']']).nth(1).unwrap();
    AgentTarget::Ref(name.into())
}

/// A window of its own, the browser in it, and where that keeps its files.
fn launch() -> (Browser, Host, std::path::PathBuf) {
    unsafe {
        windows::Win32::System::Com::CoInitializeEx(
            None,
            windows::Win32::System::Com::COINIT_APARTMENTTHREADED,
        )
        .ok()
        .unwrap();
    }
    let root = std::env::temp_dir().join(format!("zephium-agent-probe-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&root);
    std::fs::create_dir_all(&root).unwrap();
    let window = Host::new();
    let _ = unsafe { ShowWindow(window.0, SW_SHOWNOACTIVATE) };
    let (tx, tasks) = mpsc::channel::<Task>();
    let dispatch: crate::MainThreadDispatch = Arc::new(move |task| tx.send(task).is_ok());
    super::super::dispatch::install(
        window.window_handle().unwrap().as_raw(),
        root.join("engine"),
        dispatch.clone(),
        UserContentGeneration::new(1).unwrap(),
        UserContent::default(),
        Arc::new(crate::NativeOpenAuthority {
            retirement: Default::default(),
            dispatch,
            fatal: Arc::new(|reason| panic!("{reason}")),
        }),
        Arc::new(|_| {}),
        Arc::new(|reason| panic!("{reason}")),
    )
    .unwrap();
    let browser = Browser {
        tasks,
        down: false.into(),
        typing: false.into(),
        stall: Duration::ZERO.into(),
    };
    (browser, window, root)
}

/// An item its list keeps out of sight: named as such, clicked all the same,
/// and never through what lies over it. Only one of these checks runs in a
/// process, for the engine starts once in it.
#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_page_agent_list_probe() {
    let (browser, window, root) = launch();
    let site = format!("http://127.0.0.1:{}", serve());
    let (space, id) = (ProfileId::generate(), ItemId::from(1));
    browser.open(id, Partition::Persistent(space), &format!("{site}/lists"));
    browser.show(id, true);
    let tab = Tab(&browser, id, space);
    browser.until(
        || tab.value(PageAgentOp::State)["ready_state"] == "complete",
        20,
    );
    let mut wrong = Vec::new();
    let mut check = |what: &str, right: bool, told: String| {
        println!("{} {what}: {told}", if right { "OK" } else { "WRONG" });
        if !right {
            wrong.push(what.to_owned());
        }
    };
    let asked = |op: PageAgentOp| match browser.ask(id, space, op) {
        Ok(PageAgentReply::Value(value)) => value.to_string(),
        Ok(_) => "a picture".into(),
        Err(PageAgentFailure::Covered(by)) => format!("covered by {by}"),
        Err(PageAgentFailure::Script(said)) => format!("refused: {said}"),
        Err(PageAgentFailure::OutOfView { next, link }) => {
            format!("out of view, next {next:?}, link {link:?}")
        }
        Err(failure) => format!("{failure:?}"),
    };

    let first = tab.snapshot(true, 12_000);
    let text = first["text"].as_str().unwrap().to_owned();
    println!("{text}");
    for (item, marked) in [
        ("Shelf 1", false),
        ("Shelf 3", true),
        ("Shelf 6", true),
        ("Rail 0", true),
        ("Rail 1", false),
        ("Rail 4", true),
    ] {
        let line = text.lines().find(|line| line.contains(item)).unwrap_or("");
        check(
            "marked",
            line.contains("(off its list)") == marked,
            line.into(),
        );
    }

    // Case 1: the shelf goes back on its own scroll event. Case 2: a transform
    // moves it, and nothing but the list's edge hides the item.
    for (item, said) in [
        ("Shelf 6", "[\"Shelf 6:false\"]"),
        ("Rail 4", "[\"Rail 4:false\"]"),
        ("Rail 1", "[\"Rail 1:true\"]"),
        ("Plain 3", "[\"Plain 3:true\"]"),
    ] {
        tab.seen();
        let told = asked(click(named(&first, item)));
        let seen = tab.seen().to_string();
        check(item, seen == said, format!("{told} {seen}"));
    }
    let told = asked(click(css("#under3")));
    check("under a veil", told == "covered by div#veil", told);

    // A pointer cannot hover there: the control that brings it there is named.
    let hover = |item: &str| PageAgentOp::Hover {
        target: named(&first, item),
    };
    for (item, control) in [("Shelf 6", "#fore"), ("Rail 4", "#on"), ("Rail 0", "#back")] {
        let refused = browser.ask(id, space, hover(item));
        let Err(PageAgentFailure::OutOfView {
            next: Some(next),
            link: None,
        }) = refused
        else {
            check(item, false, asked(hover(item)));
            continue;
        };
        tab.seen();
        tab.click(AgentTarget::Ref(next));
        let wanted = tab.js(&format!(
            "[document.querySelector('{control}').textContent+':true']"
        ));
        check("the control", tab.seen() == wanted, control.into());
    }
    tab.js(
        "rail.querySelector('button:nth-child(6)').outerHTML='<a href=\"/next?a=1\">Rail 5</a>'",
    );
    let far = tab.snapshot(true, 12_000);
    let refused = browser.ask(
        id,
        space,
        PageAgentOp::Hover {
            target: named(&far, "Rail 5"),
        },
    );
    let there = format!("{site}/next?a=1");
    check(
        "where it leads",
        matches!(&refused, Err(PageAgentFailure::OutOfView { link: Some(link), .. }) if *link == there),
        asked(PageAgentOp::Hover {
            target: named(&far, "Rail 5"),
        }),
    );
    check(
        "hovering in sight",
        asked(hover("Rail 1")).contains("pointer"),
        asked(hover("Rail 1")),
    );

    // Scrolling a list that only a script moves, one that goes back, and one
    // that cannot be scrolled.
    let scroll = |target: &str| {
        tab.value(PageAgentOp::Scroll {
            target: Some(css(target)),
            direction: AgentScroll::Right,
            amount: 150,
        })
    };
    tab.js("plain.scrollLeft=0");
    let moved = scroll("#plain3");
    check(
        "a hidden list scrolls",
        moved["moved"] == true && tab.js("Math.round(plain.scrollLeft)") == 150,
        moved.to_string(),
    );
    let back = scroll("#last");
    check(
        "put back",
        back["moved"] == false && back["put_back"] == true,
        back.to_string(),
    );
    let fixed = scroll("#track button");
    check("cannot move", fixed["moved"] == false, fixed.to_string());

    // What plays, from the elements themselves.
    tab.js("Promise.all([film.play(),sound.play()]).then(()=>1)");
    browser.wait(1_300);
    let media = tab.value(PageAgentOp::State)["media"].clone();
    let line = |at: usize| media[at].as_str().unwrap_or("").to_owned();
    check(
        "a film",
        line(0).starts_with("video \"Trailer\" playing 0:0") && line(0).contains("/ live muted"),
        line(0),
    );
    check(
        "a sound",
        line(1).starts_with("audio \"Song\" playing 0:0") && line(1).contains("/ 1:15 muted"),
        line(1),
    );
    let seen = tab.snapshot(true, 12_000);
    let seen = seen["text"].as_str().unwrap();
    check(
        "told on top",
        seen.starts_with("video \"Trailer\" playing"),
        String::new(),
    );

    // The article alone.
    let article = tab.value(PageAgentOp::Text {
        selector: None,
        max_chars: 20_000,
        article: true,
        offset: 0,
        find: None,
    });
    let read = article["text"].as_str().unwrap();
    check(
        "the article",
        article["article"] == true
            && read.contains("# The river came back")
            && read.contains("until the summer")
            && !["Shelf", "Ten other", "do not need"]
                .iter()
                .any(|other| read.contains(other)),
        read.to_owned(),
    );

    // Looking for edges stays cheap on a long page of nested lists.
    tab.js(
        "{const deep=document.createElement('div');deep.id='deep';let rows='';for(let i=0;i<4000;i++)rows+=`<div><span><button>Row ${i}</button></span></div>`;\
         deep.innerHTML='<div style=\"overflow:hidden;position:relative\">'.repeat(30)+rows+'</div>'.repeat(30);document.body.append(deep)}1",
    );
    let started = Instant::now();
    let long = tab.snapshot(true, 120_000);
    let took = started.elapsed();
    check(
        "a long page",
        long["text"].as_str().unwrap().contains("Row 3000") && took < Duration::from_millis(1_500),
        format!("{took:?}, truncated {}", long["truncated"]),
    );
    tab.js("deep.remove()");

    // The same through a shadow root, a slot and a frame, and a frame that is
    // itself out of sight.
    tab.js(
        "{const clip='width:100px;height:30px;overflow:clip;white-space:nowrap';\
         const host=document.createElement('div');host.id='shade';host.innerHTML='<button>Slotted</button>';\
         host.attachShadow({mode:'open'}).innerHTML=`<div style=\"${clip}\"><button style=\"width:120px\">Shade in</button><button>Shade off</button><slot></slot></div>`;\
         const frame=document.createElement('iframe');frame.width=300;frame.height=40;\
         frame.srcdoc=`<body style=\"margin:0\"><div style=\"${clip}\"><button style=\"width:120px\">Frame in</button><button onclick=\"parent.seen.push('framed')\">Frame off</button></div>`;\
         const list=document.createElement('div');list.style.cssText=clip;\
         list.innerHTML='<div style=\"display:inline-block;width:150px\"></div><iframe srcdoc=\"<button>Away</button>\"></iframe>';\
         document.body.prepend(host,frame,list)}1",
    );
    browser.wait(500);
    let parts = tab.snapshot(true, 12_000);
    let text = parts["text"].as_str().unwrap();
    for (item, marked) in [
        ("Shade in", false),
        ("Shade off", true),
        ("Slotted", true),
        ("Frame in", false),
        ("Frame off", true),
        ("Away", true),
    ] {
        let line = text.lines().find(|line| line.contains(item)).unwrap_or("");
        check(
            "marked in a part",
            line.contains("(off its list)") == marked && !line.is_empty(),
            line.into(),
        );
    }
    tab.seen();
    for (item, said) in [("Slotted", "Slotted:false"), ("Frame off", "framed")] {
        let told = asked(click(named(&parts, item)));
        let seen = tab.seen();
        check(
            item,
            seen == serde_json::json!([said]),
            format!("{told} {seen}"),
        );
    }

    // Within a part as large as the page, whose edge keeps a drawer out of
    // sight: with a dialog in front nothing below it is told of a click.
    tab.js(
        "{const app=document.createElement('div');app.id='app';\
         app.style.cssText='position:fixed;inset:0;overflow:hidden;background:#fff';\
         app.innerHTML='<p>Words</p><nav style=\"position:absolute;left:0;top:60px;width:200px;transform:translateX(-100%)\"><button id=drawer>Delete account</button></nav>\
         <div id=dimmer hidden style=\"position:fixed;inset:0\"></div><dialog id=sure>Sure?</dialog>';\
         document.body.append(app)}1",
    );
    for (before, wanted, clicked) in [
        ("1", "via", true),
        ("dimmer.hidden=false;1", "covered by div#dimmer", false),
        (
            "dimmer.hidden=true;sure.showModal();1",
            "covered by dialog#sure",
            false,
        ),
    ] {
        tab.js(before);
        tab.seen();
        let told = asked(click(css("#drawer")));
        let seen = tab.seen().to_string();
        check(
            "a drawer",
            told.contains(wanted) && seen.contains("Delete account:false") == clicked,
            format!("{told} {seen}"),
        );
    }
    tab.js("app.remove();1");

    // Off screen the shelf hears of no scroll, and the click gets there too.
    browser.show(id, false);
    for item in ["Shelf 6", "Rail 4"] {
        tab.seen();
        let told = asked(click(named(&first, item)));
        let seen = tab.seen().to_string();
        check(
            "off screen",
            seen == format!("[\"{item}:false\"]"),
            format!("{told} {seen}"),
        );
    }

    assert!(wrong.is_empty(), "wrong: {wrong:?}");
    assert!(browser.close(), "the engine closes cleanly");
    drop(window);
    let _ = std::fs::remove_dir_all(&root);
}

#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_page_agent_probe() {
    let (browser, window, root) = launch();
    let port = serve();
    let site = format!("http://127.0.0.1:{port}");
    let (space, id) = (ProfileId::generate(), ItemId::from(1));
    browser.open(id, Partition::Persistent(space), &format!("{site}/app"));
    browser.show(id, true);
    let tab = Tab(&browser, id, space);
    browser.until(
        || {
            let state = tab.value(PageAgentOp::State);
            state["ready_state"] == "complete" && state["idle_ms"].as_u64() > Some(200)
        },
        20,
    );
    // Another page has the keyboard, as the interface has while the person
    // writes in it.
    let beside = ItemId::from(5);
    browser.open(
        beside,
        Partition::Persistent(space),
        &format!("{site}/next"),
    );
    browser.host(move |host| {
        let view = &host.views[&beside].view;
        view.set_bounds(wry::Rect {
            position: wry::dpi::PhysicalPosition::new(0, 700).into(),
            size: wry::dpi::PhysicalSize::new(300, 40).into(),
        })
        .unwrap();
        view.set_visible(true).unwrap();
        view.focus().unwrap();
    });
    browser.wait(400);
    assert!(!unsafe { GetFocus() }.is_invalid());
    browser.typing.set(true);
    let front = unsafe { GetForegroundWindow() };

    // What it sees.
    let first = tab.snapshot(true, 12_000);
    let text = first["text"].as_str().unwrap().to_owned();
    println!("{text}");
    assert_eq!(first["url"], format!("{site}/app"));
    assert_eq!(first["title"], "Probe page");
    for line in [
        "navigation \"Main\"",
        "link \"Next page\" -> /next?token=<hidden>",
        "heading 1 \"Orders\"",
        "textbox \"Name\" (empty)",
        "textbox \"Password\" (filled)",
        "textbox \"code\" (filled)",
        "textbox \"Payment\" (filled)",
        "textbox \"City\" value \"Bandung\"",
        "button \"Save \\\"all\\\"\"",
        "button \"Never\" (disabled)",
        "checkbox \"Agree\" (not checked)",
        "combobox \"Size\" value \"Small\" options \"Small\" | \"Large\"",
        "button \"Shaded\"",
        "frame \"Inner\"",
        "button \"Framed\"",
        "button \"Deep\" (below)",
    ] {
        assert!(text.contains(line), "{line}");
    }
    assert!(text.contains(&format!(
        "frame from localhost:{port}, whose content cannot be read"
    )));
    let whole = tab.snapshot(false, 60_000)["text"]
        .as_str()
        .unwrap()
        .to_owned();
    let read = tab.value(PageAgentOp::Text {
        selector: None,
        max_chars: 20_000,
        article: false,
        offset: 0,
        find: None,
    });
    let read = read["text"].as_str().unwrap().to_owned();
    println!("----\n{read}");
    assert!(whole.contains("text \"Two open orders.\""));
    assert!(read.contains("# Orders") && read.contains("Two open orders."));
    for told in [&text, &whole, &read] {
        for hidden in ["hunter2", "918273", "4242", "unseen", "hush", "dotted"] {
            assert!(!told.contains(hidden), "{hidden}");
        }
    }
    let next =
        serde_json::json!([{ "text": "Next page", "url": format!("{site}/next?token=hush") }]);
    let links = tab.value(PageAgentOp::Links { limit: 10 });
    assert_eq!(links["links"], next);
    assert_eq!(links["truncated"], false);
    let little = tab.snapshot(true, 200);
    assert_eq!(little["truncated"], true);
    assert!(little["text"].as_str().unwrap().len() <= 200);
    let save = named(&first, "Save");
    assert!(
        named(&tab.snapshot(true, 12_000), "Save") == save,
        "a ref stays"
    );

    // The pointer, on screen.
    tab.seen();
    assert_eq!(tab.click(save.clone())["via"], "pointer");
    assert_eq!(tab.seen(), serde_json::json!(["click:save:true"]));
    tab.value(PageAgentOp::Click {
        target: save.clone(),
        button: AgentButton::Left,
        double: true,
    });
    assert_eq!(
        tab.seen(),
        serde_json::json!(["click:save:true", "click:save:true", "dblclick:save:true"])
    );
    let right = tab.value(PageAgentOp::Click {
        target: save.clone(),
        button: AgentButton::Right,
        double: false,
    });
    assert_eq!(right["via"], "script");
    assert_eq!(tab.seen(), serde_json::json!(["contextmenu:save:false"]));
    tab.click(named(&first, "Shaded"));
    tab.click(named(&first, "Framed"));
    assert_eq!(
        tab.seen(),
        serde_json::json!(["click:host:true", "shade", "framed"])
    );
    tab.click(named(&first, "Deep"));
    assert_eq!(tab.seen(), serde_json::json!(["click:deep:true"]));
    tab.click(css("#tick"));
    assert_eq!(tab.js("tick.checked"), true);
    let covered = tab.refusal(click(css("#under")));
    assert!(covered == PageAgentFailure::Covered("div#veil.curtain".into()));
    assert!(tab.refusal(click(css("button[disabled]"))) == PageAgentFailure::Disabled);
    assert!(matches!(
        tab.refusal(click(css("#file"))),
        PageAgentFailure::Script(_)
    ));
    assert!(tab.refusal(click(css("#nowhere"))) == PageAgentFailure::NotFound);
    assert!(tab.refusal(click(css("a[["))) == PageAgentFailure::BadSelector);
    tab.seen();
    assert_eq!(
        tab.value(PageAgentOp::Hover {
            target: css("#name")
        })["via"],
        "pointer"
    );
    assert_eq!(tab.seen(), serde_json::json!(["over"]));
    browser.host(move |host| {
        unsafe { host.views[&id].view.controller().SetZoomFactor(1.5) }.unwrap();
    });
    browser.wait(400);
    tab.click(css("#save"));
    assert_eq!(
        tab.seen(),
        serde_json::json!(["click:save:true"]),
        "zoomed in"
    );
    browser.host(move |host| {
        unsafe { host.views[&id].view.controller().SetZoomFactor(1.0) }.unwrap();
    });
    browser.wait(400);

    // The keyboard, on screen.
    let wrote = tab.write("#name", "Budi", false, false);
    assert_eq!(
        (&wrote["via"], &wrote["took"], &wrote["exact"]),
        (&"keyboard".into(), &true.into(), &true.into())
    );
    assert!(!wrote.to_string().contains("Budi"), "never the text itself");
    tab.write("#name", " S", false, false);
    assert_eq!(
        tab.js("[state, own.get.call(field)]"),
        serde_json::json!(["Budi S", "Budi S"])
    );
    tab.seen();
    let sent = tab.write("#name", "Ani", true, true);
    assert_eq!(sent["submitted"], true);
    assert_eq!(tab.js("state"), "Ani");
    let seen = tab.seen();
    assert!(seen.to_string().contains("submit:"), "{seen}");
    assert_eq!(tab.write("#rich", "satu\ndua", false, false)["took"], true);
    assert_eq!(tab.js("rich.innerText"), "satu\ndua");
    tab.write("#rich", "tiga", true, false);
    assert_eq!(tab.js("rich.innerText"), "tiga");
    assert_eq!(
        tab.write("#date", "2026-12-25", false, false)["exact"],
        true
    );
    assert_eq!(tab.js("date.value"), "2026-12-25");
    tab.write("#note", "abc", false, false);
    tab.press("Control+A");
    assert_eq!(tab.press("Backspace")["via"], "keyboard");
    tab.press("x");
    tab.press("Shift+y");
    assert_eq!(tab.js("note.value"), "xY");
    for key in ["Control+V", "Shift+Insert", "Control+C", "Hyper+A"] {
        let refused = tab.refusal(PageAgentOp::Press { key: key.into() });
        assert!(refused == PageAgentFailure::BadKey, "{key}");
    }
    let chosen = tab.value(PageAgentOp::Select {
        target: css("#size"),
        value: None,
        label: Some("large".into()),
    });
    assert_eq!(
        (&chosen["took"], tab.js("size.value")),
        (&true.into(), "l".into())
    );

    // Scrolling and waiting.
    let scrolled = tab.value(PageAgentOp::Scroll {
        target: Some(css("#box div")),
        direction: AgentScroll::Down,
        amount: 100,
    });
    assert_eq!(
        (&scrolled["moved"], tab.js("box.scrollTop")),
        (&true.into(), 100.into())
    );
    tab.js("scrollTo(0,0)");
    tab.value(PageAgentOp::Scroll {
        target: None,
        direction: AgentScroll::Down,
        amount: 300,
    });
    assert_eq!(tab.js("Math.round(scrollY)"), 300);
    let found = |selector: Option<&str>, text: Option<&str>| {
        tab.value(PageAgentOp::Has {
            selector: selector.map(Into::into),
            text: text.map(Into::into),
        })["found"]
            .clone()
    };
    assert_eq!(found(Some("#save"), None), true);
    assert_eq!(found(Some("#gone"), None), false);
    assert_eq!(found(None, Some("two OPEN orders")), true);
    assert_eq!(found(None, Some("unseen words")), false);

    // The agent's own script, and the console.
    assert_eq!(
        tab.js("await Promise.resolve({a:[1]})"),
        serde_json::json!({"a": [1]})
    );
    assert_eq!(tab.js("undefined"), Value::Null);
    assert_eq!(
        tab.js("new Promise(done=>setTimeout(done,50,'late'))"),
        "late"
    );
    assert_eq!(tab.js("const twice=1;twice"), 1);
    assert_eq!(tab.js("const twice=2;[twice]"), serde_json::json!([2]));
    let rejected = tab.refusal(PageAgentOp::Evaluate {
        expression: "Promise.reject(new Error('no luck'))".into(),
    });
    assert!(matches!(&rejected, PageAgentFailure::Script(said) if said.contains("no luck")));
    let thrown = tab.refusal(PageAgentOp::Evaluate {
        expression: "nothing.here".into(),
    });
    assert!(matches!(&thrown, PageAgentFailure::Script(said) if said.contains("ReferenceError")));
    for expression in ["window", "'x'.repeat(300000)"] {
        let refused = tab.refusal(PageAgentOp::Evaluate {
            expression: expression.into(),
        });
        assert!(
            matches!(refused, PageAgentFailure::Script(_)),
            "{expression}"
        );
    }
    // An answer of 50 MB is refused, and the interface goes on meanwhile.
    for expression in ["'x'.repeat(50e6)", "['x'.repeat(50e6)]"] {
        browser.stall.set(Duration::ZERO);
        let refused = tab.refusal(PageAgentOp::Evaluate {
            expression: expression.into(),
        });
        let stall = browser.stall.get();
        println!("STALL {stall:?} for {expression}");
        assert!(
            matches!(&refused, PageAgentFailure::Script(said) if said.contains("too large")),
            "{expression}: {refused:?}"
        );
        assert!(
            stall < Duration::from_millis(500),
            "{expression}: {stall:?}"
        );
    }
    let started = Instant::now();
    let held = tab.refusal(PageAgentOp::Evaluate {
        expression: "for(;;);".into(),
    });
    assert!(held == PageAgentFailure::TimedOut);
    assert!(
        started.elapsed() < Duration::from_secs(12),
        "the page is let go"
    );
    for round in 0..2 {
        let console = tab.value(PageAgentOp::Console { limit: 50 });
        println!("{console}");
        let entries = console["entries"].as_array().unwrap();
        let has = |level: &str, text: &str| {
            entries.iter().any(|entry| {
                entry["level"] == level && entry["text"].as_str().unwrap().contains(text)
            })
        };
        assert!(
            has("log", "started 7") && has("warn", "careful"),
            "round {round}"
        );
        assert!(has("error", "broken on purpose"), "round {round}");
        assert!(entries[0]["source"].as_str().unwrap().starts_with(&site));
    }
    let newest = tab.value(PageAgentOp::Console { limit: 1 });
    assert_eq!(newest["entries"].as_array().unwrap().len(), 1);

    // The picture, whole and of one element, which is brought on screen first.
    let (_, width, height) = tab.picture(None);
    assert!(width.max(height) <= 1_568 && width > 100);
    let ratio = |script: &str| tab.js(script).as_f64().unwrap();
    for zoom in [1.0, 1.5] {
        browser.host(move |host| {
            unsafe { host.views[&id].view.controller().SetZoomFactor(zoom) }.unwrap();
        });
        browser.wait(400);
        tab.js("scrollTo(0,0)");
        let (bytes, width, height) = tab.picture(Some(css("#paint")));
        let scale = ratio("devicePixelRatio");
        for (side, length) in [(width, 120.0), (height, 80.0)] {
            assert!(
                (f64::from(side) - length * scale).abs() <= 1.0,
                "{side} at {scale}"
            );
        }
        let painted = image::load_from_memory(&bytes).unwrap().into_rgb8();
        let whole = painted.enumerate_pixels().all(|(x, y, pixel)| {
            // An edge can share its pixels with the ground beside it.
            let edge = x == 0 || y == 0 || x + 1 == width || y + 1 == height;
            let near = |at: usize, to: u8| pixel.0[at].abs_diff(to) <= 12;
            edge || (near(0, 200) && near(1, 30) && near(2, 60))
        });
        assert!(whole, "only the element, at {zoom}");
        // One in a frame, and one larger than the view.
        let (_, width, _) = tab.picture(Some(css("button[onclick]")));
        let framed = "same.contentDocument.querySelector('button').getBoundingClientRect().width";
        assert!(
            (f64::from(width) - ratio(framed) * scale).abs() <= 2.0,
            "framed at {zoom}"
        );
        let (_, wide, tall) = tab.picture(Some(css("#tall")));
        let view = ratio("innerHeight/document.documentElement.clientWidth");
        assert!(
            (f64::from(tall) / f64::from(wide) - view).abs() < 0.02,
            "{wide}x{tall}"
        );
    }
    browser.host(move |host| {
        unsafe { host.views[&id].view.controller().SetZoomFactor(1.0) }.unwrap();
    });
    browser.wait(400);
    let shot = |target: AgentTarget| PageAgentOp::Screenshot {
        target: Some(target),
    };
    assert!(tab.refusal(shot(css("#nowhere"))) == PageAgentFailure::NotFound);
    assert!(matches!(
        tab.refusal(shot(css("p[style*=hidden]"))),
        PageAgentFailure::Script(_)
    ));

    // Nothing of it moved the person's keyboard or brought a window up.
    assert!(front == window.0 || unsafe { GetForegroundWindow() } != window.0);

    // Out of sight: the same, without a pointer.
    browser.show(id, false);
    tab.js("scrollTo(0,0)");
    tab.seen();
    let away = tab.snapshot(true, 12_000);
    assert_eq!(tab.click(named(&away, "Save"))["via"], "script");
    assert_eq!(tab.seen(), serde_json::json!(["click:save:false"]));
    let wrote = tab.write("#name", "Citra", true, true);
    assert_eq!(
        (&wrote["via"], &wrote["took"], &wrote["submitted"]),
        (&"script".into(), &true.into(), &true.into())
    );
    assert_eq!(tab.js("state"), "Citra");
    let seen = tab.seen();
    assert!(seen.to_string().contains("submit:"), "{seen}");
    tab.write("#rich", "empat", true, false);
    assert_eq!(tab.js("rich.innerText"), "empat");
    tab.write("#note", "", true, false);
    tab.press("z");
    assert_eq!(tab.js("note.value"), "z");
    for target in [None, Some(css("#paint"))] {
        let refused = tab.refusal(PageAgentOp::Screenshot { target });
        assert!(refused == PageAgentFailure::NotShown);
    }
    assert_eq!(tab.value(PageAgentOp::Links { limit: 10 })["links"], next);

    // A script of the page's own names is no way around the refs.
    assert_eq!(tab.js("typeof zephiumPageAgent"), "undefined");

    // On to another page: a ref of the old one never means a thing there.
    let gone = tab.click(css("nav a"));
    assert_eq!(gone["via"], "script");
    browser.until(
        || {
            let state = tab.value(PageAgentOp::State);
            state["title"] == "Second" && state["navigating"] == false
        },
        20,
    );
    assert!(tab.refusal(click(save.clone())) == PageAgentFailure::Stale);
    browser.show(id, true);
    assert!(tab.refusal(shot(save.clone())) == PageAgentFailure::Stale);
    browser.show(id, false);
    let second = tab.snapshot(true, 12_000);
    println!("{}", second["text"].as_str().unwrap());
    assert!(tab.refusal(click(save)) == PageAgentFailure::Stale);
    tab.click(named(&second, "Two"));

    // Nobody else's page, and never a private one.
    let private = (ItemId::from(2), ProfileId::generate());
    browser.open(
        private.0,
        Partition::Ephemeral(private.1),
        &format!("{site}/app"),
    );
    for op in [
        PageAgentOp::State,
        PageAgentOp::Screenshot { target: None },
        PageAgentOp::Links { limit: 10 },
        PageAgentOp::Evaluate {
            expression: "1".into(),
        },
    ] {
        for profile in [private.1, space] {
            assert!(matches!(
                browser.ask(private.0, profile, op.clone()),
                Err(PageAgentFailure::Private)
            ));
        }
        assert!(matches!(
            browser.ask(id, private.1, op),
            Err(PageAgentFailure::NoPage)
        ));
    }
    let blank = ItemId::from(3);
    browser.open(blank, Partition::Persistent(space), "about:blank");
    assert!(Tab(&browser, blank, space).refusal(PageAgentOp::State) == PageAgentFailure::Blocked);

    // Closed while it is being asked, a page still answers, once.
    let (ticket, rx) = browser.begin(
        id,
        space,
        PageAgentOp::Evaluate {
            expression: "new Promise(()=>{})".into(),
        },
    );
    browser.wait(200);
    browser.host(move |host| host.close(id));
    let mut answers = Vec::new();
    browser.until(
        || {
            answers.extend(rx.try_iter());
            !answers.is_empty()
        },
        3,
    );
    drop(ticket);
    assert!(answers[0].is_err());
    // The one who asked is gone: the request ends as well.
    let away = ItemId::from(4);
    browser.open(away, Partition::Persistent(space), &format!("{site}/next"));
    let (ticket, rx) = browser.begin(
        away,
        space,
        PageAgentOp::Evaluate {
            expression: "new Promise(()=>{})".into(),
        },
    );
    browser.wait(200);
    drop(ticket);
    browser.until(|| rx.try_recv().is_ok(), 3);

    assert!(browser.close(), "the engine closes cleanly");
    drop(window);
    let _ = std::fs::remove_dir_all(&root);
}
