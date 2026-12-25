use super::toml::{get, remove, set, Found};
use super::{Entry, Unfit};

const SERVERS: &str = "mcp_servers";
const NAME: &str = "zephium";

fn entry() -> Entry {
    Entry {
        command: r"C:\Program Files\Zephium\zephium.exe".into(),
        args: vec!["--mcp-stdio".into(), "codex".into()],
    }
}

fn with_entry(text: &str) -> String {
    set(text, SERVERS, NAME, &entry()).unwrap()
}

const FULL: &str = r#"# mine
model = "gpt"   # the fast one
notify = [ "a",
  "b", ]

[mcp_servers.other]
command = 'npx'
env = { KEY = "secret", N = 1_000 }

# about projects
[projects.'C:\a b']
trust_level = "trusted"
at = 2026-01-01T00:00:00Z

[[hooks]]
text = """
two
lines"""

# the end
"#;

#[test]
fn a_new_entry_is_a_table_of_its_own() {
    assert_eq!(
        with_entry("a = 1\n"),
        "a = 1\n\n[mcp_servers.zephium]\ncommand = 'C:\\Program Files\\Zephium\\zephium.exe'\nargs = [\"--mcp-stdio\", \"codex\"]\n"
    );
}

#[test]
fn putting_it_in_and_taking_it_out_gives_the_same_bytes() {
    let mixed = FULL.replacen('\n', "\r\n", 9);
    for text in [
        "",
        "a = 1\n",
        "a = 1",
        "a = 1\r\nb = 2",
        "# only a remark\n",
        "[mcp_servers]\n",
        "[mcp_servers.a]\ncommand = 'x'\n\n\n[b]\n",
        "mcp_servers = { a = { command = 'x' } }\n",
        "mcp_servers.a.command = 'x'\nb = 1\n",
        FULL,
        &FULL.replace('\n', "\r\n"),
        &mixed,
        &format!("\u{feff}{FULL}"),
    ] {
        let changed = with_entry(text);
        assert!(matches!(
            get(&changed, SERVERS, NAME),
            Ok(Found::Program(found)) if found == entry()
        ));
        assert_eq!(
            remove(&changed, SERVERS, NAME).unwrap().unwrap(),
            text,
            "through {changed}"
        );
    }
}

#[test]
fn a_crlf_file_gets_crlf_lines() {
    let changed = with_entry(&FULL.replace('\n', "\r\n"));
    assert_eq!(
        changed.matches('\n').count(),
        changed.matches("\r\n").count()
    );
}

#[test]
fn the_options_a_person_added_stay_and_those_by_address_go() {
    let text = "[mcp_servers.zephium]\nurl = \"http://127.0.0.1:47831/mcp\"\nhttp_headers = { Authorization = \"Bearer x\" }\nstartup_timeout_sec = 30 # slow\n\n[mcp_servers.zephium.tools.browser_click]\napproval_mode = \"approve\"\n\n[z]\n";
    let changed = with_entry(text);
    assert!(!changed.contains("url") && !changed.contains("Bearer"));
    assert!(changed.contains("startup_timeout_sec = 30 # slow\n"));
    assert!(changed.contains("[mcp_servers.zephium.tools.browser_click]\napproval_mode"));
    let moved = "[mcp_servers.zephium]\ncommand = 'old' # here\nargs = [\"--mcp-stdio\", \"codex\"]\nenabled = false\n";
    assert_eq!(
        with_entry(moved),
        moved.replace("'old'", "'C:\\Program Files\\Zephium\\zephium.exe'")
    );
    assert_eq!(remove(&changed, SERVERS, NAME).unwrap().unwrap(), "\n[z]\n");
}

