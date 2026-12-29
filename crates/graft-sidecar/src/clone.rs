// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! `graft.clone` and `graft.init`, and what their screens start from. None of them needs an open repository.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, PoisonError};
use std::time::Duration;

use graft_core::clone::{clone, init, CloneError, CloneOptions, InitOptions};
use graft_core::git::{CancelToken, GitRunner};
use graft_core::ignore::template_names;
use graft_core::profile::{home, Repository};
use graft_core::sync::{Progress, SyncError};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::progress_json;
use crate::profile::Store;
use crate::server::{Context, Server};
use crate::wire::{CloneCancelParams, CloneParams, InitParams};

impl From<CloneError> for RpcError {
    fn from(failure: CloneError) -> Self {
        let text = failure.to_string();
        let (class, code) = match failure {
            CloneError::Git(e) => return e.into(),
            CloneError::Auth { stderr } => return SyncError::Auth { stderr }.into(),
            CloneError::Url
            | CloneError::Relative
            | CloneError::Branch(_)
            | CloneError::Template(_) => return RpcError::params(text),
            CloneError::NotEmpty(_) => (error::CONFLICT, "GIT-R-CLONE-NOTEMPTY"),
            CloneError::Repository(_) => (error::CONFLICT, "GIT-R-INIT-EXISTS"),
            CloneError::Io(_) => (error::CONFLICT, "GIT-R-CLONE-IO"),
        };
        RpcError::new(class, code, text)
    }
}

/// A path as the user typed it: `~` is their home folder.
fn typed(folder: &str) -> PathBuf {
    let rest = if folder == "~" {
        Some("")
    } else {
        folder.strip_prefix("~/")
    };
    match (rest, home()) {
        (Some(rest), Some(home)) => home.join(rest),
        _ => PathBuf::from(folder),
    }
}

/// git with a profile's file included from its first command, so the first fetch already uses the profile's
/// identity and SSH key.
fn with_profile(
    runner: &GitRunner,
    profile: Option<&(Store, String)>,
) -> Result<GitRunner, RpcError> {
    let Some((store, id)) = profile else {
        return Ok(runner.clone());
    };
    let file = store.with(|profiles| profiles.get(id).map(|_| profiles.config_path(id)))?;
    Ok(runner
        .clone()
        .with_env("GIT_CONFIG_COUNT", "1")
        .with_env("GIT_CONFIG_KEY_0", "include.path")
        .with_env("GIT_CONFIG_VALUE_0", file))
}

/// Pins the new repository to the profile it was made with, so later commits keep that identity.
fn pin(
    runner: &GitRunner,
    folder: &Path,
    profile: Option<&(Store, String)>,
    cancel: &CancelToken,
) -> Result<(), RpcError> {
    let Some((store, id)) = profile else {
        return Ok(());
    };
    let repository = Repository {
        runner,
        cwd: folder,
        cancel,
    };
    Ok(store.with(|profiles| repository.pin(profiles, Some(id)))?)
}

impl Server {
    fn chosen(&self, id: Option<String>) -> Result<Option<(Store, String)>, RpcError> {
        id.filter(|id| !id.is_empty())
            .map(|id| Ok((self.profile_store()?, id)))
            .transpose()
    }

    /// The profiles with their clone folders, and the `.gitignore` templates.
    pub(crate) async fn clone_defaults(&self) -> Result<Value, RpcError> {
        let profiles = match self.profile_store() {
            Ok(store) => store.with(|profiles| profiles.list())?,
            Err(_) => Vec::new(),
        };
        let profiles: Vec<Value> = profiles
            .iter()
            .map(|p| json!({ "id": p.id, "name": p.name, "cloneFolder": p.clone_folder }))
            .collect();
        Ok(json!({ "profiles": profiles, "gitignores": template_names() }))
    }

