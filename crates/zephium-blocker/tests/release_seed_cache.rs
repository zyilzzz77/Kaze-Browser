//! Exercise the shipped corpus through the public worker/cache boundary.

#![cfg(any(
    all(target_os = "windows", feature = "runtime"),
    all(not(target_os = "windows"), feature = "webkit")
))]

use std::io::Read;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{mpsc, Arc};
use std::time::{Duration, Instant};
use zephium_core::blocker::DocumentStyleProvider;

use zephium_blocker::Sha256;
use zephium_blocker::{
    BlockerCompileFailure, CompiledArtifactCacheConfig, PolicyCatalog, PolicySource, SourceFormat,
    SourceId, StaticPolicyCatalog, WorkerBlocker,
};
use zephium_core::blocker::{BlockerConfig, ContentPolicyGeneration, ContentRules};
use zephium_core::ids::ProfileId;
use zephium_core::ports::blocker::{
    BlockerCompileOutcome, BlockerCompiler, BlockerDispatch, BlockerShutdownOutcome,
};

const MANIFEST: &[u8] = include_bytes!("../../../assets/blocker-seed/v1/catalog.json");
const SOURCES: [(&str, &[u8]); 15] = [
    (
        "easylist",
        include_bytes!("../../../assets/blocker-seed/v1/easylist.txt.gz"),
    ),
    (
        "easyprivacy",
        include_bytes!("../../../assets/blocker-seed/v1/easyprivacy.txt.gz"),
    ),
    (
        "ublock-filters",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-filters.txt.gz"),
    ),
    (
        "ublock-quick-fixes",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-quick-fixes.txt.gz"),
    ),
    (
        "ublock-link-shorteners",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-link-shorteners.txt.gz"),
    ),
    (
        "ublock-privacy",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-privacy.txt.gz"),
    ),
    (
        "ublock-resource-abuse",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-resource-abuse.txt.gz"),
    ),
    (
        "ublock-unbreak",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-unbreak.txt.gz"),
    ),
    (
        "ublock-badware",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-badware.txt.gz"),
    ),
    (
        "abpindo",
        include_bytes!("../../../assets/blocker-seed/v1/abpindo.txt.gz"),
    ),
    (
        "adblockid",
        include_bytes!("../../../assets/blocker-seed/v1/adblockid.txt.gz"),
    ),
    (
        "easylist-cookie",
        include_bytes!("../../../assets/blocker-seed/v1/easylist-cookie.txt.gz"),
    ),
    (
        "ublock-cookies",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-cookies.txt.gz"),
    ),
    (
        "peter-lowe",
        include_bytes!("../../../assets/blocker-seed/v1/peter-lowe.txt.gz"),
    ),
    (
        "ublock-annoyances",
        include_bytes!("../../../assets/blocker-seed/v1/ublock-annoyances.txt.gz"),
    ),
];

#[test]
fn shipped_cosmetics_are_validated_and_round_trip_independently_of_network_rules() {
    let sources: Vec<_> = SOURCES
        .iter()
        .map(|(_, bytes)| {
            let mut source = String::new();
            flate2::read::GzDecoder::new(*bytes)
                .read_to_string(&mut source)
                .unwrap();
            source
        })
        .collect();
    let policy =
        zephium_blocker::CosmeticPolicy::compile(sources.iter().map(String::as_str)).unwrap();
    assert!(policy.report().accepted > 20_000, "{:?}", policy.report());
    assert!(policy.report().generic_controls > 100);
    let bytes = policy.encode().unwrap();
    let loaded = zephium_blocker::CosmeticPolicy::decode(&bytes).unwrap();
    for url in [
        "https://example.com/",
        "https://howtogeek.com/",
        "https://amazon.com/",
    ] {
        assert_eq!(
            policy.document_plan(url).unwrap(),
            loaded.document_plan(url).unwrap()
        );
    }
    // This subscription explicitly exempts the domain from generic hiding.
    let generic = policy.document_plan("https://example.com/").unwrap();
    assert!(generic.generic_index.len() > 100_000);
    assert_eq!(
        policy
            .document_plan("https://howtogeek.com/")
            .unwrap()
            .generic_index
            .as_ref(),
        "[]"
    );
}