#[test]
fn the_remarks_above_an_entry_stay_when_it_goes() {
    for (text, left) in [
        (
            "[mcp_servers.a]\ncommand = 'a'\n\n# [mcp_servers.off]\n# command = 'off'\n\n[mcp_servers.zephium]\n# ours\ncommand = 'x' # x\n\n# about z\n[z]\n",
            "[mcp_servers.a]\ncommand = 'a'\n\n# [mcp_servers.off]\n# command = 'off'\n\n# about z\n[z]\n",
        ),
        ("# mine\n[mcp_servers.zephium]\ncommand = 'x'", "# mine"),
        (
            "# mine\nmcp_servers.zephium.command = 'x'\nmcp_servers.zephium.args = [\n  'y',\n]\nb = 1\n",
            "# mine\nb = 1\n",
        ),
        (
            "[mcp_servers]\n# mine\nzephium = { command = 'x' }\nb = { command = 'y' }\n",
            "[mcp_servers]\n# mine\nb = { command = 'y' }\n",
        ),
        (
            "[mcp_servers.zephium]\ncommand = 'x'\nenv.A = '1'\n# mine\n[z]\nq = \"\"\"\n\n\"\"\"\n\n[mcp_servers.zephium.tools.a]\nb = 1\n# too\n[[mcp_servers.zephium.c]]\n[y]\n",
            "# mine\n[z]\nq = \"\"\"\n\n\"\"\"\n# too\n[y]\n",
        ),
        ("mcp_servers = { zephium = { command = 'x' }, b = {} } # mine\n", "mcp_servers = { b = {} } # mine\n"),
    ] {
        for (text, left) in [
            (text.to_owned(), left.to_owned()),
            (
                format!("\u{feff}{}", text.replace('\n', "\r\n")),
                format!("\u{feff}{}", left.replace('\n', "\r\n")),
            ),
        ] {
            assert_eq!(remove(&text, SERVERS, NAME).unwrap().unwrap(), left);
        }
    }
    // Not even a line ending of what is between two parts of it changes.
    let mixed = "a = 1\n[mcp_servers.zephium]\ncommand = 'x'\n[z]\r\nq = 1\r\n[mcp_servers.zephium.env]\nA = '1'\n[y]\r\n";
    assert_eq!(
        remove(mixed, SERVERS, NAME).unwrap().unwrap(),
        "a = 1\n[z]\r\nq = 1\r\n[y]\r\n"
    );
}

/// Every mix of layouts there is: a new entry moves no line of the person's,
/// and takes nothing along when it goes.
#[test]
fn any_layout_comes_back() {
    let heads = ["", "# a\n", "a = 1 # a\n", "a = 1\n\n# a\n", "\n\n"];
    let servers = [
        "",
        "[mcp_servers]\n",
        "[mcp_servers] # b\n# c\n",
        "[mcp_servers.b]\ncommand = 'b' # b\n# c\n",
        "[mcp_servers.b]\ncommand='b'\n\n# c\n[mcp_servers.b.env]\nK='v'\n",
        "[mcp_servers]\nb = { command = 'b' } # b\n# c\n",
        "mcp_servers.b.command = 'b' # b\n",
    ];
    let tails = [
        "",
        "# d\n",
        "\n# d\n[z]\nq = 1 # e\n",
        "[[h]]\nx=1\n# d\n[[h]]\nx=2\n",
        "\n\n\n[z.y]\n",
        "[mcp_servers.z]\ncommand='z' # d\n\n[mcp_servers.z.env]\n#e\n",
    ];
    for head in heads {
        for servers in servers {
            for tail in tails {
                for line in ["\n", "\r\n"] {
                    let text = format!("{head}{servers}{tail}").replace('\n', line);
                    let changed = with_entry(&text);
                    let mut lines = changed.split_inclusive('\n');
                    assert!(
                        text.split_inclusive('\n')
                            .all(|line| lines.any(|other| other == line)),
                        "{text} became {changed}"
                    );
                    assert_eq!(remove(&changed, SERVERS, NAME).unwrap().unwrap(), text);
                }
            }
        }
    }
}

#[test]
fn an_entry_that_starts_no_program_is_other() {
    for text in [
        "mcp_servers.zephium = 1\n",
        "[mcp_servers.zephium]\nurl = 'x'\n",
        "[mcp_servers.zephium]\ncommand = 'x'\nargs = [1]\n",
        "[[mcp_servers.zephium]]\ncommand = 'x'\n",
    ] {
        assert!(matches!(get(text, SERVERS, NAME), Ok(Found::Other)));
        assert!(matches!(
            get(&with_entry(text), SERVERS, NAME),
            Ok(Found::Program(_))
        ));
    }
}

#[test]
fn what_cannot_be_read_is_refused() {
    let deep = format!("a = {}{}\n", "[".repeat(5_000), "]".repeat(5_000));
    for text in [
        "a = \n",
        "[a\n",
        "a = 1\na = 2\n",
        "[mcp_servers.zephium]\n[mcp_servers.zephium]\n",
        "a = 1\rb = 2\n",
        "mcp_servers = 1\n",
        "[[mcp_servers]]\na = 1\n",
        &deep,
    ] {
        assert!(
            matches!(set(text, SERVERS, NAME, &entry()), Err(Unfit)),
            "{text:.40}"
        );
        assert!(matches!(remove(text, SERVERS, NAME), Err(Unfit)));
    }
}

#[test]
fn a_path_with_an_apostrophe_and_other_letters_is_kept() {
    let odd = Entry {
        command: "C:\\Users\\J\u{f6}rg O'Neil \u{65e5}\\zephium.exe".into(),
        ..entry()
    };
    let changed = set(FULL, SERVERS, NAME, &odd).unwrap();
    assert!(matches!(
        get(&changed, SERVERS, NAME),
        Ok(Found::Program(found)) if found == odd
    ));
}
