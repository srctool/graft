// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! Commit guards for the staged scope (Commit Guards, ADR-17): what is about to be committed is checked for
//! secrets, sensitive files, large files, conflict markers and case collisions, all locally with bundled
//! rules. Nothing leaves the machine.
//!
//! The scope is the staged diff (HEAD against the index), and only added lines are scanned, so an old secret
//! being removed is never reported. A finding names the file, line and rule, and its secret is **masked**
//! (`ghp_****…a91F`): no finding, error or log line carries the secret itself (Threat Model T12). Its
//! fingerprint (rule, path and the matched text, hashed) identifies it for "allow always for this finding".
//! The push range, the CLI and hooks are later tasks.

use std::collections::{HashMap, HashSet};
use std::path::Path;
use std::sync::OnceLock;

use regex::Regex;

use crate::diff::{
    read_diff, ChangedFile, DiffError, DiffOptions, DiffTarget, FileDiff, FileStatus, LineKind,
};
use crate::git::{CancelToken, GitCommand, GitError, GitRunner};
use crate::text::GitPath;

/// The five checks of the note.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub enum Check {
    Secrets,
    SensitiveFiles,
    LargeFiles,
    ConflictMarkers,
    CaseCollisions,
}

/// What a finding does to a commit: a warning is shown, a block stops it until it is allowed.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Severity {
    Warn,
    Block,
}

/// One thing a check found.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Finding {
    pub check: Check,
    /// A stable rule name: `github-token`, `private-key`, `env-file`, `file-over-block-size`, …
    pub rule: &'static str,
    pub severity: Severity,
    pub path: GitPath,
    /// The line in the new file; `None` for a finding about the file as a whole.
    pub line: Option<u32>,
    /// The secret with its middle hidden; `None` when the finding holds none.
    pub masked: Option<String>,
    /// What to tell the user, with no secret in it.
    pub message: String,
    /// 16 hex digits identifying this finding for the allow list.
    pub fingerprint: String,
}

/// The result of a guard run.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Report {
    pub findings: Vec<Finding>,
}

impl Report {
    /// Some finding stops the commit.
    pub fn blocks(&self) -> bool {
        self.findings.iter().any(|f| f.severity == Severity::Block)
    }
}

/// Which checks run and the size limits (the Settings Reference defaults).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct GuardConfig {
    pub secrets: bool,
    pub sensitive_files: bool,
    pub large_files: bool,
    pub conflict_markers: bool,
    pub case_collisions: bool,
    /// Files over this many bytes warn (10 MiB).
    pub warn_size: u64,
    /// Files over this many bytes block (100 MiB, GitHub's hard limit).
    pub block_size: u64,
}

impl Default for GuardConfig {
    fn default() -> Self {
        Self {
            secrets: true,
            sensitive_files: true,
            large_files: true,
            conflict_markers: true,
            case_collisions: true,
            warn_size: 10 * 1024 * 1024,
            block_size: 100 * 1024 * 1024,
        }
    }
}

