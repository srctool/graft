// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The commit guards on staged changes in a sandbox repository. Every "secret" here is built at run time from
//! a prefix and filler, so no token-shaped text sits in the source (Testing Strategy: no real tokens anywhere).

use std::collections::HashSet;

use graft_core::git::CancelToken;
use graft_core::guard::{check_staged, Check, Finding, GuardConfig, Report, Severity};
use graft_core::testing::{Repo, Sandbox};

fn write(repo: &Repo, path: &str, content: impl AsRef<[u8]>) {
    let full = repo.path().join(path);
    std::fs::create_dir_all(full.parent().unwrap()).unwrap();
    std::fs::write(full, content).unwrap();
}

fn stage(repo: &Repo, path: &str) {
    repo.git(&["add", "--", path]);
}

fn check_with(
    sandbox: &Sandbox,
    repo: &Repo,
    config: &GuardConfig,
    allowed: &HashSet<String>,
) -> Report {
    check_staged(
        sandbox.runner(),
        repo.path(),
        config,
        allowed,
        &CancelToken::new(),
    )
    .unwrap()
}

fn check(sandbox: &Sandbox, repo: &Repo) -> Report {
    check_with(sandbox, repo, &GuardConfig::default(), &HashSet::new())
}

fn base<'a>(sandbox: &'a Sandbox, name: &str) -> Repo<'a> {
    let repo = sandbox.repo(name);
    repo.commit("init", |t| t.file("README", "hello\n"));
    repo
}

fn only(report: &Report) -> &Finding {
    assert_eq!(report.findings.len(), 1, "{:#?}", report.findings);
    &report.findings[0]
}

fn filler(n: usize) -> String {
    "aB3dE5fG7hJ9kL2mN4pQ6rS8tU1vW0xYzC"
        .chars()
        .cycle()
        .take(n)
        .collect()
}

#[test]
fn a_clean_commit_has_no_findings() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "clean");
    write(
        &repo,
        "src/main.rs",
        "fn main() {\n    println!(\"hi\");\n}\n",
    );
    stage(&repo, "src/main.rs");
    let report = check(&sandbox, &repo);
    assert!(report.findings.is_empty());
    assert!(!report.blocks());
}

#[test]
fn each_known_token_format_is_found_masked_and_blocking() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "tokens");
    let tokens = [
        ("github-token", format!("ghp_{}", filler(36))),
        ("github-pat", format!("github_pat_{}", filler(30))),
        ("gitlab-token", format!("glpat-{}", filler(24))),
        ("aws-access-key", format!("AKIA{}", "ABCDEFGH12345678")),
        ("anthropic-key", format!("sk-ant-{}", filler(40))),
        ("openai-key", format!("sk-{}", filler(40))),
        ("slack-token", format!("xoxb-{}", "1234567890-abcdef")),
        ("stripe-key", format!("sk_live_{}", filler(26))),
        ("google-api-key", format!("AIza{}", filler(35))),
    ];
    for (i, (_, token)) in tokens.iter().enumerate() {
        write(
            &repo,
            &format!("f{i}.txt"),
            format!("first\nvalue = {token}\n"),
        );
        stage(&repo, &format!("f{i}.txt"));
    }
    let report = check(&sandbox, &repo);
    assert!(report.blocks());
    for (i, (rule, token)) in tokens.iter().enumerate() {
        let path = format!("f{i}.txt");
        let found: Vec<_> = report
            .findings
            .iter()
            .filter(|f| f.path.display() == path)
            .collect();
        assert_eq!(found.len(), 1, "{rule}: {found:#?}");
        let f = found[0];
        assert_eq!(
            (f.rule, f.check, f.severity, f.line),
            (*rule, Check::Secrets, Severity::Block, Some(2))
        );
        let masked = f.masked.as_deref().unwrap();
        assert!(masked.contains("****"), "{masked}");
        assert!(masked.len() < token.len());
        // The secret itself is nowhere in the finding.
        assert!(!format!("{f:?}").contains(token.as_str()), "{rule} leaked");
    }
}

