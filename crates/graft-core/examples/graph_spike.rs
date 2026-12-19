// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! S0-6 spike (ADR-31), throwaway: measures the lane layout on a big repository and serves rows to the
//! canvas view in `views/spike-graph/` the way `graft.graph` will (windows of `from` and `count`).
//!
//! ```text
//! cargo run --release --example graph_spike -- gen   <repo-dir> 500000
//! cargo run --release --example graph_spike -- serve <repo-dir> views/spike-graph [--commit-graph] [--port 8099]
//! ```
//!
//! `serve` runs the first-rows read (`git log --topo-order -n 200`), then the full read, laying commits out as
//! they are parsed, and prints the times. Everything git runs through `GitRunner`, in a sandbox.

use std::collections::HashMap;
use std::fmt::Write as _;
use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::{Arc, Mutex};
use std::time::Instant;

use graft_core::git::{CancelToken, GitCommand, GitRunner};
use graft_core::graph::{Kind, LaneLayout};
use graft_core::testing::Sandbox;

type Hash = [u8; 20];

/// `git log` fields, all NUL-terminated; `-z` adds one more NUL after each commit.
const LOG_FORMAT: &str = "--format=%H%x00%P%x00%an%x00%at%x00%s%x00";
const FIRST_ROWS: usize = 200;

fn main() {
    let args: Vec<String> = std::env::args().skip(1).collect();
    match args.first().map(String::as_str) {
        Some("gen") => generate(Path::new(&args[1]), args[2].parse().expect("commit count")),
        Some("serve") => {
            let commit_graph = args.iter().any(|a| a == "--commit-graph");
            let port = args
                .iter()
                .position(|a| a == "--port")
                .map_or(8099, |i| args[i + 1].parse().expect("port"));
            serve(Path::new(&args[1]), Path::new(&args[2]), commit_graph, port);
        }
        _ => eprintln!("usage: graph_spike gen <dir> <commits> | serve <dir> <view-dir> [--commit-graph] [--port N]"),
    }
}

// ---------------------------------------------------------------- generator

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        self.0
    }

    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
}

struct Branch {
    name: String,
    tip: usize,
    left: usize,
}

