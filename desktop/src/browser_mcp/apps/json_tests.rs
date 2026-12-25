use super::json::{get, remove, set, Json};
use super::Unfit;

const PATH: [&str; 2] = ["mcpServers", "zephium"];

fn entry() -> Json {
    Json::Object(vec![
        ("command", Json::Text(r"C:\Zephium\zephium.exe".into())),
        (
            "args",
            Json::List(vec!["--mcp-stdio".into(), "cursor".into()]),
        ),
    ])
}

fn with_entry(text: &str) -> String {
    set(text, &PATH, &entry()).unwrap()
}

fn without_entry(text: &str) -> String {
    remove(text, &PATH).unwrap().unwrap()
}

#[test]
fn a_new_entry_looks_like_its_neighbours() {
    for (text, expected) in [
        (
            "{\n  \"mcpServers\": {\n    \"a\": { \"command\": \"x\" }\n  }\n}\n",
            "{\n  \"mcpServers\": {\n    \"a\": { \"command\": \"x\" },\n    \"zephium\": {\n      \"command\": \"C:\\\\Zephium\\\\zephium.exe\",\n      \"args\": [\"--mcp-stdio\", \"cursor\"]\n    }\n  }\n}\n",
        ),
        (
            "{\"mcpServers\":{\"a\":{\"command\":\"x\"}}}",
            "{\"mcpServers\":{\"a\":{\"command\":\"x\"},\"zephium\":{\"command\":\"C:\\\\Zephium\\\\zephium.exe\",\"args\":[\"--mcp-stdio\",\"cursor\"]}}}",
        ),
        (
            "",
            "{\n  \"mcpServers\": {\n    \"zephium\": {\n      \"command\": \"C:\\\\Zephium\\\\zephium.exe\",\n      \"args\": [\"--mcp-stdio\", \"cursor\"]\n    }\n  }\n}\n",
        ),
        (
            "{\r\n\t\"theme\": 1 // dark\r\n}",
            "{\r\n\t\"theme\": 1, // dark\r\n\t\"mcpServers\": {\r\n\t\t\"zephium\": {\r\n\t\t\t\"command\": \"C:\\\\Zephium\\\\zephium.exe\",\r\n\t\t\t\"args\": [\"--mcp-stdio\", \"cursor\"]\r\n\t\t}\r\n\t}\r\n}",
        ),
    ] {
        assert_eq!(with_entry(text), expected);
    }
}

#[test]
fn putting_it_in_and_taking_it_out_gives_the_same_bytes() {
    for text in [
        "{\n  \"mcpServers\": {\n    \"a\": { \"command\": \"x\" }\n  }\n}\n",
        "{\r\n  \"mcpServers\": {\r\n    \"a\": { \"command\": \"x\" }\r\n  }\r\n}\r\n",
        "\u{feff}{\n\t\"mcpServers\": {\n\t\t\"a\": 1\n\t},\n\t\"z\": [1, 2,]\n}",
        "{\"mcpServers\":{\"a\":{}}}",
        "{ \"mcpServers\": { \"a\": {} } }",
        "{\"mcpServers\":{}}",
        "{\"mcpServers\":{\"a\":1,}}",
        "{ \"mcpServers\": { \"a\": 1, }, }\n",
        "{\n  \"mcpServers\": {}\n}",
        "{\n  \"mcpServers\": {\n    \"a\": 1,\n  },\n}\n",
        "{\n  // servers\n  \"mcpServers\": {\n    \"a\": 1 // one, \"two\" }\n    // \"b\": 2\n  } /* end */\n}\n",
        "{\n  \"mcpServers\": {\n    \"a\": 1, // one\n    /* last\n       words */\n  }\n}\n",
        "{\n  \"mcpServers\": {\n    \"a\": 1 /* x */ , /* y */\n  }\n}\n",
        "{\n  \"mcpServers\": {\n    \"a\": 1   \n  }\n}\n",
        "{\n  \"mcpServers\": {\n    \"a\": 1 }\n}\n",
        "{\n  \"mcpServers\": { // none yet\n  }\n}\n",
        "{\n  \"mcpServers\": {\n    // none yet\n  }\n}\n",
        "{\n  \"mcpServers\": { /* none yet */ }\n}\n",
        "{\n  \"mcpServers\": { \"a\": 1, /* two\n lines */ \"b\": 2 }\n}\n",
        "{\n\"mcpServers\": {\n\"a\": 1\n}\n}\n",
        "{\"a\":\"\u{e9}\u{1f600}\\\"}{\",\n \"mcpServers\" : {\"x\":\"//not a comment\"}}",
    ] {
        let changed = with_entry(text);
        assert!(get(&changed, &PATH).unwrap().is_some(), "{text}");
        assert_eq!(without_entry(&changed), text, "through {changed}");
    }
}