#[test]
fn a_masked_token_looks_like_the_note_says() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "mask");
    write(
        &repo,
        "t.txt",
        format!("ghp_{}a91F\n", "x".repeat(36).replace('x', "k")),
    );
    stage(&repo, "t.txt");
    let report = check(&sandbox, &repo);
    assert_eq!(only(&report).masked.as_deref(), Some("ghp_****…a91F"));
}

#[test]
fn private_key_headers_and_high_entropy_assignments() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "keys");
    write(
        &repo,
        "k.txt",
        "-----BEGIN RSA PRIVATE KEY-----\nMIIE...\n-----END RSA PRIVATE KEY-----\n",
    );
    write(
        &repo,
        "c.py",
        format!(
            "password = \"{}\"\nname = \"{}\"\nsecret = \"changeme-changeme\"\n",
            filler(24),
            filler(24)
        ),
    );
    stage(&repo, "k.txt");
    stage(&repo, "c.py");
    let report = check(&sandbox, &repo);
    let rules: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.path.display().into_owned(), f.rule, f.line))
        .collect();
    assert_eq!(
        rules,
        [
            ("c.py".to_owned(), "high-entropy-secret", Some(1)),
            ("k.txt".to_owned(), "private-key", Some(1)),
        ]
    );
}

#[test]
fn a_secret_being_removed_is_not_reported() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("removed");
    let token = format!("ghp_{}", filler(36));
    repo.commit("init", |t| {
        t.file("a.txt", format!("key = {token}\nkeep\n"))
    });
    write(&repo, "a.txt", "keep\n");
    stage(&repo, "a.txt");
    assert!(check(&sandbox, &repo).findings.is_empty());
}

#[test]
fn only_the_staged_scope_is_checked() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "scope");
    write(&repo, "leak.txt", format!("ghp_{}\n", filler(36)));
    assert!(
        check(&sandbox, &repo).findings.is_empty(),
        "an untracked file is not in scope"
    );
    stage(&repo, "leak.txt");
    write(&repo, "leak.txt", "clean now\n");
    assert_eq!(
        check(&sandbox, &repo).findings.len(),
        1,
        "the index holds the secret"
    );
}

#[test]
fn sensitive_file_names() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "names");
    let names = [
        ".env",
        ".env.local",
        ".env.example",
        "deploy/id_rsa",
        "id_rsa.pub",
        "id_ed25519",
        "certs/site.pem",
        "store.p12",
        "app.keystore",
        "app.jks",
        "credentials.json",
        "app/google-services.json",
        "environment.txt",
    ];
    for name in names {
        write(&repo, name, "x\n");
        stage(&repo, name);
    }
    let report = check(&sandbox, &repo);
    let mut got: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.path.display().into_owned(), f.severity))
        .collect();
    got.sort();
    let mut expected = vec![
        (".env", Severity::Block),
        (".env.local", Severity::Block),
        ("app.jks", Severity::Block),
        ("app.keystore", Severity::Block),
        ("app/google-services.json", Severity::Warn),
        ("certs/site.pem", Severity::Block),
        ("credentials.json", Severity::Block),
        ("deploy/id_rsa", Severity::Block),
        ("id_ed25519", Severity::Block),
        ("store.p12", Severity::Block),
    ]
    .into_iter()
    .map(|(p, s)| (p.to_owned(), s))
    .collect::<Vec<_>>();
    expected.sort();
    assert_eq!(got, expected);
}

#[test]
fn conflict_markers_are_found_on_the_added_line() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "markers");
    write(
        &repo,
        "m.txt",
        "ok\n<<<<<<< HEAD\nours\n=======\ntheirs\n>>>>>>> other\n<<<<<<<<< eight\n",
    );
    stage(&repo, "m.txt");
    let report = check(&sandbox, &repo);
    let lines: Vec<_> = report.findings.iter().map(|f| (f.rule, f.line)).collect();
    assert_eq!(
        lines,
        [("conflict-marker", Some(2)), ("conflict-marker", Some(6))]
    );
    assert!(report.blocks());
}