#[derive(Debug, thiserror::Error)]
pub enum GuardError {
    #[error(transparent)]
    Git(#[from] GitError),
    #[error(transparent)]
    Diff(#[from] DiffError),
}

// ----------------------------------------------------------- fingerprints

fn fingerprint(rule: &str, path: &GitPath, matched: &[u8]) -> String {
    // FNV-1a 64: an identity for the allow list, not a security boundary.
    let mut h: u64 = 0xcbf2_9ce4_8422_2325;
    let mut feed = |bytes: &[u8]| {
        for b in bytes.iter().chain(&[0u8]) {
            h ^= u64::from(*b);
            h = h.wrapping_mul(0x0100_0000_01b3);
        }
    };
    feed(rule.as_bytes());
    feed(path.as_bytes());
    feed(matched);
    format!("{h:016x}")
}

/// `ghp_****…a91F`: the first four characters, then the last four.
fn mask(secret: &str) -> String {
    let chars: Vec<char> = secret.chars().collect();
    if chars.len() <= 12 {
        return "****".to_owned();
    }
    let head: String = chars[..4].iter().collect();
    let tail: String = chars[chars.len() - 4..].iter().collect();
    format!("{head}****…{tail}")
}

// ----------------------------------------------------------------- secrets

struct SecretRule {
    name: &'static str,
    message: &'static str,
    regex: Regex,
}

fn secret_rules() -> &'static [SecretRule] {
    static RULES: OnceLock<Vec<SecretRule>> = OnceLock::new();
    RULES.get_or_init(|| {
        // Order matters: a more specific rule claims its text before `sk-` can.
        let rule = |name, message, pattern: &str| SecretRule {
            name,
            message,
            regex: Regex::new(pattern).expect("a bundled guard rule is a valid regex"),
        };
        vec![
            rule(
                "anthropic-key",
                "an Anthropic API key",
                r"\bsk-ant-[A-Za-z0-9_\-]{20,}",
            ),
            rule(
                "github-token",
                "a GitHub token",
                r"\bgh[pousr]_[A-Za-z0-9]{36,}",
            ),
            rule(
                "github-pat",
                "a GitHub fine-grained token",
                r"\bgithub_pat_[A-Za-z0-9_]{22,}",
            ),
            rule(
                "gitlab-token",
                "a GitLab token",
                r"\bglpat-[A-Za-z0-9_\-]{20,}",
            ),
            rule(
                "aws-access-key",
                "an AWS access key id",
                r"\b(?:AKIA|ASIA)[A-Z0-9]{16}\b",
            ),
            rule(
                "slack-token",
                "a Slack token",
                r"\bxox[bp]-[A-Za-z0-9\-]{10,}",
            ),
            rule(
                "stripe-key",
                "a live Stripe key",
                r"\b[sr]k_live_[A-Za-z0-9]{20,}",
            ),
            rule(
                "google-api-key",
                "a Google API key",
                r"\bAIza[0-9A-Za-z_\-]{35}",
            ),
            rule(
                "openai-key",
                "an API key (sk-)",
                r"\bsk-(?:proj-)?[A-Za-z0-9_\-]{32,}",
            ),
        ]
    })
}

fn private_key_header() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| Regex::new(r"-----BEGIN (?:[A-Z0-9]+ )*PRIVATE KEY-----").unwrap())
}

fn assignment() -> &'static Regex {
    static RE: OnceLock<Regex> = OnceLock::new();
    RE.get_or_init(|| {
        Regex::new(
            r#"(?i)(?:password|passwd|secret|token|api[_-]?key)\w*["']?\s*[:=]\s*["']([^"'\s]{16,})["']"#,
        )
        .unwrap()
    })
}

/// Bits per character of the text's own character frequencies.
fn entropy(text: &str) -> f64 {
    let mut counts: HashMap<char, usize> = HashMap::new();
    let mut total = 0usize;
    for c in text.chars() {
        *counts.entry(c).or_default() += 1;
        total += 1;
    }
    counts
        .values()
        .map(|&n| {
            let p = n as f64 / total as f64;
            -p * p.log2()
        })
        .sum()
}

/// One hit in a line: its rule, what to call it, the masked text and the matched text (for the fingerprint).
type Hit = (&'static str, &'static str, Option<String>, String);

fn scan_line(line: &str) -> Vec<Hit> {
    let mut found = Vec::new();
    let mut claimed: Vec<(usize, usize)> = Vec::new();
    for rule in secret_rules() {
        for m in rule.regex.find_iter(line) {
            if claimed.iter().any(|(s, e)| m.start() < *e && *s < m.end()) {
                continue;
            }
            claimed.push((m.start(), m.end()));
            found.push((
                rule.name,
                rule.message,
                Some(mask(m.as_str())),
                m.as_str().to_owned(),
            ));
        }
    }
    if let Some(m) = private_key_header().find(line) {
        found.push((
            "private-key",
            "a private key",
            Some(m.as_str().to_owned()),
            m.as_str().to_owned(),
        ));
    }
    for caps in assignment().captures_iter(line) {
        let value = &caps[1];
        let at = caps.get(1).unwrap();
        if claimed
            .iter()
            .any(|(s, e)| at.start() < *e && *s < at.end())
        {
            continue;
        }
        if entropy(value) >= 3.5 {
            found.push((
                "high-entropy-secret",
                "a high-entropy value assigned to a secret-like name",
                Some(mask(value)),
                value.to_owned(),
            ));
        }
    }
    found
}

// --------------------------------------------------------- sensitive files