#[test]
fn a_parent_made_for_it_may_stay_and_be_empty() {
    for (text, left) in [
        ("", "{\n  \"mcpServers\": {}\n}\n"),
        ("\u{feff} \r\n", "\u{feff}{\n  \"mcpServers\": {}\n}\n"),
        ("{}", "{\n  \"mcpServers\": {}\n}"),
        ("{\"a\":1}", "{\"a\":1,\"mcpServers\":{}}"),
        (
            "{\n    // mine\n    \"a\": 1\n}",
            "{\n    // mine\n    \"a\": 1,\n    \"mcpServers\": {}\n}",
        ),
    ] {
        assert_eq!(without_entry(&with_entry(text)), left);
    }
}

#[test]
fn it_is_found_and_taken_out_wherever_it_stands() {
    for (text, left) in [
        (
            "{\"mcpServers\":{\"zephium\":{},\"b\":2}}",
            "{\"mcpServers\":{\"b\":2}}",
        ),
        (
            "{\n \"mcpServers\": {\n  \"zephium\": {}, // ours\n  \"b\": 2\n }\n}",
            "{\n \"mcpServers\": { // ours\n  \"b\": 2\n }\n}",
        ),
        (
            "{\n \"mcpServers\": {\n  \"a\": 1,\n  \"zephium\": null,\n  \"b\": 2\n }\n}",
            "{\n \"mcpServers\": {\n  \"a\": 1,\n  \"b\": 2\n }\n}",
        ),
        (
            "{\"mcpServers\":{\"\\u007aephium\":1}}",
            "{\"mcpServers\":{}}",
        ),
        // The line before must not swallow what is left of ours.
        (
            "{\"mcpServers\":{\n \"a\":1, // x\n \"zephium\":1 }}",
            "{\"mcpServers\":{\n \"a\":1 // x\n }}",
        ),
    ] {
        assert_eq!(without_entry(text), left);
    }
    for text in ["", "{}", "{\"mcpServers\":{\"a\":1}}", "{\"zephium\":1}"] {
        assert_eq!(remove(text, &PATH), Ok(None));
        assert_eq!(get(text, &PATH), Ok(None));
    }
}

#[test]
fn an_entry_that_is_there_is_replaced_in_its_place() {
    let text = "{\n  \"mcpServers\": {\n    \"zephium\": { \"url\": \"x\" }, // by hand\n    \"b\": 2\n  }\n}";
    let changed = with_entry(text);
    assert!(changed.ends_with("    }, // by hand\n    \"b\": 2\n  }\n}"));
    assert!(!changed.contains("url"));
    let changed = set(
        text,
        &["mcpServers", "zephium", "command"],
        &Json::Text("y".into()),
    )
    .unwrap();
    assert!(changed.contains("{ \"url\": \"x\", \"command\": \"y\" }, // by hand"));
}

