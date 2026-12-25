//! The parts of an agent's reach that lean on the browser itself: what a
//! page's dialogs, frames, files, drags and requests really do in WebView2.
//! One probe a process, for the engine starts once in it.

use super::*;
use crate::page_agent::{AgentMedia, AgentNetwork};
use crate::platform::imp::page_agent::call;
use std::sync::Mutex;
use zephium_core::blocker::{
    ContentRuleCoverage, NetworkDecision, NetworkRequest, NetworkRequestPolicy,
};

const ACTS: &str = r##"<!doctype html><title>Acts / one</title><body style="margin:0;font:16px sans-serif">
<h1>Basket</h1><p id="count">0 items</p>
<button id="add" onclick="setTimeout(()=>{count.textContent='1 item';const b=document.createElement('button');b.textContent='Pay';document.body.append(b)},300)">Add</button>
<button id="idle">Idle</button>
<button id="ask" onclick="asked.push(confirm('Delete budi?'))">Ask</button>
<button id="name" onclick="asked.push(prompt('Name?','Ani'))">Name</button>
<button id="late" onclick="setTimeout(()=>asked.push(confirm('Late?')),900)">Late</button>
<a id="leave" href="/next">Leave</a>
<div id="card" draggable="true" style="width:80px;height:40px;background:#cde">Card</div>
<div id="bin" style="width:160px;height:60px;background:#eee">Bin</div>
<div id="rail" style="position:relative;width:400px;height:30px;background:#ddd"><div id="knob" style="position:absolute;left:0;width:30px;height:30px;background:#456"></div></div>
<input type="file" id="many" multiple style="display:none"><label id="pick">Photo <input type="file" id="single"></label>
<iframe id="other" width="300" height="80"></iframe><iframe id="near" width="300" height="80"></iframe>
<audio id="song" aria-label="Song"></audio>
<div style="height:1500px"></div><div id="far" style="height:40px">Far end</div>
<script>
window.asked=[];window.seen=[];
card.ondragstart=e=>{e.dataTransfer.setData('text/plain','card 7');seen.push('start:'+e.isTrusted)};
bin.ondragover=e=>e.preventDefault();
bin.ondrop=e=>{e.preventDefault();seen.push('drop:'+e.dataTransfer.getData('text/plain')+':'+e.isTrusted)};
card.ondragend=()=>seen.push('end');
let from=null;knob.onpointerdown=e=>{from=e.clientX-knob.offsetLeft;seen.push('down:'+e.isTrusted)};
addEventListener('pointermove',e=>{if(from!==null)knob.style.left=Math.max(0,Math.min(370,e.clientX-from))+'px'});
addEventListener('pointerup',()=>{if(from!==null){from=null;seen.push('up')}});
for(const f of [many,single])f.onchange=e=>seen.push('files:'+[...f.files].map(x=>x.name+'='+x.size)+':'+e.isTrusted);
const rate=8000,size=rate*75,wav=new DataView(new ArrayBuffer(44+size));
[...'RIFF'].forEach((c,i)=>wav.setUint8(i,c.charCodeAt()));wav.setUint32(4,36+size,true);[...'WAVEfmt '].forEach((c,i)=>wav.setUint8(8+i,c.charCodeAt()));
wav.setUint32(16,16,true);wav.setUint16(20,1,true);wav.setUint16(22,1,true);wav.setUint32(24,rate,true);wav.setUint32(28,rate,true);wav.setUint16(32,1,true);wav.setUint16(34,8,true);
[...'data'].forEach((c,i)=>wav.setUint8(36+i,c.charCodeAt()));wav.setUint32(40,size,true);for(let i=0;i<size;i++)wav.setUint8(44+i,128);
song.src=URL.createObjectURL(new Blob([wav],{type:'audio/wav'}));
</script>"##;

