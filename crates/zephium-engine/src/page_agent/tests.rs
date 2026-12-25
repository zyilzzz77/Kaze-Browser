use super::*;

fn press(pressed: &str) -> KeyPress {
    key_press(pressed).unwrap_or_else(|_| panic!("{pressed} is a key"))
}

#[test]
fn a_key_is_pressed_as_a_keyboard_would() {
    let events = press("a").events();
    assert_eq!(
        events[0],
        json!({"type": "keyDown", "key": "a", "code": "KeyA", "modifiers": 0,
            "windowsVirtualKeyCode": 65, "text": "a"})
    );
    assert_eq!(events[1]["type"], "keyUp");
    assert!(events[1].get("text").is_none());
    for (pressed, key, code, modifiers, text) in [
        ("A", "A", "KeyA", SHIFT, Some("A")),
        ("Shift+a", "A", "KeyA", SHIFT, Some("A")),
        ("Control+A", "a", "KeyA", CONTROL, None),
        ("ctrl+shift+k", "K", "KeyK", CONTROL | SHIFT, None),
        ("?", "?", "Slash", SHIFT, Some("?")),
        ("7", "7", "Digit7", 0, Some("7")),
        ("+", "+", "Equal", SHIFT, Some("+")),
        ("Control++", "+", "Equal", CONTROL | SHIFT, None),
        ("Return", "Enter", "Enter", 0, Some("\r")),
        ("Shift+Tab", "Tab", "Tab", SHIFT, None),
        (" ", " ", "Space", 0, Some(" ")),
        ("space", " ", "Space", 0, Some(" ")),
        ("Down", "ArrowDown", "ArrowDown", 0, None),
        ("F5", "F5", "F5", 0, None),
        ("Alt+Left", "ArrowLeft", "ArrowLeft", ALT, None),
    ] {
        let press = press(pressed);
        assert_eq!(
            (
                press.key.as_str(),
                press.code.as_str(),
                press.modifiers,
                press.text.as_deref()
            ),
            (key, code, modifiers, text),
            "{pressed}"
        );
    }
}

#[test]
fn no_key_is_made_up_and_none_reaches_the_clipboard() {
    let long = "a".repeat(65);
    for refused in [
        "",
        "+a",
        "a+b",
        "Hyper+a",
        "Enterr",
        "é",
        "ab",
        "Control+",
        "Control+Hyper+A",
        &long,
        "Control+V",
        "ctrl+shift+v",
        "Meta+v",
        "Control+C",
        "Control+x",
        "Shift+Insert",
        "Control+Insert",
        "Shift+Delete",
    ] {
        assert_eq!(
            key_press(refused),
            Err(PageAgentFailure::BadKey),
            "{refused}"
        );
    }
    // The letters themselves, and Delete alone, are only keys.
    for kept in ["v", "Shift+V", "c", "Delete", "Insert"] {
        assert!(key_press(kept).is_ok(), "{kept}");
    }
}

#[test]
fn an_agent_sees_the_web_and_never_the_browser() {
    let sees = |address: &str| agent_may_see(&url::Url::parse(address).unwrap());
    for page in [
        "https://example.com/",
        "http://localhost:5173/",
        "http://127.0.0.1:8080/app",
        "http://app.localhost/",
    ] {
        assert!(sees(page), "{page}");
    }
    for own in [
        "http://tauri.localhost/browser.html",
        "http://TAURI.localhost./",
        "http://ipc.localhost/",
        "http://zephium-media.localhost/a",
        "http://zephium-preview.localhost/",
        "about:blank",
        "file:///C:/a.txt",
        "chrome-extension://abcdefghijklmnopabcdefghijklmnop/a.html",
        "data:text/html,a",
    ] {
        assert!(!sees(own), "{own}");
    }
    assert_eq!(
        told_url("https://me:hush@example.com/a?b#c").as_deref(),
        Some("https://example.com/a?b#c")
    );
    assert_eq!(told_url("http://tauri.localhost/"), None);
    assert_eq!(told_url("not an address"), None);
}

