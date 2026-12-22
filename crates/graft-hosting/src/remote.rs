// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! A remote's URL as a repository on a host. Git writes the same repository many ways (`git@host:o/r.git`,
//! `ssh://git@host:22/o/r`, `https://user:token@host/o/r.git`); the parts that are secret (a user, a token) are
//! dropped here and never go further.

use crate::model::HostedRepo;

/// `owner/name` and the host of a remote URL, or `None` when it names no repository (a local path, a URL
/// with no owner).
pub fn parse_remote(url: &str) -> Option<HostedRepo> {
    let url = url.trim();
    let (host, path) = if let Some((scheme, rest)) = url.split_once("://") {
        if !matches!(
            scheme.to_ascii_lowercase().as_str(),
            "https" | "http" | "ssh" | "git"
        ) {
            return None;
        }
        let (authority, path) = rest.split_once('/')?;
        // Drop `user:token@` and a port.
        let host = authority.rsplit_once('@').map_or(authority, |(_, h)| h);
        let host = host.split_once(':').map_or(host, |(h, _)| h);
        (host, path)
    } else {
        // scp-like: `[user@]host:owner/name`. A Windows path (`C:\x`) or a local one has no such shape.
        let (front, path) = url.split_once(':')?;
        if path.starts_with('/') || path.starts_with('\\') || front.contains('/') {
            return None;
        }
        let host = front.rsplit_once('@').map_or(front, |(_, h)| h);
        (host, path)
    };
    if host.is_empty() || !host.contains('.') {
        return None;
    }
    let path = path.trim_matches('/');
    let path = path.strip_suffix(".git").unwrap_or(path);
    let mut parts = path.split('/');
    let owner = parts.next().filter(|p| !p.is_empty())?;
    let name = parts.next().filter(|p| !p.is_empty())?;
    if parts.next().is_some() {
        return None;
    }
    Some(HostedRepo::new(host, owner, name))
}

/// The repository whose change requests and issues Graft lists, among a repository's remotes (name and URL).
/// A fork has `origin` (the fork) and `upstream` (the parent): the parent wins (Pull Requests, edge cases).
/// With no `upstream`, `origin`; with neither, the first remote that names a repository on `host`.
pub fn choose_remote<'a>(
    remotes: impl IntoIterator<Item = (&'a str, &'a str)>,
    host: &str,
) -> Option<HostedRepo> {
    let mut found: Vec<(&str, HostedRepo)> = remotes
        .into_iter()
        .filter_map(|(name, url)| parse_remote(url).map(|r| (name, r)))
        .filter(|(_, r)| r.host.eq_ignore_ascii_case(host))
        .collect();
    found.sort_by(|a, b| a.0.cmp(b.0));
    for preferred in ["upstream", "origin"] {
        if let Some(i) = found.iter().position(|(name, _)| *name == preferred) {
            return Some(found.swap_remove(i).1);
        }
    }
    found.into_iter().next().map(|(_, r)| r)
}