/// Answers by path, and keeps each request's first line and cookies.
fn answer(heard: Arc<Mutex<Vec<String>>>) -> u16 {
    let listener = std::net::TcpListener::bind(("127.0.0.1", 0)).unwrap();
    let port = listener.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for socket in listener.incoming() {
            let Ok(mut socket) = socket else { return };
            let _ = socket.set_read_timeout(Some(Duration::from_secs(2)));
            let mut request = [0; 8192];
            let count = socket.read(&mut request).unwrap_or(0);
            let request = String::from_utf8_lossy(&request[..count]).into_owned();
            let cookie = request
                .lines()
                .find(|line| line.to_ascii_lowercase().starts_with("cookie:"))
                .unwrap_or("-");
            let line = request.lines().next().unwrap_or_default();
            heard.lock().unwrap().push(format!("{line} {cookie}"));
            let path = line.split_whitespace().nth(1).unwrap_or("").to_owned();
            let html = "Content-Type: text/html; charset=utf-8\r\nCache-Control: no-store";
            let json = "Content-Type: application/json\r\nCache-Control: no-store";
            let (status, headers, body) = match path.split('?').next().unwrap_or("") {
                "/acts" => ("200 OK", html, ACTS),
                "/inner" => ("200 OK", html, "<!doctype html><p>Words within the frame</p>"),
                "/next" => ("200 OK", html, "<!doctype html><title>Second</title><p>Next</p>"),
                "/api/me" => (
                    "200 OK",
                    "Content-Type: application/json\r\nCache-Control: no-store\r\nSet-Cookie: sid=hush; Path=/; HttpOnly",
                    r#"{"name":"Budi","access_token":"hush"}"#,
                ),
                "/api/bad" => ("500 Broken", json, r#"{"error":"no stock"}"#),
                "/go" => ("302 Found", "Location: /api/bad?code=hush", ""),
                "/kept" => (
                    "200 OK",
                    "Content-Type: text/plain\r\nCache-Control: max-age=600",
                    "kept words",
                ),
                _ => ("404 Not Found", html, ""),
            };
            let _ = write!(
                socket,
                "HTTP/1.1 {status}\r\n{headers}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{body}",
                body.len()
            );
        }
    });
    port
}

struct NoAds;

impl NetworkRequestPolicy for NoAds {
    fn decide(&self, request: &NetworkRequest<'_>) -> NetworkDecision {
        if request.url().contains("/ads") {
            NetworkDecision::Block
        } else {
            NetworkDecision::Allow
        }
    }
}

#[derive(Default)]
struct Checks(RefCell<Vec<String>>);

impl Checks {
    fn see(&self, what: &str, right: bool, told: impl std::fmt::Display) {
        println!("{} {what}: {told}", if right { "OK" } else { "WRONG" });
        if !right {
            self.0.borrow_mut().push(what.to_owned());
        }
    }
}

/// An answer or refusal in full, which only a probe on its own page may print.
fn whole(reply: Reply) -> String {
    match reply {
        Ok(PageAgentReply::Value(value)) => value.to_string(),
        Ok(_) => "a picture".into(),
        Err(PageAgentFailure::Covered(by)) => format!("covered by {by}"),
        Err(PageAgentFailure::Script(said)) => format!("refused: {said}"),
        Err(PageAgentFailure::DialogOpen {
            kind,
            message,
            yours,
        }) => format!("open: {kind} {message} {yours}"),
        Err(failure) => format!("{failure:?}"),
    }
}

/// One tab with the acts page on it, on screen, under rules that block `/ads`.
fn begin(browser: &Browser, site: &str) -> (ItemId, ProfileId) {
    let (space, id) = (ProfileId::generate(), ItemId::from(1));
    // Before the page is made: the rules `open` brings are older.
    browser.host(move |host| {
        let coverage = ContentRuleCoverage {
            source_rules: 1,
            accepted_rules: 1,
            blocking_rule_entries: 1,
            ..ContentRuleCoverage::default()
        };
        let rules = ContentRules::runtime(
            ContentRuleDigest::from_bytes([1; 32]),
            coverage,
            Arc::new(NoAds),
        );
        host.install_content_rules(
            space,
            ContentPolicyGeneration::new(2).unwrap(),
            rules.expect("rules"),
        );
        // Unknown preferences count as protection paused.
        let none: [(zephium_core::blocker::BlockerSite, bool, Arc<str>); 0] = [];
        let none = zephium_core::blocker::PreparedBlockerSites::new(1, none);
        host.set_blocker_site_preferences(space, none.expect("no sites"));
    });
    browser.open(id, Partition::Persistent(space), &format!("{site}/next"));
    browser.show(id, true);
    let tab = Tab(browser, id, space);
    tab.js(&format!("setTimeout(()=>location.href='{site}/acts',50);1"));
    ready(&tab, "Acts / one");
    // A page is hidden as its next document commits, until the shell shows it.
    browser.show(id, true);
    (id, space)
}