fn compile(worker: &WorkerBlocker, profile: u128) -> Arc<ContentRules> {
    let (send, receive) = mpsc::sync_channel(1);
    assert_eq!(
        worker.compile(
            ProfileId::from(profile),
            ContentPolicyGeneration::new(1).unwrap(),
            BlockerConfig { enabled: true },
            Box::new(move |outcome| send.send(outcome).unwrap()),
        ),
        BlockerDispatch::Scheduled
    );
    let rules = match receive.recv_timeout(Duration::from_secs(60)).unwrap() {
        BlockerCompileOutcome::Compiled(rules) => rules,
        other => {
            panic!("the release artifact must be recoverable without its source loader: {other:?}")
        }
    };
    assert!(rules.enabled());
    assert!(rules.coverage().has_blocking_entries());
    // Loading cached text runs valid_cached_webkit_rule over every rule,
    // including on macOS where the native consumer normally defers this load.
    if let zephium_core::blocker::ContentRulesPayload::Declarative { encoded, .. } = rules.payload()
    {
        assert!(encoded.load().is_some(), "cached WebKit text must validate");
    }
    rules
}

#[test]
#[cfg_attr(
    windows,
    ignore = "the Windows cache admits only a directory whose DACL grants the current user alone; hosted runner workspaces inherit broader entries"
)]
fn release_seed_recovers_after_byte_release_and_restart_without_source_loading() {
    // Avoid OS-owned /var -> /private/var symlinks: production intentionally
    // refuses symlinked cache path components.
    let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let identity: [u8; 32] = Sha256::digest(MANIFEST);
    let loads = Arc::new(AtomicUsize::new(0));
    let observed = loads.clone();
    let cold_catalog = PolicyCatalog::deferred_reloadable(identity, move || {
        // No second inflate can mask a cache miss in this process.
        if observed.fetch_add(1, Ordering::SeqCst) != 0 {
            return Err(BlockerCompileFailure::SourceUnavailable);
        }
        let sources = SOURCES
            .iter()
            .map(|(id, gzip)| {
                let mut text = String::new();
                flate2::read::GzDecoder::new(*gzip)
                    .read_to_string(&mut text)
                    .unwrap();
                PolicySource::new(
                    SourceId::new(*id).unwrap(),
                    SourceFormat::Standard,
                    text.into(),
                )
            })
            .collect();
        Ok(StaticPolicyCatalog::new(sources).unwrap())
    });
    let config = CompiledArtifactCacheConfig::new(root.path()).unwrap();
    let cold = WorkerBlocker::start_with_policy_catalog(cold_catalog, config.clone()).unwrap();
    let first = compile(&cold, 1);
    let digest = first.digest();
    let coverage = first.coverage();
    let style = first
        .cosmetics()
        .expect("the shipped static cosmetics must survive adaptation")
        .document_plan("https://example.com/")
        .unwrap();
    drop(first);
    let recovered = compile(&cold, 2);
    assert_eq!(recovered.digest(), digest);
    assert_eq!(recovered.coverage(), coverage);
    assert_eq!(
        recovered
            .cosmetics()
            .unwrap()
            .document_plan("https://example.com/")
            .unwrap(),
        style
    );
    drop(recovered);
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    assert_eq!(
        cold.shutdown_until(Instant::now() + Duration::from_secs(5)),
        BlockerShutdownOutcome::Clean
    );
    drop(cold);

    let observed = loads.clone();
    let warm_catalog = PolicyCatalog::deferred_reloadable(identity, move || {
        observed.fetch_add(1, Ordering::SeqCst);
        Err(BlockerCompileFailure::SourceUnavailable)
    });
    let warm = WorkerBlocker::start_with_policy_catalog(warm_catalog, config).unwrap();
    let recovered = compile(&warm, 3);
    assert_eq!(recovered.digest(), digest);
    assert_eq!(recovered.coverage(), coverage);
    assert_eq!(
        recovered
            .cosmetics()
            .unwrap()
            .document_plan("https://example.com/")
            .unwrap(),
        style
    );
    assert_eq!(loads.load(Ordering::SeqCst), 1);
    assert_eq!(
        warm.shutdown_until(Instant::now() + Duration::from_secs(5)),
        BlockerShutdownOutcome::Clean
    );
}