#[test]
fn a_target_is_a_ref_or_a_selector_and_nothing_else() {
    for (name, number) in [("e12", 12), ("[e3]", 3), (" e1 ", 1)] {
        assert_eq!(
            target(&AgentTarget::Ref(name.into())),
            Ok(json!({ "ref": number }))
        );
    }
    for name in [
        "",
        "e",
        "12",
        "e-1",
        "e1);x(",
        "e99999999999",
        "ref=e1",
        "e+1",
    ] {
        assert_eq!(
            target(&AgentTarget::Ref(name.into())),
            Err(PageAgentFailure::NotFound),
            "{name}"
        );
    }
    let css = |selector: &str| target(&AgentTarget::Selector(selector.into()));
    assert_eq!(css("#a > b"), Ok(json!({ "selector": "#a > b" })));
    assert_eq!(css("  "), Err(PageAgentFailure::BadSelector));
    assert_eq!(css(&"a".repeat(2_001)), Err(PageAgentFailure::BadSelector));
    assert!(writable(&"é".repeat(20_000)).is_ok());
    assert!(writable(&"é".repeat(20_001)).is_err());
}

#[test]
fn what_an_agent_wrote_is_handed_to_the_script_as_data() {
    let written = "\"); alert(1); (\"\u{2028}`${x}`";
    let call = tool(7, "put", &json!({ "text": written }));
    let arguments = call.rsplit_once(").put(").unwrap().1;
    let arguments = arguments.strip_suffix(')').unwrap();
    let told: Value = serde_json::from_str(arguments).unwrap();
    assert_eq!(told["text"], written);
    assert!(
        call.contains("\n)(7)})"),
        "the number is the script's own argument"
    );
}

#[test]
fn the_script_s_refusals_are_told_apart() {
    for (fail, failure) in [
        ("stale", PageAgentFailure::Stale),
        ("not-found", PageAgentFailure::NotFound),
        ("disabled", PageAgentFailure::Disabled),
        ("bad-selector", PageAgentFailure::BadSelector),
        ("navigated", PageAgentFailure::Navigated),
    ] {
        assert_eq!(told(Some(json!({ "fail": fail }))), Err(failure));
    }
    let long = "x".repeat(900);
    let Err(PageAgentFailure::Covered(by)) = told(Some(json!({ "fail": "covered", "by": long })))
    else {
        panic!("covered");
    };
    assert_eq!(by.chars().count(), 161);
    for nothing in [None, Some(Value::Null), Some(json!("text"))] {
        assert!(matches!(told(nothing), Err(PageAgentFailure::Script(_))));
    }
    assert_eq!(told(Some(json!({"ok": true}))), Ok(json!({"ok": true})));
}

#[test]
fn an_evaluated_value_is_whole_or_refused() {
    let value = |result: Value| evaluated(&json!({ "result": result }));
    assert_eq!(value(json!({"value": {"a": [1]}})), Ok(json!({"a": [1]})));
    assert_eq!(value(json!({"type": "undefined"})), Ok(Value::Null));
    assert_eq!(
        value(json!({"type": "bigint", "unserializableValue": "10n"})),
        Ok(json!("10n"))
    );
    assert!(value(json!({"value": "x".repeat(MAX_VALUE_BYTES)})).is_err());
    let thrown = json!({"result": {"value": 1}, "exceptionDetails": {"text": "Uncaught",
        "exception": {"description": format!("Error: {}", "é".repeat(5_000))}}});
    let Err(PageAgentFailure::Script(said)) = evaluated(&thrown) else {
        panic!("thrown");
    };
    assert!(said.starts_with("Error: é") && said.chars().count() == MAX_SAID_CHARS + 1);
    let thrown = json!({"exceptionDetails": {"exception": {"value": "plain"}}});
    assert_eq!(
        evaluated(&thrown),
        Err(PageAgentFailure::Script("\"plain\"".into()))
    );
}

fn logged(at: f64, text: &str) -> Value {
    json!({"type": "warning", "timestamp": at,
        "args": [{"type": "string", "value": text}, {"type": "number", "value": 7},
            {"type": "object", "description": "Object"}],
        "stackTrace": {"callFrames": [{"lineNumber": 4, "url": "https://a.test/x.js?key=hush#f"}]}})
}