#[track_caller]
fn ready(tab: &Tab<'_>, title: &str) {
    tab.0.until(
        || match tab.0.ask(tab.1, tab.2, PageAgentOp::State) {
            Ok(PageAgentReply::Value(state)) => {
                state["ready_state"] == "complete" && state["title"] == title
            }
            _ => false,
        },
        20,
    );
}

fn read(offset: usize, max_chars: usize, find: Option<&str>) -> PageAgentOp {
    PageAgentOp::Text {
        selector: None,
        max_chars,
        article: false,
        offset,
        find: find.map(Into::into),
    }
}

fn finish(browser: Browser, window: Host, root: &std::path::Path, checks: &Checks) {
    let clean = browser.close();
    drop(window);
    let _ = std::fs::remove_dir_all(root);
    assert!(
        checks.0.borrow().is_empty(),
        "wrong: {:?}",
        checks.0.borrow()
    );
    assert!(clean, "the engine closes cleanly");
}

/// Reading on, changes, frames of other sites, media and PDF.
#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_page_agent_reading_probe() {
    let (browser, window, root) = launch();
    let checks = Checks::default();
    let (port, beside) = (answer(Arc::default()), answer(Arc::default()));
    let site = format!("http://127.0.0.1:{port}");
    let (id, space) = begin(&browser, &site);
    let tab = Tab(&browser, id, space);
    let ask = |op: PageAgentOp| browser.ask(id, space, op);

    // Sound. The page may not begin it aloud by itself.
    let media = |action| tab.value(PageAgentOp::Media { action });
    browser.until(|| tab.js("song.duration>0") == true, 10);
    let status = media(AgentMedia::Status);
    checks.see(
        "status",
        status["media"].as_str().unwrap().contains("paused"),
        &status,
    );
    let refused = media(AgentMedia::Play);
    checks.see(
        "play before a click",
        refused["took"] == false && refused["refused"] == "autoplay",
        &refused,
    );
    let clicked = tab.click(css("#idle"));
    checks.see("a real click", clicked["via"] == "pointer", &clicked);
    for (action, wanted) in [
        (AgentMedia::Mute, "muted"),
        (AgentMedia::Play, "playing"),
        (AgentMedia::Volume(30), "volume 30%"),
        (AgentMedia::Pause, "paused"),
        (AgentMedia::Unmute, "paused"),
    ] {
        let told = media(action);
        let line = told["media"].as_str().unwrap();
        checks.see(
            "media",
            told["took"] == true && line.contains(wanted),
            &told,
        );
    }

    // Frames: one of another site, in a process of its own, and one of another
    // origin on the same site.
    tab.js(&format!(
        "other.src='http://localhost:{port}/inner';near.src='http://127.0.0.1:{beside}/inner';1"
    ));
    // Windows tries `localhost` by its other address first.
    browser.until(
        || tab.js("[other,near].every(f=>!f.contentDocument)") == true,
        15,
    );
    browser.wait(300);
    let started = Instant::now();
    let text = tab.value(read(0, 20_000, None));
    let body = text["text"].as_str().unwrap().to_owned();
    println!("{:?}\n{body}", started.elapsed());
    for host in [format!("localhost:{port}"), format!("127.0.0.1:{beside}")] {
        let part = format!("[In the frame from {host}]\n\nWords within the frame");
        checks.see("a frame", body.contains(&part), &host);
    }
    checks.see("no stale words", !body.contains("cannot be read"), "");
    let found = tab.value(read(0, 300, Some("WORDS within")));
    checks.see("found in a frame", found["matches"] == 2, &found);

    // Read on from where it stopped.
    tab.js("{const p=document.createElement('p');p.id='long';p.textContent=Array.from({length:4000},(_,i)=>'kata'+i).join(' ');document.body.prepend(p)}1");
    let (mut offset, mut parts, mut turns) = (0, String::new(), 0);
    loop {
        let part = tab.value(read(offset, 9_000, None));
        parts.push_str(part["text"].as_str().unwrap());
        turns += 1;
        match part["next_offset"].as_u64() {
            Some(next) if turns < 20 => offset = next as usize,
            _ => break,
        }
    }
    let every = (0..4000).all(|at| parts.contains(&format!("kata{at}")));
    checks.see("read on", every && parts.contains("Far end"), turns);
    let found = tab.value(read(0, 400, Some("kata3999")));
    let near = found["text"].as_str().unwrap();
    checks.see(
        "found",
        found["matches"] == 1 && near.contains("kata3999"),
        near.len(),
    );
    let none = tab.value(read(0, 400, Some("nowhere")));
    checks.see(
        "not found",
        none["matches"] == 0 && none["text"] == "",
        &none,
    );
    tab.js("document.getElementById('long').remove()");

    // What an act changed, on screen and off.
    let look = |changes_only| PageAgentOp::Snapshot {
        interactive_only: false,
        max_chars: 9_000,
        session: 7,
        changes_only,
    };
    let first = tab.value(look(true));
    checks.see("a first look is whole", first["changes_only"] == false, "");
    for (shown, item) in [(true, "1 item"), (false, "2 items")] {
        browser.show(id, shown);
        if !shown {
            tab.js("add.setAttribute('onclick',\"setTimeout(()=>{count.textContent='2 items'},300)\");1");
        }
        tab.value(PageAgentOp::Mark);
        tab.click(css("#add"));
        let started = Instant::now();
        let changes = tab.value(PageAgentOp::Changes { max_chars: 1_500 });
        let told = changes["text"].as_str().unwrap();
        checks.see(
            "an act's changes",
            told.contains(&format!("~ text \"{item}\"")) && changes["compared"] == true,
            format!("{:?} {told}", started.elapsed()),
        );
        if shown {
            tab.click(named(&changes, "Pay"));
        }
        tab.value(PageAgentOp::Mark);
        tab.click(css("#idle"));
        let nothing = tab.value(PageAgentOp::Changes { max_chars: 1_500 });
        checks.see("nothing changed", nothing["changed"] == 0, &nothing);
    }
    let since = tab.value(look(true));
    let told = since["text"].as_str().unwrap();
    checks.see(
        "since the last look",
        since["changes_only"] == true && told.contains("2 items") && told.contains("+ [e"),
        told,
    );
    checks.see(
        "no mark, no changes",
        matches!(
            ask(PageAgentOp::Changes { max_chars: 9 }),
            Err(PageAgentFailure::Stale)
        ),
        "",
    );
    browser.show(id, true);

    // PDFs, of a page on screen and of one that is not.
    let folder = root.join("paper");
    std::fs::create_dir_all(&folder).unwrap();
    let paper = || PageAgentOp::SavePdf {
        folder: folder.clone(),
    };
    for (shown, name) in [(true, "Acts - one.pdf"), (false, "Acts - one (2).pdf")] {
        browser.show(id, shown);
        browser.stall.set(Duration::ZERO);
        let told = whole(ask(paper()));
        let bytes = std::fs::read(folder.join(name)).unwrap_or_default();
        checks.see(
            "a pdf",
            told.contains(name) && bytes.starts_with(b"%PDF") && bytes.len() > 1_000,
            format!(
                "{told}, {} bytes, stall {:?}",
                bytes.len(),
                browser.stall.get()
            ),
        );
    }
    let nowhere = whole(ask(PageAgentOp::SavePdf {
        folder: root.join("gone"),
    }));
    checks.see(
        "no folder",
        nowhere.contains("could not be written"),
        nowhere,
    );
    finish(browser, window, &root, &checks);
}