#[cfg(all(feature = "webkit", not(target_os = "windows")))]
#[test]
fn duplicate_source_domains_survive_cache_restart_without_source_loading() {
    use zephium_core::blocker::ContentRulesPayload;

    const SOURCE: &str = concat!(
        "||ads.invalid^$script,domain=first.invalid|second.invalid|first.invalid\n",
        "||excluded.invalid^$script,domain=~first.invalid|~second.invalid|~first.invalid\n",
        "@@||allowed.invalid^$script,domain=first.invalid|second.invalid|first.invalid\n",
    );
    let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(root.path(), std::fs::Permissions::from_mode(0o700)).unwrap();
    }
    let identity = Sha256::digest(SOURCE.as_bytes());
    let catalog = PolicyCatalog::deferred_reloadable(identity, || {
        Ok(StaticPolicyCatalog::new(vec![PolicySource::new(
            SourceId::new("duplicate-domains").unwrap(),
            SourceFormat::Standard,
            SOURCE.into(),
        )])
        .unwrap())
    });
    let config = CompiledArtifactCacheConfig::new(root.path()).unwrap();
    let cold = WorkerBlocker::start_with_policy_catalog(catalog, config.clone()).unwrap();
    let first = compile(&cold, 1);
    let ContentRulesPayload::Declarative { encoded, .. } = first.payload() else {
        panic!("WebKit artifact expected");
    };
    let expected = encoded.load().unwrap();
    let rules: serde_json::Value = serde_json::from_str(&expected).unwrap();
    for (host, field) in [
        ("ads\\.invalid", "if-domain"),
        ("excluded\\.invalid", "unless-domain"),
        ("allowed\\.invalid", "if-domain"),
    ] {
        let mut observed = std::collections::BTreeSet::new();
        for rule in rules.as_array().unwrap().iter().filter(|rule| {
            rule["trigger"]["url-filter"]
                .as_str()
                .unwrap()
                .contains(host)
        }) {
            let domains = rule["trigger"][field].as_array().unwrap();
            let unique: std::collections::BTreeSet<_> = domains
                .iter()
                .map(|domain| domain.as_str().unwrap())
                .collect();
            assert_eq!(unique.len(), domains.len(), "duplicate {field} for {host}");
            observed.extend(unique);
        }
        assert_eq!(
            observed,
            std::collections::BTreeSet::from(["*first.invalid", "*second.invalid"]),
            "lost or broadened {field} coverage for {host}"
        );
    }
    drop(first);
    assert_eq!(
        cold.shutdown_until(Instant::now() + Duration::from_secs(5)),
        BlockerShutdownOutcome::Clean
    );
    drop(cold);

    let loads = Arc::new(AtomicUsize::new(0));
    let observed = loads.clone();
    let catalog = PolicyCatalog::deferred_reloadable(identity, move || {
        observed.fetch_add(1, Ordering::SeqCst);
        Err(BlockerCompileFailure::SourceUnavailable)
    });
    let warm = WorkerBlocker::start_with_policy_catalog(catalog, config).unwrap();
    let recovered = compile(&warm, 2);
    let ContentRulesPayload::Declarative { encoded, .. } = recovered.payload() else {
        panic!("WebKit artifact expected");
    };
    assert_eq!(encoded.load().unwrap(), expected);
    assert_eq!(loads.load(Ordering::SeqCst), 0);
    assert_eq!(
        warm.shutdown_until(Instant::now() + Duration::from_secs(5)),
        BlockerShutdownOutcome::Clean
    );
}