/// A deterministic history shaped like a busy project: a mainline, up to a dozen live feature branches (a few
/// of them long-running), merges back, the occasional octopus, and unmerged leftovers. Written with
/// `git fast-import`, so 500k commits take seconds. Commits have empty trees: only the graph matters here.
fn generate(dir: &Path, commits: usize) {
    std::fs::create_dir_all(dir).unwrap();
    let sandbox = Sandbox::new();
    let runner = sandbox.runner();
    let cancel = CancelToken::new();
    runner
        .run(
            &GitCommand::write(["init", "--quiet", "--bare", "--initial-branch=main"]),
            dir,
            &cancel,
        )
        .unwrap();

    let mut rng = Rng(0x9E37_79B9_7F4A_7C15);
    let mut stream = String::with_capacity(commits * 160);
    let mut main_marks: Vec<usize> = Vec::new();
    let mut branches: Vec<Branch> = Vec::new();
    let mut merged = 0usize;
    let mut octopus = 0usize;
    let mut next_branch = 0usize;
    for mark in 1..=commits {
        let author = rng.below(40);
        let time = 1_600_000_000 + mark * 60;
        let roll = rng.below(100);
        let finished = branches.iter().position(|b| b.left == 0);
        // (ref, first commit's `from`, merged marks)
        let (reference, from, merges): (String, Option<usize>, Vec<usize>) =
            if let (Some(i), true) = (finished, roll < 30 && !main_marks.is_empty()) {
                let mut merges = vec![branches.remove(i).tip];
                if rng.below(40) == 0 {
                    if let Some(j) = branches.iter().position(|b| b.left == 0) {
                        merges.push(branches.remove(j).tip);
                        octopus += 1;
                    }
                }
                merged += merges.len();
                main_marks.push(mark);
                ("refs/heads/main".into(), None, merges)
            } else if branches.len() < 12 && roll < 8 && !main_marks.is_empty() {
                let base = main_marks[main_marks.len() - 1 - rng.below(main_marks.len().min(2000))];
                let long = rng.below(25) == 0;
                let left = if long {
                    500 + rng.below(3000)
                } else {
                    1 + rng.below(30)
                };
                next_branch += 1;
                let name = format!("refs/heads/topic/{next_branch}");
                branches.push(Branch {
                    name: name.clone(),
                    tip: mark,
                    left,
                });
                (name, Some(base), Vec::new())
            } else if !branches.is_empty() && roll < 70 {
                let pick: Vec<usize> = (0..branches.len())
                    .filter(|&i| branches[i].left > 0)
                    .collect();
                if pick.is_empty() {
                    main_marks.push(mark);
                    ("refs/heads/main".into(), None, Vec::new())
                } else {
                    let b = &mut branches[pick[rng.below(pick.len())]];
                    b.tip = mark;
                    b.left -= 1;
                    (b.name.clone(), None, Vec::new())
                }
            } else {
                main_marks.push(mark);
                ("refs/heads/main".into(), None, Vec::new())
            };
        let message = format!("commit {mark}: change {}", rng.below(1_000_000));
        writeln!(stream, "commit {reference}\nmark :{mark}").unwrap();
        writeln!(
            stream,
            "author Author {author} <a{author}@example.invalid> {time} +0000"
        )
        .unwrap();
        writeln!(
            stream,
            "committer Author {author} <a{author}@example.invalid> {time} +0000"
        )
        .unwrap();
        writeln!(stream, "data {}\n{message}", message.len()).unwrap();
        if let Some(base) = from {
            writeln!(stream, "from :{base}").unwrap();
        }
        for m in merges {
            writeln!(stream, "merge :{m}").unwrap();
        }
        stream.push('\n');
    }
    let started = Instant::now();
    runner
        .run(
            &GitCommand::write(["fast-import", "--quiet", "--done"]).with_input(stream + "done\n"),
            dir,
            &cancel,
        )
        .unwrap();
    let count = runner
        .run(
            &GitCommand::read(["rev-list", "--count", "--all"]),
            dir,
            &cancel,
        )
        .unwrap();
    let refs = runner
        .run(
            &GitCommand::read(["for-each-ref", "--format=x"]),
            dir,
            &cancel,
        )
        .unwrap();
    println!(
        "generated {} commits, {} refs, {merged} merged branch tips ({octopus} octopus), {} branches left open, \
         fast-import {} ms",
        String::from_utf8_lossy(&count.stdout).trim(),
        String::from_utf8_lossy(&refs.stdout).lines().count(),
        branches.len(),
        started.elapsed().as_millis()
    );
}

// ------------------------------------------------------------------- state

#[derive(Default)]
struct Timings {
    commit_graph_ms: Option<u128>,
    first_rows_ms: Option<u128>,
    first_rows_git_ms: Option<u128>,
    full_git_ms: Option<u128>,
    full_layout_ms: Option<u128>,
    full_ms: Option<u128>,
    prefix_matches: Option<bool>,
    rss_mb: Option<u64>,
}

struct State {
    layout: LaneLayout<Hash>,
    hashes: Vec<Hash>,
    author_of: Vec<u32>,
    authors: Vec<String>,
    author_ids: HashMap<Vec<u8>, u32>,
    times: Vec<u32>,
    subject_end: Vec<u32>,
    subjects: Vec<u8>,
    done: bool,
}

impl State {
    fn new(done: bool) -> Self {
        Self {
            layout: LaneLayout::new(),
            hashes: Vec::new(),
            author_of: Vec::new(),
            authors: Vec::new(),
            author_ids: HashMap::new(),
            times: Vec::new(),
            subject_end: Vec::new(),
            subjects: Vec::new(),
            done,
        }
    }

