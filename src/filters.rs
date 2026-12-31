//! Immutable selections over the public catalog. Each artifact and signature
//! lives once, shared by all compatible OS and architecture combinations.
use crate::{download::FileInfo, platform, public::encode, signing, store::*};
use axum::{
    Json,
    extract::Query,
    http::{StatusCode, Uri},
    response::{IntoResponse, Response},
};
use base64ct::{Base64, Encoding};
use serde::{Deserialize, Serialize};
use std::{
    collections::{BTreeMap, HashMap},
    sync::Arc,
};

#[derive(Deserialize)]
#[serde(deny_unknown_fields)]
struct Params {
    os: Option<String>,
    arch: Option<String>,
    installed_sha256: Option<String>,
}

#[derive(Clone, Default, Eq, Hash, PartialEq)]
struct Platform {
    os: Option<String>,
    arch: Option<String>,
}

pub(crate) struct Selection {
    platform: Platform,
    installed: Option<String>,
}
impl Selection {
    pub fn parse(uri: &Uri) -> Result<Self> {
        let Query(params) = Query::<Params>::try_from_uri(uri).map_err(|_| BAD)?;
        if params.os.as_deref().is_some_and(|v| !platform::valid_os(v))
            || params
                .arch
                .as_deref()
                .is_some_and(|v| !platform::valid_arch(v))
            || params
                .installed_sha256
                .as_deref()
                .is_some_and(|v| !signing::valid_digest(v))
        {
            return Err(BAD);
        }
        Ok(Self {
            platform: Platform {
                os: params.os,
                arch: params.arch,
            },
            installed: params.installed_sha256,
        })
    }
}

pub(crate) struct Artifact {
    pub info: FileInfo,
    url: String,
    signature: String,
    platform: Platform,
}
impl Artifact {
    pub fn platform(&self) -> (Option<&str>, Option<&str>) {
        (self.platform.os.as_deref(), self.platform.arch.as_deref())
    }
    pub fn new(
        base: &str,
        path: &str,
        info: FileInfo,
        os: Option<String>,
        arch: Option<String>,
        signature: [u8; 64],
    ) -> Self {
        let encoded = path.split('/').map(encode).collect::<Vec<_>>().join("/");
        Self {
            info,
            url: format!("{base}/{encoded}"),
            signature: Base64::encode_string(&signature),
            platform: Platform { os, arch },
        }
    }
}

#[derive(Default)]
pub(crate) struct Files {
    pub by_path: BTreeMap<String, Arc<Artifact>>,
    groups: HashMap<Platform, Vec<Arc<Artifact>>>,
}
impl Files {
    pub fn insert(&mut self, path: String, item: Artifact) {
        let item = Arc::new(item);
        let p = &item.platform;
        let mut include = |os, arch| {
            self.groups
                .entry(Platform { os, arch })
                .or_default()
                .push(Arc::clone(&item))
        };
        include(None, None);
        if p.os.is_some() {
            include(p.os.clone(), None);
        }
        if p.arch.is_some() {
            include(None, p.arch.clone());
        }
        if p.os.is_some() && p.arch.is_some() {
            include(p.os.clone(), p.arch.clone());
        }
        self.by_path.insert(path, item);
    }

    pub fn respond(&self, version: &str, selection: &Selection) -> Result<Response> {
        let platform = &selection.platform;
        let files = self.groups.get(platform).ok_or(MISSING)?;
        if let [file] = files.as_slice()
            && selection.installed.as_deref() == Some(file.info.digest.as_str())
        {
            return Ok(StatusCode::NO_CONTENT.into_response());
        }
        let files = files
            .iter()
            .map(|f| Entry {
                url: &f.url,
                bytes: f.info.len,
                sha256: &f.info.digest,
                signature: &f.signature,
                os: platform.os.is_none().then_some(f.platform.os.as_deref()),
                arch: platform
                    .arch
                    .is_none()
                    .then_some(f.platform.arch.as_deref()),
            })
            .collect();
        Ok(Json(Release { version, files }).into_response())
    }
}

#[derive(Serialize)]
struct Release<'a> {
    version: &'a str,
    files: Vec<Entry<'a>>,
}
#[derive(Serialize)]
struct Entry<'a> {
    url: &'a str,
    bytes: u64,
    sha256: &'a str,
    signature: &'a str,
    // Missing means the requester already specified this dimension.
    // JSON null means it is unknown for this particular file.
    #[serde(skip_serializing_if = "Option::is_none")]
    os: Option<Option<&'a str>>,
    #[serde(skip_serializing_if = "Option::is_none")]
    arch: Option<Option<&'a str>>,
}

pub(crate) struct Pointer {
    pub target: String,
    locked: bool,
    compatible: HashMap<Platform, String>,
}
impl Pointer {
    pub fn new(target: String, locked: bool) -> Self {
        Self {
            target,
            locked,
            compatible: HashMap::new(),
        }
    }
    // Candidates arrive in descending SemVer precedence. A manual lock uses
    // the effective global target, including preview's latest floor.
    pub fn consider(&mut self, version: &str, files: &Files) {
        if !self.locked {
            for platform in files.groups.keys() {
                if !self.compatible.contains_key(platform) {
                    self.compatible.insert(platform.clone(), version.to_owned());
                }
            }
        }
    }
    pub fn select(&self, selection: &Selection) -> Result<&str> {
        let p = &selection.platform;
        if self.locked || (p.os.is_none() && p.arch.is_none()) {
            return Ok(&self.target);
        }
        self.compatible.get(p).map(String::as_str).ok_or(MISSING)
    }
}