/// The bundled lists as the release loads them, trust and all.
fn bundled_catalog() -> PolicyCatalog {
    PolicyCatalog::deferred_reloadable(Sha256::digest(MANIFEST), || {
        let sources = SOURCES
            .iter()
            .map(|(id, gzip)| {
                let mut text = String::new();
                flate2::read::GzDecoder::new(*gzip)
                    .read_to_string(&mut text)
                    .unwrap();
                let id = SourceId::new(*id).unwrap();
                let trusted = zephium_blocker::official_source_trusts_scriptlets(&id);
                let source = PolicySource::new(id, SourceFormat::Standard, text.into());
                if trusted {
                    source.trusting_scriptlets()
                } else {
                    source
                }
            })
            .collect();
        StaticPolicyCatalog::new(sources).map_err(|_| BlockerCompileFailure::ResourceLimit)
    })
}

#[cfg(target_os = "windows")]
#[test]
fn additional_lists_block_what_they_are_for_and_leave_the_rest_alone() {
    use zephium_core::blocker::{
        AdditionalFilterLists as Lists, ContentRulesPayload, NetworkDecision, NetworkRequest,
        NetworkRequestSourceKind, NetworkResourceType as Resource,
    };
    let root = tempfile::tempdir_in(std::env::current_dir().unwrap()).unwrap();
    let config = CompiledArtifactCacheConfig::new(root.path()).unwrap();
    let worker = WorkerBlocker::start_with_policy_catalog(bundled_catalog(), config).unwrap();
    let blocks = |rules: &ContentRules, url: &str, page: &str, resource: Resource| {
        let ContentRulesPayload::Runtime(policy) = rules.payload() else {
            panic!("a runtime matcher");
        };
        let request = NetworkRequest::exact(
            url,
            page,
            "GET",
            resource,
            NetworkRequestSourceKind::Document,
        )
        .unwrap();
        policy.decide(&request) != NetworkDecision::Allow
    };
    let hidden = |rules: &ContentRules, page: &str, token: &str| {
        rules
            .cosmetics()
            .unwrap()
            .generic_selectors(page, &[token.to_owned()])
            .unwrap()
            .iter()
            .any(|selector| selector == token)
    };
    let styled = |rules: &ContentRules, page: &str| {
        rules
            .cosmetics()
            .unwrap()
            .document_plan(page)
            .unwrap()
            .css
            .to_string()
    };

    let all = compile(&worker, 1);
    worker.select_lists(Lists::NONE);
    let core = compile(&worker, 2);
    assert_ne!(all.digest(), core.digest());
    assert!(all.coverage().accepted_rules > core.coverage().accepted_rules + 5_000);

    let detik = "https://news.detik.com/berita/";
    let lowe = "https://1-1ads.com/banner.js";
    let page = "https://example.com/";
    for (rules, on) in [(&all, true), (&core, false)] {
        // Peter Lowe's servers, and an ad server only ABPindo names.
        assert_eq!(blocks(rules, lowe, page, Resource::Script), on);
        assert_eq!(
            blocks(
                rules,
                "https://push.cnnindonesia.com/a.js",
                page,
                Resource::Script
            ),
            on
        );
        assert_eq!(styled(rules, detik).contains("#adv-caption-lead"), on);
        assert_eq!(hidden(rules, page, "#cookie-banner-lgpd"), on);
    }

    // What pages need answers as it did without them.
    let watch = "https://www.youtube.com/watch?v=dQw4w9WgXcQ";
    let mirror = "https://www.mirror.co.uk/";
    for (url, page, resource) in [
        (
            "https://www.youtube.com/youtubei/v1/player",
            watch,
            Resource::Fetch,
        ),
        (
            "https://www.youtube.com/s/player/abc/player_ias.vflset/en_US/base.js",
            watch,
            Resource::Script,
        ),
        (
            "https://rr3---sn-abc.googlevideo.com/videoplayback?id=1",
            watch,
            Resource::XmlHttpRequest,
        ),
        (
            "https://i.ytimg.com/vi/x/hqdefault.jpg",
            watch,
            Resource::Image,
        ),
        (
            "https://accounts.google.com/gsi/client",
            page,
            Resource::Script,
        ),
        (
            "https://accounts.google.com/o/oauth2/v2/auth",
            page,
            Resource::Subdocument,
        ),
        (
            "https://apis.google.com/js/platform.js",
            page,
            Resource::Script,
        ),
        (
            "http://localhost:3000/ads/app.js",
            "http://localhost:3000/",
            Resource::Script,
        ),
        (
            "http://127.0.0.1:8080/main.js",
            "http://127.0.0.1:8080/",
            Resource::Script,
        ),
        (
            "https://static.criteo.net/js/ld/publishertag.prebid.js",
            mirror,
            Resource::XmlHttpRequest,
        ),
        (
            "https://pagead2.googlesyndication.com/pagead/js/adsbygoogle.js",
            mirror,
            Resource::Script,
        ),
    ] {
        assert!(!blocks(&core, url, page, resource), "core blocks {url}");
        assert!(!blocks(&all, url, page, resource), "{url}");
    }
    // The player's scriptlets run with either: the same marker and edits.
    let program = |rules: &ContentRules| {
        rules
            .cosmetics()
            .unwrap()
            .scriptlet_program()
            .unwrap()
            .to_string()
    };
    for needed in [
        r#"zephiumPlayerMarker("[\"channel\",\"oaeb\",\"eafg\"]""#,
        "zephiumTrustedEditInboundObject(\"JSON.stringify\"",
    ] {
        assert!(program(&core).contains(needed));
        assert!(program(&all).contains(needed));
    }

    // Each group alone, and back to every list.
    worker.select_lists(Lists {
        cookies: true,
        ..Lists::NONE
    });
    let cookies = compile(&worker, 3);
    assert!(hidden(&cookies, page, "#cookie-banner-lgpd"));
    assert!(!blocks(&cookies, lowe, page, Resource::Script));
    worker.select_lists(Lists::ALL);
    let again = compile(&worker, 4);
    assert_eq!(again.digest(), all.digest());
    assert_eq!(again.coverage(), all.coverage());
    assert_eq!(
        worker.shutdown_until(Instant::now() + Duration::from_secs(5)),
        BlockerShutdownOutcome::Clean
    );
}