/// Dialogs, drags and files.
#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_page_agent_acting_probe() {
    let (browser, window, root) = launch();
    let checks = Checks::default();
    let site = format!("http://127.0.0.1:{}", answer(Arc::default()));
    let (id, space) = begin(&browser, &site);
    let tab = Tab(&browser, id, space);
    let ask = |op: PageAgentOp| browser.ask(id, space, op);
    let reply = |accept, text: Option<&str>| {
        whole(ask(PageAgentOp::Dialog {
            accept,
            text: text.map(Into::into),
        }))
    };

    // Dragging a part of the page, and a knob that follows the pointer.
    let drag = |from: &str, to: &str| {
        whole(ask(PageAgentOp::Drag {
            from: css(from),
            to: css(to),
        }))
    };
    for (shown, via, trusted) in [(true, "pointer", true), (false, "script", false)] {
        browser.show(id, shown);
        tab.seen();
        let told = drag("#card", "#bin");
        browser.wait(200);
        let seen = tab.seen().to_string();
        let wanted = format!("[\"start:{trusted}\",\"drop:card 7:{trusted}\",\"end\"]");
        checks.see(
            "a card",
            told.contains(via) && seen == wanted,
            format!("{told} {seen}"),
        );
        tab.js("knob.style.left='0';1");
        let told = drag("#knob", "#rail");
        let seen = tab.seen().to_string();
        let left = tab.js("knob.offsetLeft");
        checks.see(
            "a knob",
            told.contains(via)
                && seen == format!("[\"down:{trusted}\",\"up\"]")
                && left.as_i64().is_some_and(|left| (170..200).contains(&left)),
            format!("{told} {seen} {left}"),
        );
    }
    browser.show(id, true);
    let told = drag("#card", "#idle");
    checks.see(
        "no drop there",
        told.contains("pointer") || told.contains("refused"),
        told,
    );
    let told = drag("#card", "#far");
    checks.see("too far for a pointer", told.contains("refused"), told);
    // Two parts taller than the view, under something over all of it.
    tab.js(
        "{const all=document.createElement('div');all.id='tall';all.innerHTML='<div id=one draggable=true style=\"position:absolute;left:0;top:0;width:200px;height:1500px\">One</div>\
         <div id=two style=\"position:absolute;left:300px;top:0;width:200px;height:1500px\">Two</div><div id=shade style=\"position:fixed;inset:0\"></div>';\
         all.addEventListener('dragstart',()=>seen.push('tall'));document.body.append(all)}1",
    );
    tab.seen();
    let told = drag("#one", "#two");
    let seen = tab.seen();
    checks.see(
        "under a shade",
        told == "covered by div#shade" && seen == serde_json::json!([]),
        format!("{told} {seen}"),
    );
    tab.js("tall.remove();scrollTo(0,0);1");
    let clicked = tab.click(css("#idle"));
    checks.see("the button is up", clicked["via"] == "pointer", &clicked);

    // Files, which the person was asked about for one site.
    let paths: Vec<_> = ["a.txt", "b.txt"].map(|name| root.join(name)).to_vec();
    for path in &paths {
        std::fs::write(path, "four").unwrap();
    }
    let give = |to: &str, paths: &[std::path::PathBuf], site: &str| {
        whole(ask(PageAgentOp::SetFiles {
            target: css(to),
            paths: paths.to_vec(),
            site: site.into(),
        }))
    };
    tab.seen();
    let told = give("#many", &paths, "127.0.0.1");
    let seen = tab.seen().to_string();
    checks.see(
        "two files",
        told.contains("\"files\":2") && seen == "[\"files:a.txt=4,b.txt=4:true\"]",
        format!("{told} {seen}"),
    );
    let told = give("#pick", &paths[..1], "127.0.0.1");
    checks.see("by its label", told.contains("\"files\":1"), told);
    let told = give("#single", &paths, "127.0.0.1");
    checks.see("one only", told.contains("one file only"), told);
    let told = give("#idle", &paths, "127.0.0.1");
    checks.see("no field", told.contains("no file field"), told);
    tab.seen();
    let told = give("#many", &paths, "bank.test");
    checks.see(
        "another site",
        told == "Navigated" && tab.seen() == serde_json::json!([]),
        told,
    );

    // Dialogs an act opened, on screen and off.
    let asked = || tab.js("asked.splice(0)").to_string();
    checks.see("none open", reply(true, None) == "NoDialog", "");
    for shown in [true, false] {
        browser.show(id, shown);
        let started = Instant::now();
        let told = whole(ask(click(css("#ask"))));
        checks.see(
            "opened",
            told.contains("\"kind\":\"confirm\"") && told.contains("Delete budi?"),
            format!("{:?} {told}", started.elapsed()),
        );
        let held = whole(ask(PageAgentOp::State));
        checks.see(
            "others say so",
            held == "open: confirm Delete budi? true",
            held,
        );
        checks.see("answered", reply(true, None).contains("true"), "");
        browser.wait(200);
        checks.see("accepted", asked() == "[true]", "");
        ask(click(css("#ask"))).unwrap();
        reply(false, None);
        browser.wait(200);
        checks.see("dismissed", asked() == "[false]", "");
        for (text, wanted) in [(Some("Citra"), "[\"Citra\"]"), (None, "[\"Ani\"]")] {
            ask(click(css("#name"))).unwrap();
            reply(true, text);
            browser.wait(200);
            let now = asked();
            checks.see("a prompt", now == wanted, now);
        }
        let told = whole(ask(PageAgentOp::Evaluate {
            expression: "alert('hi');5".into(),
        }));
        checks.see("from a script", told.contains("\"kind\":\"alert\""), told);
        reply(true, None);
        browser.wait(200);
    }
    browser.show(id, true);

    // One that comes when no act is under way is the person's to answer.
    let main = |method: &'static str, parameters: Value| {
        browser.host(move |host| {
            let core = host.views[&id].view.webview();
            assert!(call(&core, method, parameters, |_| {}));
        });
    };
    main("Page.enable", serde_json::json!({}));
    ask(click(css("#late"))).unwrap();
    browser.wait(1_600);
    let held = whole(ask(PageAgentOp::State));
    checks.see("late", held == "open: confirm Late? false", held);
    let told = reply(true, None);
    checks.see(
        "not for an agent",
        told == "open: confirm Late? false",
        told,
    );
    // As the person's own answer does, this comes from beside the agent.
    main(
        "Page.handleJavaScriptDialog",
        serde_json::json!({ "accept": false }),
    );
    browser.wait(400);
    let now = asked();
    checks.see("the person said no", now == "[false]", now);

    main("Page.disable", serde_json::json!({}));

    // Leaving a page that asks first.
    tab.js("onbeforeunload=e=>{e.preventDefault();return 'x'};1");
    let told = whole(ask(click(css("#leave"))));
    checks.see("asks before leaving", told.contains("beforeunload"), &told);
    if told.contains("beforeunload") {
        let told = reply(true, None);
        checks.see("may leave", told.contains("answered"), told);
        ready(&tab, "Second");
    }
    // Closed with a dialog open.
    tab.js("document.body.innerHTML='<button id=b onclick=alert(1)>B</button>';1");
    let told = whole(ask(click(css("#b"))));
    checks.see("one more", told.contains("alert"), told);
    browser.host(move |host| host.close(id));
    browser.wait(300);
    finish(browser, window, &root, &checks);
}