#[test]
fn the_console_is_read_in_order_and_without_what_addresses_carry() {
    let mut read = ConsoleRead::new(10);
    read.note("Runtime.consoleAPICalled", &logged(30.0, "third"));
    read.note(
        "Log.entryAdded",
        &json!({"entry": {"level": "error", "text": "Failed", "timestamp": 10.0,
            "url": "https://me:pw@a.test/file?token=hush"}}),
    );
    read.note(
        "Runtime.exceptionThrown",
        &json!({"timestamp": 20.0, "exceptionDetails": {"text": "Uncaught", "lineNumber": 0,
            "url": "https://a.test/y.js", "exception": {"description": "Error: b"}}}),
    );
    for broken in [
        json!({}),
        json!({"args": 1}),
        json!({"entry": {}}),
        json!([]),
    ] {
        for event in CONSOLE_EVENTS {
            read.note(event, &broken);
        }
    }
    read.note("Runtime.other", &logged(1.0, "no"));
    assert_eq!(
        read.into_value(),
        json!({"dropped": 0, "entries": [
            {"level": "error", "text": "Failed", "at_ms": 10, "source": "https://a.test/file"},
            {"level": "error", "text": "Error: b", "at_ms": 20, "source": "https://a.test/y.js:1"},
            {"level": "warn", "text": "third 7 Object", "at_ms": 30, "source": "https://a.test/x.js:5"},
        ]})
    );
}

#[test]
fn an_endless_console_keeps_its_newest_and_says_what_it_left_out() {
    let mut read = ConsoleRead::new(3);
    for at in 0..1_000 {
        read.note("Runtime.consoleAPICalled", &logged(f64::from(at), "x"));
        assert!(read.entries.len() <= 9);
    }
    let read = read.into_value();
    let at: Vec<_> = read["entries"]
        .as_array()
        .unwrap()
        .iter()
        .map(|one| one["at_ms"].clone())
        .collect();
    assert_eq!(at, [997, 998, 999]);
    assert_eq!(read["dropped"], 997);
    assert_eq!(ConsoleRead::new(usize::MAX).limit, MAX_CONSOLE);
    assert_eq!(ConsoleRead::new(0).limit, 1);
}

#[test]
fn nothing_an_agent_sent_or_saw_reaches_a_log() {
    let target = || AgentTarget::Selector("#hush".into());
    let said = [
        format!(
            "{:?}",
            PageAgentOp::Type {
                target: target(),
                text: "hush".into(),
                clear: true,
                submit: false
            }
        ),
        format!(
            "{:?}",
            PageAgentOp::Evaluate {
                expression: "hush".into()
            }
        ),
        format!("{:?}", PageAgentReply::Value(json!("hush"))),
        format!("{:?}", PageAgentFailure::Script("hush".into())),
        format!("{:?}", PageAgentFailure::Covered("hush".into())),
        format!(
            "{:?}",
            PageAgentFailure::OutOfView {
                next: None,
                link: Some("hush".into())
            }
        ),
        format!(
            "{:?}",
            PageAgentFailure::DialogOpen {
                kind: "alert".into(),
                message: "hush".into(),
                yours: true
            }
        ),
        format!(
            "{:?}",
            PageAgentOp::Dialog {
                accept: true,
                text: Some("hush".into())
            }
        ),
        format!(
            "{:?}",
            PageAgentOp::SetFiles {
                target: target(),
                paths: vec!["hush".into()],
                site: "hush".into()
            }
        ),
    ];
    assert_eq!(
        said,
        [
            "Type",
            "Evaluate",
            "Value",
            "Script",
            "Covered",
            "OutOfView",
            "DialogOpen",
            "Dialog",
            "SetFiles"
        ]
    );
}

#[test]
fn an_answer_is_heard_once_whatever_happens_to_it() {
    let heard = Arc::new(AtomicUsize::new(0));
    let hear = |expected: Result<PageAgentReply, PageAgentFailure>| {
        let heard = heard.clone();
        Answer::new(move |reply| {
            assert!(reply == expected);
            heard.fetch_add(1, Ordering::SeqCst);
        })
    };
    let value = Ok(PageAgentReply::Value(json!(1)));
    hear(value.clone()).give(value);
    drop(hear(Err(PageAgentFailure::Unavailable)));
    assert_eq!(heard.load(Ordering::SeqCst), 2);

    // Only so many at once, and each place is given back.
    let mut held: Vec<Answer> = (0..MAX_RUNNING).map(|_| Answer::new(|_| {})).collect();
    assert!(held.iter_mut().all(Answer::admit));
    assert!(held[0].admit(), "asked twice, it holds one place");
    let mut one_more = Answer::new(|_| {});
    assert!(!one_more.admit());
    drop(held.pop());
    assert!(one_more.admit());
    drop(one_more);
    drop(held);
    assert_eq!(RUNNING.load(Ordering::SeqCst), 0);
}