#[test]
fn too_many_additional_rules_never_cost_the_core_lists() {
    use zephium_blocker::{CompileLimitValues, CompileLimits, CompileTarget, Compiler};
    let source = |id: &str, rules: usize| {
        let text = (0..rules)
            .map(|rule| format!("||{id}{rule}.invalid^\n"))
            .collect();
        zephium_blocker::FilterSource::new(SourceId::new(id).unwrap(), SourceFormat::Standard, text)
    };
    let compiler = Compiler::new(
        CompileLimits::new(CompileLimitValues {
            max_rules: 100,
            ..CompileLimitValues::default()
        })
        .unwrap(),
    );
    let target = if cfg!(target_os = "windows") {
        CompileTarget::Runtime
    } else {
        CompileTarget::WebKit
    };
    let kept = |lists: &[(&str, usize)]| {
        compiler
            .compile_fitting(
                target,
                lists.iter().map(|(id, rules)| source(id, *rules)).collect(),
            )
            .map(|rules| {
                rules
                    .report()
                    .sources()
                    .iter()
                    .map(|source| source.id().as_str().to_owned())
                    .collect::<Vec<_>>()
            })
    };
    assert_eq!(
        kept(&[("easylist", 60), ("abpindo", 20), ("peter-lowe", 20)]).unwrap(),
        ["abpindo", "easylist", "peter-lowe"]
    );
    assert_eq!(
        kept(&[("easylist", 60), ("abpindo", 20), ("peter-lowe", 30)]).unwrap(),
        ["abpindo", "easylist"]
    );
    assert_eq!(
        kept(&[("easylist", 60), ("abpindo", 50), ("peter-lowe", 1)]).unwrap(),
        ["easylist"]
    );
    // The core lists alone past a limit are refused, as before.
    assert!(kept(&[("easylist", 101)]).is_err());
    assert!(kept(&[("easylist", 101), ("abpindo", 1)]).is_err());
}
