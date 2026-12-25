// SPDX-License-Identifier: GPL-3.0-or-later
// Copyright (C) 2026 Graft contributors

//! The `graft.profile.*` methods (Profiles).

use std::path::PathBuf;
use std::sync::{Arc, Mutex, PoisonError};

use graft_core::profile::{Profile, ProfileError, Profiles, Repository, Rule};
use graft_core::session::{Session, Writer};
use serde_json::{json, Value};

use crate::error::{self, RpcError};
use crate::methods::{read, write};
use crate::server::{Context, Server};
use crate::wire::*;

/// Where the profiles are kept. The lock keeps two repositories' queues from writing the files at once.
#[derive(Clone)]
pub(crate) struct Store(Arc<Mutex<Profiles>>);

pub(crate) fn home() -> Option<PathBuf> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    set("HOME")
        .or_else(|| set("USERPROFILE"))
        .map(PathBuf::from)
}

/// `~/.config/graft` and the user's `~/.gitconfig`, as this process sees them.
pub(crate) fn default_places() -> Option<(PathBuf, PathBuf)> {
    let set = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty());
    let home = home()?;
    let global = set("GIT_CONFIG_GLOBAL").map_or_else(|| home.join(".gitconfig"), PathBuf::from);
    Some((home.join(".config").join("graft"), global))
}

impl From<ProfileError> for RpcError {
    fn from(failure: ProfileError) -> Self {
        let text = failure.to_string();
        let code = match failure {
            ProfileError::Git(e) => return e.into(),
            ProfileError::Invalid(_) => return RpcError::params(text),
            ProfileError::Gone => {
                return RpcError::new(error::NOT_FOUND, "GIT-R-PROFILE-GONE", text)
            }
            ProfileError::Newer => "GIT-R-PROFILE-NEWER",
            ProfileError::Block => "GIT-R-PROFILE-BLOCK",
            ProfileError::Changed => "GIT-R-PROFILE-CHANGED",
            ProfileError::Io(_) | ProfileError::Json(_) => "GIT-R-PROFILE-FILE",
        };
        RpcError::new(error::CONFLICT, code, text)
    }
}

impl Store {
    pub(crate) fn new(dir: PathBuf, global: PathBuf) -> Self {
        Store(Arc::new(Mutex::new(Profiles { dir, global })))
    }

    fn with<T>(&self, job: impl FnOnce(&Profiles) -> T) -> T {
        job(&self.0.lock().unwrap_or_else(PoisonError::into_inner))
    }
}

fn repository<'a>(w: &'a Writer<'_>) -> Repository<'a> {
    Repository {
        runner: w.runner(),
        cwd: w.cwd(),
        cancel: w.cancel_token(),
    }
}

fn state(profiles: &Profiles, w: &Writer<'_>) -> Result<Value, ProfileError> {
    let identity = repository(w).identity(profiles);
    Ok(json!({
        "profiles": profiles.list()?,
        "identity": {
            "profile": identity.profile,
            "pinned": identity.pinned,
            "userName": identity.user_name,
            "userEmail": identity.user_email,
            "overridden": identity.overridden,
        },
        "pending": profiles.change()?.map(|c| json!({ "before": c.before, "after": c.after })),
    }))
}

/// An id from the name, not one another profile already has.
fn new_id(name: &str, taken: &[Profile]) -> String {
    let slug: String = name
        .to_ascii_lowercase()
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .take(32)
        .collect();
    let slug = slug.trim_matches('-');
    let slug = if slug.is_empty() { "profile" } else { slug };
    let free = |id: &String| !taken.iter().any(|p| &p.id == id);
    std::iter::once(slug.to_owned())
        .chain((2..).map(|n| format!("{slug}-{n}")))
        .find(free)
        .unwrap_or_default()
}

impl Server {
    fn profile_store(&self) -> Result<Store, RpcError> {
        self.profiles.get().cloned().ok_or_else(|| {
            RpcError::new(
                error::CONFLICT,
                "GIT-R-PROFILE-NOHOME",
                "Graft cannot find your home folder".to_owned(),
            )
        })
    }

    /// A change to the profiles or to the repository's pin, queued with the repository's other writes.
    async fn profile_change(
        self: &Arc<Self>,
        session: Arc<Session>,
        ctx: &Context,
        job: impl FnOnce(&Profiles, &Writer<'_>) -> Result<(), ProfileError> + Send + 'static,
    ) -> Result<Value, RpcError> {
        let store = self.profile_store()?;
        write(session, ctx, move |w| {
            store.with(|profiles| {
                job(profiles, w)?;
                Ok(state(profiles, w)?)
            })
        })
        .await
    }

    pub(crate) async fn profile_list(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let store = self.profile_store()?;
        let session = self.session(&p.root)?;
        read(session, ctx, move |r| {
            store.with(|profiles| Ok(state(profiles, r)?))
        })
        .await
    }

    pub(crate) async fn profile_save(
        self: &Arc<Self>,
        p: ProfileSaveParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        let rules: Vec<Rule> = p.profile.rules;
        let mut profile = Profile {
            id: p.profile.id.unwrap_or_default(),
            name: p.profile.name,
            user_name: p.profile.user_name,
            user_email: p.profile.user_email,
            signing: p.profile.signing,
            signing_key: p.profile.signing_key,
            ssh_key: p.profile.ssh_key,
            rules,
            ..Profile::default()
        };
        self.profile_change(session, ctx, move |profiles, _| {
            if profile.id.is_empty() {
                profile.id = new_id(&profile.name, &profiles.list()?);
            }
            profiles.save(&profile)
        })
        .await
    }

    pub(crate) async fn profile_delete(
        self: &Arc<Self>,
        p: ProfileParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.profile_change(session, ctx, move |profiles, _| profiles.delete(&p.id))
            .await
    }

    pub(crate) async fn profile_apply(
        self: &Arc<Self>,
        p: ProfileApplyParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.profile_change(session, ctx, move |profiles, _| profiles.apply(&p.before))
            .await
    }

    pub(crate) async fn profile_pin(
        self: &Arc<Self>,
        p: ProfilePinParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.profile_change(session, ctx, move |profiles, w| {
            repository(w).pin(profiles, p.id.as_deref())
        })
        .await
    }

    pub(crate) async fn profile_drop_local(
        self: &Arc<Self>,
        p: RootParams,
        ctx: &Context,
    ) -> Result<Value, RpcError> {
        let session = self.session(&p.root)?;
        self.profile_change(session, ctx, |_, w| repository(w).drop_local_identity())
            .await
    }
}