#[test]
fn a_dropped_ticket_ends_its_request() {
    let (ticket, watch) = PageAgentTicket::new();
    let same = watch.clone();
    assert!(!watch.cancelled());
    drop(ticket);
    assert!(watch.cancelled() && same.cancelled());
}

#[test]
fn a_picture_that_is_none_is_refused() {
    for broken in [&b""[..], b"GIF89a", b"\x89PNG\r\n\x1a\n"] {
        assert!(picture(broken.to_vec(), None).is_none());
    }
}

#[cfg(feature = "agentic-browser")]
#[test]
fn a_picture_is_brought_down_to_what_an_agent_can_use() {
    fn png(image: &image::RgbImage) -> Vec<u8> {
        let mut bytes = std::io::Cursor::new(Vec::new());
        image.write_to(&mut bytes, image::ImageFormat::Png).unwrap();
        bytes.into_inner()
    }
    let given = |image: &image::RgbImage| match picture(png(image), None) {
        Some(PageAgentReply::Image {
            mime,
            bytes,
            width,
            height,
        }) => (mime, bytes, width, height),
        _ => panic!("no picture"),
    };
    let small = image::RgbImage::from_pixel(400, 300, image::Rgb([9, 9, 9]));
    assert_eq!(given(&small), ("image/png", png(&small), 400, 300));
    let wide = image::RgbImage::from_pixel(1_960, 250, image::Rgb([9, 9, 9]));
    let (mime, _, width, height) = given(&wide);
    assert_eq!((mime, width, height), ("image/png", 1_568, 200));
    // Noise packs into no small PNG.
    let mut seed = 1_u32;
    let noise = image::RgbImage::from_fn(900, 700, |_, _| {
        seed = seed.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
        let [r, g, b, _] = seed.to_le_bytes();
        image::Rgb([r, g, b])
    });
    let (mime, bytes, width, height) = given(&noise);
    assert_eq!((mime, width, height), ("image/jpeg", 900, 700));
    assert!(bytes.len() <= MAX_IMAGE_BYTES);
    assert_eq!(
        image::guess_format(&bytes).unwrap(),
        image::ImageFormat::Jpeg
    );
}

#[cfg(feature = "agentic-browser")]
#[test]
fn a_picture_of_one_element_is_cut_from_the_whole() {
    let paint = image::Rgb([200, 30, 60]);
    // The element from 100,50 to 300,150 of a page of 400 by 200, drawn at
    // half as large again and at ten times its size.
    for scale in [1.5, 10.0] {
        let at = |place: f64| (place * scale) as u32;
        let page = image::RgbImage::from_fn(at(400.0), at(200.0), |x, y| {
            let on = (at(100.0)..at(300.0)).contains(&x) && (at(50.0)..at(150.0)).contains(&y);
            if on {
                paint
            } else {
                image::Rgb([255; 3])
            }
        });
        let mut png = std::io::Cursor::new(Vec::new());
        page.write_to(&mut png, image::ImageFormat::Png).unwrap();
        let part = json!({ "left": 0.25, "top": 0.25, "right": 0.75, "bottom": 0.75 });
        let cut = picture(png.into_inner(), Part::told(&part));
        let Some(PageAgentReply::Image {
            bytes,
            width,
            height,
            ..
        }) = cut
        else {
            panic!("no picture at {scale}");
        };
        let fits = f64::from(MAX_IMAGE_SIDE) / (200.0 * scale);
        let expected = |side: f64| (side * scale * fits.min(1.0)).round() as u32;
        assert_eq!((width, height), (expected(200.0), expected(100.0)));
        let cut = image::load_from_memory(&bytes).unwrap().into_rgb8();
        assert!(cut.pixels().all(|pixel| *pixel == paint), "{scale}");
    }
}

#[cfg(feature = "agentic-browser")]
#[test]
fn a_sliver_at_the_edge_is_still_a_picture() {
    let part = |left: f64, right: f64| {
        Part::told(&json!({ "left": left, "top": 0.0, "right": right, "bottom": 1.0 })).unwrap()
    };
    assert_eq!(part(0.9999, 1.0).pixels(100, 50), (99, 0, 1, 50));
    assert_eq!(part(0.0, 0.0001).pixels(100, 50), (0, 0, 1, 50));
    assert_eq!(part(0.0, 1.0).pixels(100, 50), (0, 0, 100, 50));
}