#[test]
fn what_cannot_be_kept_whole_is_refused() {
    let deep = |levels: usize| format!("{{\"a\":{}{}}}", "[".repeat(levels), "]".repeat(levels));
    assert!(set(&deep(63), &PATH, &entry()).is_ok());
    for text in [
        "{",
        "}",
        "[]",
        "5",
        "null",
        "\"a\"",
        "{} {}",
        "{,}",
        "{\"a\":[,]}",
        "{\"a\":1,,}",
        "{\"a\" 1}",
        "{\"a\":}",
        "{\"a\":,}",
        "{a:1}",
        "{'a':1}",
        "{\"a\":1 /* open",
        "{\"a\":\"open}",
        "{\"a\":\"\\",
        "/",
        "// only a remark",
        "{\"mcpServers\":[]}",
        "{\"mcpServers\":null}",
        "{\"mcpServers\":{},\"mcpServers\":{}}",
        "{\"mcpServers\":{},\"mcp\\u0053ervers\":{}}",
        "{\"mcpServers\":{\"zephium\":1,\"zephium\":2}}",
        &deep(64),
        &deep(200_000),
    ] {
        assert!(
            matches!(set(text, &PATH, &entry()), Err(Unfit)),
            "{text:.60}"
        );
        assert_eq!(get(text, &PATH), Err(Unfit), "{text:.60}");
        assert_eq!(remove(text, &PATH), Err(Unfit), "{text:.60}");
    }
}

/// Every mix of layouts there is, and then the same texts damaged. A damaged
/// one may be refused, but never lose anything or bring the process down.
#[test]
fn any_layout_comes_back_and_damage_is_harmless() {
    let lines = [
        "",
        " ",
        "\n",
        "\r\n",
        "\n\t",
        "\n    ",
        " // }\",\n  ",
        " /* { */ ",
    ];
    let servers = [
        "",
        "\"a\":1",
        "\"a\": {\"b\": [1, 2]}",
        "\"a\":1,\"b\":\"\u{fc}\"",
    ];
    let ends = ["", ","];
    let mut seed = 7_usize;
    let mut damaged = 0;
    for first in lines {
        for second in lines {
            for third in lines {
                for inside in servers {
                    for end in ends {
                        let end = if inside.is_empty() { "" } else { end };
                        let text = format!(
                            "{{{first}\"k\": 0,{first}\"mcpServers\":{{{second}{inside}{third}{end}{second}}}{end}{third}}}"
                        );
                        let changed = with_entry(&text);
                        let back = without_entry(&changed);
                        if inside.is_empty() && !format!("{second}{third}").contains('/') {
                            assert_eq!(
                                get(&back, &["mcpServers"]).unwrap().unwrap().to_string(),
                                "{}"
                            );
                        } else {
                            assert_eq!(back, text, "through {changed}");
                        }
                        seed = seed.wrapping_mul(1_103_515_245).wrapping_add(12_345);
                        let at = (seed >> 16) % changed.len();
                        if changed.is_char_boundary(at) && changed.is_char_boundary(at + 1) {
                            let mut text = changed.clone();
                            text.replace_range(
                                at..=at,
                                ["", "\"", "{", "}", ",", "/", "\\"][at % 7],
                            );
                            damaged += usize::from(remove(&text, &PATH).is_err());
                            let _ = set(&text, &PATH, &entry());
                        }
                    }
                }
            }
        }
    }
    assert!(damaged > 100);
}

/// Wherever the person or the app moved it to, it can go, and every remark
/// around it stays.
#[test]
fn it_goes_from_any_place_and_leaves_every_remark() {
    let gaps = [
        "",
        " ",
        "\r\n\t",
        " // K\n",
        "\n // K\n  ",
        " /* K */ ",
        " /* K\n K */ ",
    ];
    for before in gaps {
        for behind in gaps {
            for after in gaps {
                for place in 0..3 {
                    for end in ["", ","] {
                        let mut members = ["\"zephium\": {}", "\"a\": 1", "\"b\": \"//x\""];
                        members[..=place].rotate_left(1);
                        let members = members
                            .map(|member| format!("{before}{member}{behind}"))
                            .join(&format!(",{after}"));
                        let text = format!("{{\"mcpServers\": {{{members}{end}{after}}}}}");
                        let left = without_entry(&text);
                        assert_eq!(left.matches('K').count(), text.matches('K').count());
                    }
                }
            }
        }
    }
}