    pub(crate) async fn clone_repository(
        self: &Arc<Self>,
        p: CloneParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let profile = self.chosen(p.profile)?;
        let folder = typed(&p.folder);
        let options = CloneOptions {
            depth: p.options.depth,
            single_branch: p.options.single_branch,
            submodules: p.options.submodules,
            blobless: p.options.blobless,
        };
        let runner = with_profile(self.sessions.runner(), profile.as_ref())?;
        let (token, notifier) = (p.progress_token, ctx.clone());
        let url = p.url;

        // Stopped by the request's cancel, by `graft.clone.cancel` or by the job's Cancel in Croft. It is not the
        // request's own token, which would answer before the half-made folder is gone.
        let stop = CancelToken::new();
        let operation = p.operation.map(|id| format!("op:{id}"));
        // Named after the folder: the address may hold a password.
        let name = folder.file_name().map(|n| n.to_string_lossy().into_owned());
        let title = format!("Cloning {}", name.as_deref().unwrap_or("a repository"));
        let job = self.start_job(&title).await;
        let keys: Vec<String> = operation
            .into_iter()
            .chain(job.iter().map(|job| format!("job:{job}")))
            .collect();
        for key in &keys {
            self.running().insert(key.clone(), stop.clone());
        }
        let watch = {
            let (request, stop) = (ctx.cancel.clone(), stop.clone());
            tokio::spawn(async move {
                while !request.is_cancelled() {
                    tokio::time::sleep(Duration::from_millis(20)).await;
                }
                stop.cancel();
            })
        };
        let (reporter, update) = (ctx.clone(), job.clone());
        let done = blocking(move || {
            let shown = Mutex::new((String::new(), None));
            let cancel = stop;
            let on_progress: Arc<dyn Fn(Progress) + Send + Sync> = Arc::new(move |p| {
                notifier.progress(&token, progress_json(&p));
                let Some(job) = &update else { return };
                // git reports far more often than anyone reads.
                let mut shown = shown.lock().unwrap_or_else(PoisonError::into_inner);
                let now = (p.phase.clone(), p.percent);
                if *shown == now {
                    return;
                }
                *shown = now;
                let mut params = json!({ "token": job, "message": p.phase });
                if let Some(percent) = p.percent {
                    params["fraction"] = json!(f64::from(percent) / 100.0);
                }
                reporter.notify_request("jobs.update", params);
            });
            clone(&runner, &url, &folder, &options, Some(on_progress), &cancel)?;
            pin(&runner, &folder, profile.as_ref(), &cancel)?;
            Ok(json!({ "folder": folder.to_string_lossy() }))
        })
        .await;
        watch.abort();
        for key in &keys {
            self.running().remove(key);
        }
        if let Some(job) = job {
            ctx.notify_request("jobs.finish", json!({ "token": job }));
        }
        done
    }

    pub(crate) fn running(&self) -> std::sync::MutexGuard<'_, HashMap<String, CancelToken>> {
        self.stoppable
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
    }

    pub(crate) fn stop_clone(&self, key: &str) {
        if let Some(stop) = self.running().get(key) {
            stop.cancel();
        }
    }

    /// Stops the clone a view started, by the id it gave.
    pub(crate) fn clone_cancel(&self, p: CloneCancelParams) -> Value {
        self.stop_clone(&format!("op:{}", p.operation));
        Value::Null
    }

    /// Croft's list of running work, so the work is seen after the view or the project changes.
    pub(crate) async fn start_job(&self, title: &str) -> Option<String> {
        let answer = self
            .host_request(
                "jobs.start",
                json!({ "title": title, "cancellable": true }),
                Duration::from_secs(2),
            )
            .await
            .ok()?;
        answer.get("token")?.as_str().map(str::to_owned)
    }

    pub(crate) async fn init_repository(
        self: &Arc<Self>,
        p: InitParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let profile = self.chosen(p.profile)?;
        let folder = if p.folder.starts_with("croft://") {
            self.resolve_root(&p.folder).await?
        } else {
            typed(&p.folder)
        };
        let options = InitOptions {
            branch: p.options.branch.filter(|b| !b.is_empty()),
            gitignore: p.options.gitignore.filter(|g| !g.is_empty()),
            readme: p.options.readme,
            first_commit: p.options.first_commit,
        };
        let runner = with_profile(self.sessions.runner(), profile.as_ref())?;
        let cancel = ctx.cancel.clone();
        blocking(move || {
            init(&runner, &folder, &options, &cancel)?;
            pin(&runner, &folder, profile.as_ref(), &cancel)?;
            Ok(json!({ "folder": folder.to_string_lossy() }))
        })
        .await
    }
}

async fn blocking(
    job: impl FnOnce() -> Result<Value, RpcError> + Send + 'static,
) -> Result<Value, RpcError> {
    tokio::task::spawn_blocking(job)
        .await
        .map_err(|_| RpcError::internal("a blocking task failed"))?
}