#[test]
fn large_files_warn_then_block_at_the_configured_sizes() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "large");
    write(&repo, "mid.bin", vec![0u8; 3000]);
    write(&repo, "big.bin", vec![0u8; 7000]);
    write(&repo, "small.bin", vec![0u8; 10]);
    for f in ["mid.bin", "big.bin", "small.bin"] {
        stage(&repo, f);
    }
    let config = GuardConfig {
        warn_size: 2000,
        block_size: 5000,
        ..GuardConfig::default()
    };
    let report = check_with(&sandbox, &repo, &config, &HashSet::new());
    let mut got: Vec<_> = report
        .findings
        .iter()
        .map(|f| (f.path.display().into_owned(), f.rule, f.severity))
        .collect();
    got.sort();
    assert_eq!(
        got,
        [
            (
                "big.bin".to_owned(),
                "file-over-block-size",
                Severity::Block
            ),
            ("mid.bin".to_owned(), "file-over-warn-size", Severity::Warn),
        ]
    );
    // Defaults: none of these is near 10 MiB.
    assert!(check(&sandbox, &repo).findings.is_empty());
}

#[test]
fn binary_files_get_only_the_name_and_size_checks() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "binary");
    let mut content = vec![0u8, 1, 2, 3];
    content.extend_from_slice(format!("ghp_{}", filler(36)).as_bytes());
    write(&repo, "blob.bin", content);
    stage(&repo, "blob.bin");
    assert!(check(&sandbox, &repo).findings.is_empty());
}

#[test]
fn case_collisions_with_an_index_entry_warn() {
    let sandbox = Sandbox::new();
    let repo = sandbox.repo("case");
    repo.commit("init", |t| t.file("Readme.md", "hello\n"));
    let blob = repo.git(&["rev-parse", "HEAD:Readme.md"]);
    // Staged straight into the index: a case-insensitive file system could not hold both files.
    repo.git(&[
        "update-index",
        "--add",
        "--cacheinfo",
        &format!("100644,{},README.md", blob.trim()),
    ]);
    let report = check(&sandbox, &repo);
    let f = only(&report);
    assert_eq!(
        (f.rule, f.severity, f.path.display().into_owned()),
        ("case-collision", Severity::Warn, "README.md".to_owned())
    );
    assert!(f.message.contains("Readme.md"));
    assert!(!report.blocks());
}

#[test]
fn checks_can_be_switched_off_and_a_finding_can_be_allowed_by_fingerprint() {
    let sandbox = Sandbox::new();
    let repo = base(&sandbox, "config");
    write(&repo, ".env", "A=1\n");
    write(&repo, "t.txt", format!("ghp_{}\n<<<<<<< x\n", filler(36)));
    stage(&repo, ".env");
    stage(&repo, "t.txt");
    assert_eq!(check(&sandbox, &repo).findings.len(), 3);

    let off = GuardConfig {
        secrets: false,
        sensitive_files: false,
        ..GuardConfig::default()
    };
    let report = check_with(&sandbox, &repo, &off, &HashSet::new());
    assert_eq!(only(&report).rule, "conflict-marker");

    let all = check(&sandbox, &repo);
    let allowed: HashSet<String> = all
        .findings
        .iter()
        .filter(|f| f.check != Check::ConflictMarkers)
        .map(|f| f.fingerprint.clone())
        .collect();
    assert_eq!(allowed.len(), 2);
    let report = check_with(&sandbox, &repo, &GuardConfig::default(), &allowed);
    assert_eq!(only(&report).rule, "conflict-marker");
    // The same finding in the same place has the same fingerprint on every run.
    assert_eq!(
        all.findings
            .iter()
            .map(|f| &f.fingerprint)
            .collect::<Vec<_>>(),
        check(&sandbox, &repo)
            .findings
            .iter()
            .map(|f| &f.fingerprint)
            .collect::<Vec<_>>()
    );
}