/// `(rule, severity)` when `path`'s file name is one nobody wants in history.
fn sensitive_name(path: &GitPath) -> Option<(&'static str, Severity)> {
    let bytes = path.as_bytes();
    let name = bytes.rsplit(|b| *b == b'/').next().unwrap_or(bytes);
    let name = String::from_utf8_lossy(name).to_lowercase();
    if name == ".env.example" {
        return None;
    }
    if name == ".env" || name.starts_with(".env.") {
        return Some(("env-file", Severity::Block));
    }
    if name == "id_rsa" || name == "id_ed25519" {
        return Some(("ssh-private-key-file", Severity::Block));
    }
    if [".pem", ".p12", ".keystore", ".jks"]
        .iter()
        .any(|ext| name.ends_with(ext))
    {
        return Some(("key-or-certificate-file", Severity::Block));
    }
    if name == "credentials.json" {
        return Some(("credentials-file", Severity::Block));
    }
    if name == "google-services.json" {
        return Some(("google-services-file", Severity::Warn));
    }
    None
}

// ----------------------------------------------------------------- the run

fn is_conflict_marker(line: &[u8]) -> bool {
    [&b"<<<<<<<"[..], b">>>>>>>"].iter().any(|marker| {
        line.starts_with(marker) && matches!(line.get(marker.len()), None | Some(b' ' | b'\r'))
    })
}

fn blob_sizes(
    runner: &GitRunner,
    cwd: &Path,
    objects: &[&str],
    cancel: &CancelToken,
) -> Result<Vec<u64>, GitError> {
    if objects.is_empty() {
        return Ok(Vec::new());
    }
    let mut input = String::new();
    for object in objects {
        input.push_str(object);
        input.push('\n');
    }
    let out = runner.run(
        &GitCommand::read(["cat-file", "--batch-check=%(objectsize)"]).with_input(input),
        cwd,
        cancel,
    )?;
    Ok(String::from_utf8_lossy(&out.stdout)
        .lines()
        .map(|l| l.trim().parse().unwrap_or(0))
        .collect())
}

fn size_finding(file: &ChangedFile, size: u64, config: &GuardConfig) -> Option<Finding> {
    let (rule, severity) = if size > config.block_size {
        ("file-over-block-size", Severity::Block)
    } else if size > config.warn_size {
        ("file-over-warn-size", Severity::Warn)
    } else {
        return None;
    };
    let mib = size as f64 / (1024.0 * 1024.0);
    Some(Finding {
        check: Check::LargeFiles,
        rule,
        severity,
        path: file.path.clone(),
        line: None,
        masked: None,
        message: format!("{} is {mib:.1} MiB; consider Git LFS", file.path.display()),
        fingerprint: fingerprint(rule, &file.path, b""),
    })
}

/// Checks what is staged. Findings whose fingerprint is in `allowed` are left out.
pub fn check_staged(
    runner: &GitRunner,
    cwd: &Path,
    config: &GuardConfig,
    allowed: &HashSet<String>,
    cancel: &CancelToken,
) -> Result<Report, GuardError> {
    check(runner, cwd, &DiffTarget::Staged, config, allowed, cancel)
}

/// Checks what `to` has that `from` didn't, the way a push of those commits would send it.
pub fn check_range(
    runner: &GitRunner,
    cwd: &Path,
    from: &str,
    to: &str,
    config: &GuardConfig,
    allowed: &HashSet<String>,
    cancel: &CancelToken,
) -> Result<Report, GuardError> {
    // From where the two parted, so what only `from` changed since is not read as something `to` adds.
    let base = runner.run(&GitCommand::read(["merge-base", from, to]), cwd, cancel)?;
    let target = DiffTarget::Between {
        from: String::from_utf8_lossy(&base.stdout).trim().to_owned(),
        to: to.to_owned(),
    };
    check(runner, cwd, &target, config, allowed, cancel)
}

