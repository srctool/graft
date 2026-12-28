// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! GitHub Projects (v2), read only: the boards of a repository and of its owner, and one board's columns. A token
//! needs `read:project` for any of it.

use serde::Serialize;
use serde_json::{json, Value};

use crate::error::HostError;
use crate::github_client::GitHubClient;
use crate::http::HttpClient;
use crate::model::HostedRepo;

/// Items are read a hundred at a time, and no more than this many times.
const PAGES: usize = 3;

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Project {
    pub id: String,
    pub number: u64,
    pub title: String,
    pub closed: bool,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Card {
    /// `issue`, `pull` or `draft`.
    pub kind: &'static str,
    pub title: String,
    pub number: Option<u64>,
    /// `owner/name` of where an issue or pull request is.
    pub repo: Option<String>,
    pub state: Option<String>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Column {
    pub name: String,
    pub cards: Vec<Card>,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize)]
pub struct Board {
    pub title: String,
    pub columns: Vec<Column>,
    /// Items this account may not see.
    pub hidden: usize,
    /// There are more items than were read.
    pub truncated: bool,
}

fn text(value: &Value) -> String {
    value.as_str().unwrap_or_default().to_owned()
}

fn card(content: &Value) -> Option<Card> {
    let kind = match content["__typename"].as_str()? {
        "Issue" => "issue",
        "PullRequest" => "pull",
        "DraftIssue" => "draft",
        _ => return None,
    };
    Some(Card {
        kind,
        title: text(&content["title"]),
        number: content["number"].as_u64(),
        repo: content["repository"]["nameWithOwner"]
            .as_str()
            .map(str::to_owned),
        state: content["state"].as_str().map(str::to_ascii_lowercase),
    })
}

impl<H: HttpClient> GitHubClient<'_, H> {
    /// The repository's projects, then its owner's others.
    pub async fn projects(&self, repo: &HostedRepo) -> Result<Vec<Project>, HostError> {
        const FIELDS: &str = "projectsV2(first: 50) { nodes { id number title closed } }";
        let query = format!(
            "query($owner: String!, $name: String!) {{ repository(owner: $owner, name: $name) {{ {FIELDS} \
             owner {{ ... on ProjectV2Owner {{ {FIELDS} }} }} }} }}"
        );
        let data = self
            .graphql(&query, json!({ "owner": repo.owner, "name": repo.name }))
            .await?;
        let repository = &data["repository"];
        if repository.is_null() {
            return Err(HostError::NotFound);
        }
        let mut found: Vec<Project> = Vec::new();
        for list in [
            &repository["projectsV2"],
            &repository["owner"]["projectsV2"],
        ] {
            for node in list["nodes"].as_array().into_iter().flatten() {
                let id = text(&node["id"]);
                if id.is_empty() || found.iter().any(|p| p.id == id) {
                    continue;
                }
                found.push(Project {
                    id,
                    number: node["number"].as_u64().unwrap_or(0),
                    title: text(&node["title"]),
                    closed: node["closed"].as_bool().unwrap_or(false),
                });
            }
        }
        Ok(found)
    }

    /// One project by its `Status` field: a column each, in its order, and first what has none.
    pub async fn board(&self, id: &str) -> Result<Board, HostError> {
        let query = "query($id: ID!, $after: String) { node(id: $id) { ... on ProjectV2 { title \
             field(name: \"Status\") { ... on ProjectV2SingleSelectField { options { id name } } } \
             items(first: 100, after: $after) { pageInfo { hasNextPage endCursor } nodes { isArchived \
             fieldValueByName(name: \"Status\") { ... on ProjectV2ItemFieldSingleSelectValue { optionId } } \
             content { __typename ... on Issue { number title state repository { nameWithOwner } } \
             ... on PullRequest { number title state repository { nameWithOwner } } \
             ... on DraftIssue { title } } } } } } }";
        let mut after: Option<String> = None;
        let mut title = String::new();
        let mut options: Vec<(String, String)> = Vec::new();
        let mut columns: Vec<Column> = Vec::new();
        let mut hidden = 0;
        let mut truncated = false;
        for read in 0..PAGES {
            let data = self
                .graphql(query, json!({ "id": id, "after": after }))
                .await?;
            let project = &data["node"];
            if project["items"].is_null() {
                return Err(HostError::NotFound);
            }
            if read == 0 {
                title = text(&project["title"]);
                for option in project["field"]["options"].as_array().into_iter().flatten() {
                    options.push((text(&option["id"]), text(&option["name"])));
                }
                columns = std::iter::once("No status".to_owned())
                    .chain(options.iter().map(|o| o.1.clone()))
                    .map(|name| Column {
                        name,
                        cards: Vec::new(),
                    })
                    .collect();
            }
            let items = &project["items"];
            for item in items["nodes"].as_array().into_iter().flatten() {
                if item["isArchived"] == true {
                    continue;
                }
                let Some(card) = card(&item["content"]) else {
                    hidden += 1;
                    continue;
                };
                let status = item["fieldValueByName"]["optionId"].as_str();
                let at = options
                    .iter()
                    .position(|o| Some(o.0.as_str()) == status)
                    .map_or(0, |i| i + 1);
                columns[at].cards.push(card);
            }
            truncated = items["pageInfo"]["hasNextPage"] == true;
            if !truncated {
                break;
            }
            after = items["pageInfo"]["endCursor"].as_str().map(str::to_owned);
        }
        if columns.first().is_some_and(|c| c.cards.is_empty()) {
            columns.remove(0);
        }
        Ok(Board {
            title,
            columns,
            hidden,
            truncated,
        })
    }
}