    /// Parses `git log -z` output and lays each commit out as it goes.
    fn ingest(&mut self, bytes: &[u8]) {
        let mut fields = bytes.split(|b| *b == 0);
        while let (Some(id), Some(parents), Some(author), Some(time), Some(subject), Some(_end)) = (
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
            fields.next(),
        ) {
            if id.is_empty() {
                break;
            }
            let id = parse_hash(id);
            let parents: Vec<Hash> = parents
                .split(|b| *b == b' ')
                .filter(|p| !p.is_empty())
                .map(parse_hash)
                .collect();
            self.layout.next(id, &parents);
            self.hashes.push(id);
            let author_id = match self.author_ids.get(author) {
                Some(id) => *id,
                None => {
                    let id = self.authors.len() as u32;
                    self.authors
                        .push(String::from_utf8_lossy(author).into_owned());
                    self.author_ids.insert(author.to_vec(), id);
                    id
                }
            };
            self.author_of.push(author_id);
            self.times
                .push(std::str::from_utf8(time).unwrap().parse().unwrap());
            self.subjects.extend_from_slice(subject);
            self.subject_end.push(self.subjects.len() as u32);
        }
    }

    fn subject(&self, row: usize) -> &[u8] {
        let start = if row == 0 {
            0
        } else {
            self.subject_end[row - 1] as usize
        };
        &self.subjects[start..self.subject_end[row] as usize]
    }
}

fn parse_hash(hex: &[u8]) -> Hash {
    let nibble = |c: u8| match c {
        b'0'..=b'9' => c - b'0',
        b'a'..=b'f' => c - b'a' + 10,
        _ => panic!("not a hex digit: {c}"),
    };
    let mut out = [0u8; 20];
    for (i, pair) in hex.chunks(2).take(20).enumerate() {
        out[i] = nibble(pair[0]) << 4 | nibble(pair[1]);
    }
    out
}

fn rss_mb() -> u64 {
    let out = Command::new("ps")
        .args(["-o", "rss=", "-p", &std::process::id().to_string()])
        .output()
        .ok();
    out.and_then(|o| {
        String::from_utf8_lossy(&o.stdout)
            .trim()
            .parse::<u64>()
            .ok()
    })
    .map_or(0, |kb| kb / 1024)
}

// ------------------------------------------------------------------ serving

struct Shared {
    state: Mutex<Arc<State>>,
    timings: Mutex<Timings>,
    view_dir: PathBuf,
}

fn serve(repo: &Path, view_dir: &Path, commit_graph: bool, port: u16) {
    let sandbox = Sandbox::new();
    let runner = sandbox.runner().clone();
    let shared = Arc::new(Shared {
        state: Mutex::new(Arc::new(State::new(false))),
        timings: Mutex::new(Timings::default()),
        view_dir: view_dir.to_path_buf(),
    });
    let listener = TcpListener::bind(("127.0.0.1", port)).expect("bind");
    println!("http://127.0.0.1:{port}/  (repo {})", repo.display());
    {
        let shared = shared.clone();
        let repo = repo.to_path_buf();
        std::thread::spawn(move || load(&runner, &repo, commit_graph, &shared));
    }
    for stream in listener.incoming().flatten() {
        let shared = shared.clone();
        std::thread::spawn(move || {
            let _ = handle(stream, &shared);
        });
    }
}

fn log_command(limit: Option<usize>) -> GitCommand {
    let mut args = vec![
        "log".to_owned(),
        "--topo-order".into(),
        LOG_FORMAT.into(),
        "-z".into(),
        "--all".into(),
    ];
    if let Some(n) = limit {
        args.push(format!("-n{n}"));
    }
    GitCommand::read(args)
}