#[test]
fn a_part_lies_within_the_picture_or_is_none() {
    let told = |left: Value, right: Value| {
        Part::told(&json!({ "left": left, "top": 0, "right": right, "bottom": 1 }))
    };
    assert!(told(json!(0.1), json!(0.2)).is_some());
    for (left, right) in [
        (json!(-0.1), json!(0.5)),
        (json!(0.5), json!(1.1)),
        (json!(0.5), json!(0.5)),
        (json!(0.6), json!(0.5)),
        (Value::Null, json!(0.5)),
        (json!("0"), json!(0.5)),
    ] {
        assert_eq!(told(left, right), None);
    }
    assert_eq!(Part::told(&json!({})), None);
}

#[test]
fn links_are_told_without_what_an_agent_may_not_have() {
    let told = told_links(&json!({ "truncated": true, "links": [
        {"text": "Result", "url": "https://find.test/r?to=https%3A%2F%2Fa.test%2F&sig=1"},
        {"text": "Mine", "url": "https://me:hush@a.test/b#c"},
        {"text": "Own", "url": "http://tauri.localhost/browser.html"},
        {"text": "Script", "url": "javascript:go()"},
        {"text": 7, "url": "https://a.test/"},
        {"url": "https://a.test/"},
        "https://a.test/",
    ]}));
    assert_eq!(
        told,
        json!({ "truncated": true, "links": [
            {"text": "Result", "url": "https://find.test/r?to=https%3A%2F%2Fa.test%2F&sig=1"},
            {"text": "Mine", "url": "https://a.test/b#c"},
        ]})
    );
    assert_eq!(
        told_links(&json!({ "links": 1 })),
        json!({ "links": [], "truncated": false })
    );
    assert_eq!([0, 40, usize::MAX].map(link_limit), [1, 40, MAX_LINKS]);
}

#[test]
fn the_script_leaves_the_page_nothing_and_sends_nothing() {
    for never in [
        "fetch(",
        "XMLHttpRequest",
        "postMessage",
        "innerHTML",
        "eval(",
        "localStorage",
        "document.cookie",
        "setAttribute",
        "window.",
    ] {
        assert!(!SCRIPT.contains(never), "{never}");
    }
}

#[test]
fn the_script_reads_a_page_as_an_agent_needs_it() {
    let script =
        std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scripts/test-page-agent.mjs");
    let output = std::process::Command::new("node")
        .arg("--test")
        .arg(script)
        .output()
        .expect("Node runs the page script's tests");
    assert!(
        output.status.success(),
        "{}\n{}",
        String::from_utf8_lossy(&output.stdout),
        String::from_utf8_lossy(&output.stderr)
    );
}

#[test]
fn a_pdf_takes_a_free_name_and_never_another_file_s() {
    for (title, name) in [
        ("Orders", "Orders.pdf"),
        ("a/b\\c", "a-b-c.pdf"),
        ("..", "page.pdf"),
        ("", "page.pdf"),
        ("What? <now>", "What_ _now_.pdf"),
    ] {
        assert_eq!(pdf_name(title, 1), name);
    }
    for long in ["x".repeat(900), "\u{6587}".repeat(900)] {
        let name = pdf_name(&long, 12);
        assert!(name.ends_with(" (12).pdf") && name.len() <= 220, "{name}");
    }
    let folder = tempfile::tempdir().unwrap();
    std::fs::write(folder.path().join("Orders.pdf"), "own").unwrap();
    let (_file, path, name) = new_pdf(folder.path(), "Orders").unwrap();
    assert_eq!(name, "Orders (2).pdf");
    assert_eq!(path, folder.path().join(name));
    let own = std::fs::read(folder.path().join("Orders.pdf")).unwrap();
    assert_eq!(own, b"own");
    assert!(new_pdf(Path::new("relative"), "x").is_none());
    assert!(new_pdf(&folder.path().join("none"), "x").is_none());
}

#[test]
fn only_a_few_whole_paths_are_files_for_a_page() {
    let whole = std::env::temp_dir().join("a.txt");
    assert!(given_files(std::slice::from_ref(&whole)).is_ok());
    assert!(given_files(&vec![whole.clone(); MAX_FILES]).is_ok());
    for wrong in [
        vec![],
        vec![whole.clone(); MAX_FILES + 1],
        vec![whole, "a.txt".into()],
    ] {
        assert!(given_files(&wrong).is_err());
    }
}