fn check(
    runner: &GitRunner,
    cwd: &Path,
    target: &DiffTarget,
    config: &GuardConfig,
    allowed: &HashSet<String>,
    cancel: &CancelToken,
) -> Result<Report, GuardError> {
    let diff = read_diff(
        runner,
        cwd,
        target,
        DiffOptions {
            context_lines: 0,
            ..DiffOptions::default()
        },
        &[],
        cancel,
    )?;
    let mut findings = Vec::new();

    for entry in &diff.files {
        let file = &entry.file;
        if file.status == FileStatus::Deleted || file.is_submodule() {
            continue;
        }
        if config.sensitive_files {
            if let Some((rule, severity)) = sensitive_name(&file.path) {
                findings.push(Finding {
                    check: Check::SensitiveFiles,
                    rule,
                    severity,
                    path: file.path.clone(),
                    line: None,
                    masked: None,
                    message: format!("{} should not be committed", file.path.display()),
                    fingerprint: fingerprint(rule, &file.path, b""),
                });
            }
        }
        for hunk in &entry.hunks {
            for line in hunk.lines.iter().filter(|l| l.kind == LineKind::Added) {
                let number = line.new_number;
                if config.conflict_markers && is_conflict_marker(&line.text) {
                    findings.push(Finding {
                        check: Check::ConflictMarkers,
                        rule: "conflict-marker",
                        severity: Severity::Block,
                        path: file.path.clone(),
                        line: number,
                        masked: None,
                        message: "a conflict marker is left in the file".to_owned(),
                        fingerprint: fingerprint("conflict-marker", &file.path, &line.text),
                    });
                }
                if config.secrets && line.text.len() <= 16 * 1024 {
                    let text = String::from_utf8_lossy(&line.text);
                    for (rule, what, masked, matched) in scan_line(&text) {
                        findings.push(Finding {
                            check: Check::Secrets,
                            rule,
                            severity: Severity::Block,
                            path: file.path.clone(),
                            line: number,
                            message: format!("this looks like {what}"),
                            masked,
                            fingerprint: fingerprint(rule, &file.path, matched.as_bytes()),
                        });
                    }
                }
            }
        }
    }

    if config.large_files {
        let sized: Vec<(&ChangedFile, &str)> = diff
            .files
            .iter()
            .map(|e| &e.file)
            .filter(|f| f.status != FileStatus::Deleted && !f.is_submodule())
            .filter_map(|f| f.new_object.as_deref().map(|o| (f, o)))
            .collect();
        let objects: Vec<&str> = sized.iter().map(|(_, o)| *o).collect();
        let sizes = blob_sizes(runner, cwd, &objects, cancel)?;
        for ((file, _), size) in sized.iter().zip(sizes) {
            findings.extend(size_finding(file, size, config));
        }
    }

    if config.case_collisions {
        findings.extend(case_collisions(runner, cwd, &diff.files, cancel)?);
    }

    findings.retain(|f| !allowed.contains(&f.fingerprint));
    Ok(Report { findings })
}

/// A path being added (or renamed to) that another path in the index equals except for case.
fn case_collisions(
    runner: &GitRunner,
    cwd: &Path,
    files: &[FileDiff],
    cancel: &CancelToken,
) -> Result<Vec<Finding>, GitError> {
    let added: Vec<&ChangedFile> = files
        .iter()
        .map(|f| &f.file)
        .filter(|f| {
            matches!(
                f.status,
                FileStatus::Added | FileStatus::Renamed | FileStatus::Copied
            )
        })
        .collect();
    if added.is_empty() {
        return Ok(Vec::new());
    }
    let listed = runner.run(&GitCommand::read(["ls-files", "-z"]), cwd, cancel)?;
    let mut by_folded: HashMap<String, Vec<&[u8]>> = HashMap::new();
    for path in listed.stdout.split(|b| *b == 0).filter(|p| !p.is_empty()) {
        by_folded
            .entry(String::from_utf8_lossy(path).to_lowercase())
            .or_default()
            .push(path);
    }
    let mut out = Vec::new();
    for file in added {
        let folded = file.path.display().to_lowercase();
        let Some(same) = by_folded.get(&folded) else {
            continue;
        };
        if let Some(other) = same.iter().find(|p| **p != file.path.as_bytes()) {
            out.push(Finding {
                check: Check::CaseCollisions,
                rule: "case-collision",
                severity: Severity::Warn,
                path: file.path.clone(),
                line: None,
                masked: None,
                message: format!(
                    "{} differs only in case from {}, which breaks checkouts on macOS and Windows",
                    file.path.display(),
                    String::from_utf8_lossy(other)
                ),
                fingerprint: fingerprint("case-collision", &file.path, other),
            });
        }
    }
    Ok(out)
}