fn load(runner: &GitRunner, repo: &Path, commit_graph: bool, shared: &Shared) {
    let cancel = CancelToken::new();
    if commit_graph {
        let started = Instant::now();
        runner
            .run(
                &GitCommand::write(["commit-graph", "write", "--reachable", "--changed-paths"]),
                repo,
                &cancel,
            )
            .unwrap();
        shared.timings.lock().unwrap().commit_graph_ms = Some(started.elapsed().as_millis());
    }

    // First rows: what the view shows before the whole history is read.
    let started = Instant::now();
    let out = runner
        .run(&log_command(Some(FIRST_ROWS)), repo, &cancel)
        .unwrap();
    let git_ms = started.elapsed().as_millis();
    let mut first = State::new(false);
    first.ingest(&out.stdout);
    let first_ms = started.elapsed().as_millis();
    {
        let mut t = shared.timings.lock().unwrap();
        t.first_rows_git_ms = Some(git_ms);
        t.first_rows_ms = Some(first_ms);
    }
    let first_hashes = first.hashes.clone();
    *shared.state.lock().unwrap() = Arc::new(first);
    println!("first {FIRST_ROWS} rows: {first_ms} ms (git {git_ms} ms)");

    // The whole history.
    let started = Instant::now();
    let out = runner.run(&log_command(None), repo, &cancel).unwrap();
    let git_ms = started.elapsed().as_millis();
    let layout_started = Instant::now();
    let mut full = State::new(true);
    full.ingest(&out.stdout);
    drop(out);
    let layout_ms = layout_started.elapsed().as_millis();
    let full_ms = started.elapsed().as_millis();
    let rows = full.layout.row_count();
    let prefix = full.hashes.iter().zip(&first_hashes).all(|(a, b)| a == b);
    let edges: usize = (0..rows).map(|i| full.layout.row(i).edges.len()).sum();
    println!(
        "full: {rows} rows, {} lanes wide, {edges} edges; git {git_ms} ms + parse and layout {layout_ms} ms = {full_ms} ms; \
         first rows are the prefix of the full order: {prefix}",
        full.layout.widest()
    );
    *shared.state.lock().unwrap() = Arc::new(full);
    let mut t = shared.timings.lock().unwrap();
    t.full_git_ms = Some(git_ms);
    t.full_layout_ms = Some(layout_ms);
    t.full_ms = Some(full_ms);
    t.prefix_matches = Some(prefix);
    t.rss_mb = Some(rss_mb());
    println!(
        "resident memory after the full layout: {} MB",
        t.rss_mb.unwrap()
    );
}

fn handle(mut stream: TcpStream, shared: &Shared) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut line = String::new();
    reader.read_line(&mut line)?;
    let target = line.split_whitespace().nth(1).unwrap_or("/").to_owned();
    loop {
        let mut header = String::new();
        if reader.read_line(&mut header)? <= 2 {
            break;
        }
    }
    let (path, query) = target.split_once('?').unwrap_or((&target, ""));
    let param = |name: &str| -> usize {
        query
            .split('&')
            .filter_map(|kv| kv.split_once('='))
            .find(|(k, _)| *k == name)
            .and_then(|(_, v)| v.parse().ok())
            .unwrap_or(0)
    };
    let (status, content_type, body): (&str, &str, Vec<u8>) = match path {
        "/status" => (
            "200 OK",
            "application/json",
            status_json(shared).into_bytes(),
        ),
        "/rows" => {
            let state = shared.state.lock().unwrap().clone();
            (
                "200 OK",
                "application/json",
                rows_json(&state, param("from"), param("count")).into_bytes(),
            )
        }
        _ => {
            let name = if path == "/" {
                "index.html"
            } else {
                path.trim_start_matches('/')
            };
            let file = shared.view_dir.join(name);
            match (name.contains(".."), std::fs::read(&file)) {
                (false, Ok(bytes)) => {
                    let ct = if name.ends_with(".js") {
                        "text/javascript"
                    } else if name.ends_with(".html") {
                        "text/html; charset=utf-8"
                    } else {
                        "application/octet-stream"
                    };
                    ("200 OK", ct, bytes)
                }
                _ => ("404 Not Found", "text/plain", b"not found".to_vec()),
            }
        }
    };
    write!(
        stream,
        "HTTP/1.1 {status}\r\nContent-Type: {content_type}\r\nContent-Length: {}\r\nCache-Control: no-store\r\nConnection: close\r\n\r\n",
        body.len()
    )?;
    stream.write_all(&body)
}