/// The record of requests, and that the browser goes on as without it.
#[test]
#[ignore = "requires an interactive Windows desktop and installed WebView2"]
fn native_windows_page_agent_network_probe() {
    let (browser, window, root) = launch();
    let checks = Checks::default();
    let heard = Arc::new(Mutex::new(Vec::new()));
    let port = answer(heard.clone());
    let site = format!("http://127.0.0.1:{port}");
    let (id, space) = begin(&browser, &site);
    let tab = Tab(&browser, id, space);
    let ask = |action| browser.ask(id, space, PageAgentOp::Network { action });
    let list = |only_failed| {
        whole(ask(AgentNetwork::List {
            limit: 50,
            only_failed,
        }))
    };
    let count = |what: &str| {
        let heard = heard.lock().unwrap();
        heard.iter().filter(|line| line.contains(what)).count()
    };
    let get = |path: &str| {
        tab.js(&format!(
            "fetch('{path}').then(r=>r.text()).catch(()=>'blocked')"
        ))
    };

    checks.see(
        "nothing yet",
        list(false).contains("Nothing is recorded"),
        "",
    );
    // Without a record: cookies, cache and blocker as they are.
    get("/api/me");
    get("/kept");
    get("/kept");
    checks.see("cached before", count("/kept") == 1, count("/kept"));
    let ads = get("/ads.js");
    checks.see("blocked before", count("/ads") == 0, &ads);

    let told = whole(ask(AgentNetwork::Start));
    checks.see("started", told.contains("\"recording\":true"), told);
    get("/api/me?token=hush&page=2");
    tab.js("fetch('/api/bad',{method:'POST',headers:{'Content-Type':'application/json','X-Csrf-Token':'hush'},body:JSON.stringify({user:'budi',password:'hush'})}).then(r=>r.text())");
    get("/go");
    get("/kept");
    let still = get("/ads.js");
    browser.wait(300);
    checks.see("still blocked", count("/ads") == 0 && still == ads, still);
    checks.see("still cached", count("/kept") == 1, count("/kept"));
    checks.see(
        "cookies still go along",
        count("/api/me?token") == 1 && count("sid=hush") >= 3,
        count("sid=hush"),
    );
    let all = list(false);
    println!("{all}");
    checks.see(
        "all told, no secret",
        !all.contains("hush")
            && all.contains("/api/me?token=<hidden>&page=2")
            && all.contains("302"),
        "",
    );
    let all: Value = serde_json::from_str(&all).unwrap();
    let entries = all["entries"].as_array().unwrap();
    checks.see(
        "from the cache",
        entries
            .iter()
            .any(|one| one["cached"] == true && one["url"].as_str().unwrap().ends_with("/kept")),
        "",
    );
    let failed = list(true);
    checks.see(
        "failed only",
        failed.contains("500") && !failed.contains("/api/me"),
        failed,
    );
    for (path, wanted) in [("/api/me", "Budi"), ("/api/bad", "no stock")] {
        let entry = entries
            .iter()
            .find(|one| one["url"].as_str().unwrap().contains(path));
        let id = entry.unwrap()["id"].as_u64().unwrap() as u32;
        let detail = whole(ask(AgentNetwork::Detail { id }));
        checks.see(
            "detail",
            detail.contains(wanted) && !detail.contains("hush"),
            detail,
        );
    }
    checks.see(
        "no such one",
        whole(ask(AgentNetwork::Detail { id: 999 })) == "NotFound",
        "",
    );

    // It goes on over a reload, and ends where the site does.
    tab.js("window.old=1;setTimeout(()=>location.reload(),50);1");
    browser.until(
        || {
            let old = PageAgentOp::Evaluate {
                expression: "typeof old".into(),
            };
            whole(browser.ask(id, space, old)) == "\"undefined\""
        },
        15,
    );
    ready(&tab, "Acts / one");
    let told = list(false);
    checks.see(
        "over a reload",
        told.contains("/acts") && told.contains("\"recording\":true"),
        told.len(),
    );
    tab.js(&format!(
        "setTimeout(()=>location.href='http://localhost:{port}/next?away=1',50);1"
    ));
    browser.wait(600);
    ready(&tab, "Second");
    get("/api/me?later=1");
    let told = list(false);
    checks.see(
        "ends with the site",
        told.contains("\"recording\":false")
            && !told.contains("localhost")
            && !told.contains("away"),
        told.len(),
    );
    let told = whole(ask(AgentNetwork::Stop));
    checks.see(
        "stopped",
        told.contains("false") && list(false).contains("Nothing"),
        told,
    );
    get("/kept?after");
    get("/kept?after");
    checks.see(
        "cached after",
        count("/kept?after") == 1,
        count("/kept?after"),
    );

    // Closed while it is recorded.
    whole(ask(AgentNetwork::Start));
    browser.host(move |host| host.close(id));
    browser.wait(300);
    finish(browser, window, &root, &checks);
}