fn opt(v: Option<u128>) -> String {
    v.map_or("null".to_owned(), |v| v.to_string())
}

fn status_json(shared: &Shared) -> String {
    let state = shared.state.lock().unwrap().clone();
    let t = shared.timings.lock().unwrap();
    let authors: Vec<String> = state
        .authors
        .iter()
        .map(|a| json_string(a.as_bytes()))
        .collect();
    format!(
        "{{\"rows\":{},\"done\":{},\"widest\":{},\"commitGraphMs\":{},\"firstRowsMs\":{},\"firstRowsGitMs\":{},\
         \"fullGitMs\":{},\"fullLayoutMs\":{},\"fullMs\":{},\"prefixMatches\":{},\"rssMb\":{},\"authors\":[{}]}}",
        state.layout.row_count(),
        state.done,
        state.layout.widest(),
        opt(t.commit_graph_ms),
        opt(t.first_rows_ms),
        opt(t.first_rows_git_ms),
        opt(t.full_git_ms),
        opt(t.full_layout_ms),
        opt(t.full_ms),
        t.prefix_matches.map_or("null".to_owned(), |b| b.to_string()),
        t.rss_mb.map_or("null".to_owned(), |m| m.to_string()),
        authors.join(",")
    )
}

/// The `graft.graph` window: rows `from..from+count` with their edges, and the pass-through runs that touch them.
fn rows_json(state: &State, from: usize, count: usize) -> String {
    let total = state.layout.row_count();
    let end = (from + count.min(2000)).min(total);
    let mut out = String::with_capacity(count * 200);
    write!(out, "{{\"from\":{from},\"total\":{total},\"rows\":[").unwrap();
    for i in from.min(total)..end {
        let row = state.layout.row(i);
        if i > from {
            out.push(',');
        }
        let hash: String = state.hashes[i].iter().map(|b| format!("{b:02x}")).collect();
        write!(
            out,
            "{{\"i\":{i},\"lane\":{},\"color\":{},\"width\":{},\"h\":\"{hash}\",\"a\":{},\"t\":{},\"s\":{},\"e\":[",
            row.lane,
            row.color,
            row.width,
            state.author_of[i],
            state.times[i],
            json_string(state.subject(i))
        )
        .unwrap();
        for (n, e) in row.edges.iter().enumerate() {
            if n > 0 {
                out.push(',');
            }
            let kind = u8::from(e.kind() == Kind::Bottom);
            write!(out, "[{kind},{},{},{}]", e.from(), e.to(), e.color()).unwrap();
        }
        out.push_str("]}");
    }
    out.push_str("],\"runs\":[");
    if from < end {
        for (n, r) in state.layout.runs_between(from, end - 1).iter().enumerate() {
            if n > 0 {
                out.push(',');
            }
            write!(out, "[{},{},{},{}]", r.lane, r.first, r.last, r.color).unwrap();
        }
    }
    out.push_str("]}");
    out
}

fn json_string(bytes: &[u8]) -> String {
    let text = String::from_utf8_lossy(bytes);
    let mut out = String::with_capacity(text.len() + 2);
    out.push('"');
    for c in text.chars() {
        match c {
            '"' => out.push_str("\\\""),
            '\\' => out.push_str("\\\\"),
            c if (c as u32) < 0x20 => write!(out, "\\u{:04x}", c as u32).unwrap(),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}
